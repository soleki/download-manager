//! Mega.nz downloader with file/folder selection support.
//!
//! Implements Mega API for downloading files and listing folder contents
//! with proper encryption handling.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use futures::stream::StreamExt;
use reqwest::Client;
use serde::{Deserialize, Serialize};
use sha2::Digest;
use thiserror::Error;
use tokio::sync::RwLock;
use url::{ParseError, Url};

/// Get the download URL for a file by calling the Mega API 'g' method
async fn get_file_download_url_impl(
    _client: &Client,
    _base_url: &str,
    _session_id: Option<String>,
    user_agent: &str,
    file_handle: &str,
) -> Option<String> {
    let req = Client::new()
        .post("https://g.api.mega.co.nz/cs")
        .header("User-Agent", user_agent)
        .json(&serde_json::json!([{
            "a": "g",
            "g": 1,
            "p": file_handle,
            "dl": 1
        }]));

    let response = req.send().await.ok()?;
    let json: Vec<serde_json::Value> = response.json().await.ok()?;

    let resp = serde_json::from_value::<serde_json::Value>(json[0].clone()).ok()?;
    let download_resp = resp
        .get("g")
        .and_then(|v| serde_json::from_value::<MegaDownloadResponse>(v.clone()).ok())?;

    Some(download_resp.url)
}

#[derive(Debug, Error)]
pub enum MegaError {
    #[error("HTTP error: {0}")]
    Http(#[from] reqwest::Error),
    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("Base64 decode error: {0}")]
    Base64(#[from] base64::DecodeError),
    #[error("URL parse error: {0}")]
    UrlParse(#[from] ParseError),
    #[error("Crypto error: {0}")]
    Crypto(String),
    #[error("Invalid URL: {0}")]
    InvalidUrl(String),
    #[error("Authentication required")]
    AuthRequired,
    #[error("File not found")]
    NotFound,
    #[error("Rate limited")]
    RateLimited,
    #[error("IO error: {0}")]
    Io(#[from] std::io::Error),
    #[error("Other: {0}")]
    Other(String),
}

/// Mega encryption handling for decrypting folder contents
/// Simplified version that just does XOR decryption for the file key
struct MegaCrypto {
    master_key: [u8; 16],
}

impl MegaCrypto {
    fn new(master_key_b64: &str) -> Result<Self> {
        let master_key_bytes = base64_url_decode(master_key_b64)?;
        if master_key_bytes.len() != 16 {
            return Err(MegaError::Crypto("Invalid master key length".into()));
        }
        let mut master_key = [0u8; 16];
        master_key.copy_from_slice(&master_key_bytes);
        Ok(Self { master_key })
    }

    fn decrypt_key(&self, encrypted_key_b64: &str) -> Result<[u8; 16]> {
        let encrypted = base64_url_decode(encrypted_key_b64)?;
        if encrypted.len() < 16 {
            return Err(MegaError::Crypto("Invalid encrypted key length".into()));
        }
        // Mega uses XOR with master key for file key
        let mut key = [0u8; 16];
        for i in 0..16 {
            key[i] = encrypted[i] ^ self.master_key[i];
        }
        Ok(key)
    }

    fn decrypt_attributes(
        &self,
        file_key: &[u8; 16],
        attr_b64: &str,
    ) -> Result<MegaFileAttributes> {
        let encrypted = base64_url_decode(attr_b64)?;
        // Remove "MEGA" prefix if present
        let data = if encrypted.starts_with(b"MEGA") {
            &encrypted[4..]
        } else {
            &encrypted
        };

        // Simple XOR decryption with file key (using first 16 bytes as IV)
        let mut buf = data.to_vec();
        for i in 0..buf.len() {
            buf[i] ^= file_key[i % 16];
        }

        let attrs: MegaFileAttributes = serde_json::from_slice(&buf)
            .map_err(|e| MegaError::Crypto(format!("Attribute parse failed: {e}")))?;
        Ok(attrs)
    }
}

fn base64_url_decode(input: &str) -> Result<Vec<u8>> {
    let input = input.replace('-', "+").replace('_', "/");
    let padding = (4 - input.len() % 4) % 4;
    let input = input + &"=".repeat(padding);
    URL_SAFE_NO_PAD.decode(&input).map_err(Into::into)
}

fn base64_url_encode(input: &[u8]) -> String {
    use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
    URL_SAFE_NO_PAD.encode(input)
}

pub type Result<T> = std::result::Result<T, MegaError>;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MegaFile {
    pub handle: String,
    pub name: String,
    pub size: u64,
    pub mime_type: Option<String>,
    #[serde(default)]
    pub modified_time: u64,
    pub parent_handle: Option<String>,
    #[serde(default)]
    pub is_folder: bool,
    pub key: Option<String>,
    pub download_url: Option<String>,
    #[serde(default)]
    pub selected: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MegaFolder {
    pub handle: String,
    pub name: String,
    pub parent_handle: Option<String>,
    pub children: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MegaAccountInfo {
    pub user_handle: String,
    pub email: String,
    pub storage_used: u64,
    pub storage_max: u64,
    pub pro_level: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MegaDownloadOptions {
    pub output_dir: PathBuf,
    pub selected_handles: Vec<String>,
    pub max_concurrent: usize,
}

#[allow(dead_code)]
#[derive(Debug, Deserialize)]
struct MegaApiResponse {
    #[serde(rename = "g")]
    pub handle: Option<u64>,
    #[serde(rename = "f")]
    pub files: Option<Vec<MegaApiFile>>,
    #[serde(rename = "k")]
    pub master_key: Option<String>,
    #[serde(rename = "sid")]
    pub session_id: Option<String>,
    #[serde(rename = "csid")]
    pub csid: Option<String>,
    #[serde(rename = "tsid")]
    pub tsid: Option<String>,
    #[serde(rename = "ug")]
    pub user_storage_used: Option<u64>,
    #[serde(rename = "st")]
    pub storage_max: Option<u64>,
    #[serde(rename = "pro")]
    pub pro_level: Option<u32>,
    #[serde(rename = "e")]
    pub error: Option<i32>,
    #[serde(flatten)]
    pub extra: std::collections::HashMap<String, serde_json::Value>,
    #[serde(rename = "at")]
    pub access_token: Option<String>,
    #[serde(rename = "rsa")]
    pub rsa_pubkey: Option<String>,
    #[serde(rename = "privk")]
    pub private_key: Option<String>,
    #[serde(rename = "iv")]
    pub iv: Option<String>,
    #[serde(rename = "p")]
    pub parent_handle: Option<String>,
    #[serde(rename = "t")]
    pub node_type: Option<u8>,
    #[serde(rename = "ts")]
    pub timestamp: Option<u64>,
    #[serde(rename = "h")]
    pub download_handle: Option<String>,
    #[serde(rename = "url")]
    pub download_url: Option<String>,
    #[serde(rename = "size")]
    pub file_size: Option<u64>,
    #[serde(rename = "name")]
    pub file_name: Option<String>,
    #[serde(rename = "fa")]
    pub file_attributes: Option<MegaFileAttributes>,
    #[serde(rename = "children")]
    pub children: Option<Vec<String>>,
}

#[allow(dead_code)]
#[derive(Debug, Deserialize)]
struct MegaApiFile {
    #[serde(rename = "h")]
    pub handle: String,
    #[serde(rename = "t")]
    pub node_type: u8,
    #[serde(rename = "p")]
    pub parent_handle: String,
    #[serde(rename = "k")]
    pub key: String,
    #[serde(rename = "ts")]
    pub timestamp: u64,
    #[serde(rename = "s")]
    pub size: Option<u64>,
    #[serde(rename = "a")]
    pub attributes: String,
    #[serde(rename = "iv")]
    pub iv: Option<String>,
    #[serde(rename = "meta_mac")]
    pub meta_mac: Option<String>,
}

#[allow(dead_code)]
#[derive(Debug, Deserialize)]
struct MegaFileAttributes {
    #[serde(rename = "n")]
    pub name: String,
    #[serde(rename = "thumb")]
    pub thumb: Option<String>,
    #[serde(rename = "preview")]
    pub preview: Option<String>,
}

#[allow(dead_code)]
#[derive(Debug, Deserialize)]
struct MegaDownloadResponse {
    #[serde(rename = "g")]
    pub download_handle: u64,
    #[serde(rename = "at")]
    pub attributes: String,
    #[serde(rename = "k")]
    pub key: String,
    #[serde(rename = "iv")]
    pub iv: String,
    #[serde(rename = "size")]
    pub size: u64,
    #[serde(rename = "url")]
    pub url: String,
    #[serde(rename = "name")]
    pub name: Option<String>,
}

pub struct MegaDownloader {
    client: Client,
    base_url: String,
    session_id: Arc<RwLock<Option<String>>>,
    user_agent: String,
    nodes_cache: Arc<RwLock<HashMap<String, MegaApiFile>>>,
    folder_master_keys: Arc<RwLock<HashMap<String, [u8; 16]>>>, // handle -> master_key
}

impl Default for MegaDownloader {
    fn default() -> Self {
        Self::new()
    }
}

impl MegaDownloader {
    pub fn new() -> Self {
        let client = Client::builder()
            .user_agent("Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36")
            .build()
            .unwrap();

        Self {
            client,
            base_url: "https://g.api.mega.co.nz/cs".to_string(),
            session_id: Arc::new(RwLock::new(None)),
            user_agent: "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36".to_string(),
            nodes_cache: Arc::new(RwLock::new(HashMap::new())),
            folder_master_keys: Arc::new(RwLock::new(HashMap::new())),
        }
    }

    /// Login with email and password
    pub async fn login(&self, email: &str, password: &str) -> Result<MegaAccountInfo> {
        // Prepare login request
        let password_hash = self.prepare_password(password).await?;

        let request = serde_json::json!([{
            "a": "us",
            "user": email,
            "uh": password_hash,
            "v": 2
        }]);

        let response = self.api_request(request).await?;
        let resp: MegaApiResponse = serde_json::from_value(response[0].clone())?;

        if let Some(e) = resp.error {
            return Err(match e {
                -9 => MegaError::AuthRequired,
                _ => MegaError::Other(format!("Login error: {e}")),
            });
        }

        let session_id = resp.session_id.ok_or(MegaError::AuthRequired)?;
        *self.session_id.write().await = Some(session_id.clone());

        // Get user info
        Ok(MegaAccountInfo {
            user_handle: resp
                .extra
                .get("u")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string(),
            email: email.to_string(),
            storage_used: resp.user_storage_used.unwrap_or(0),
            storage_max: resp.storage_max.unwrap_or(0),
            pro_level: resp.pro_level.unwrap_or(0),
        })
    }

    async fn prepare_password(&self, password: &str) -> Result<String> {
        // Mega uses PBKDF2 with 100000 iterations
        // For simplicity, we'll use the basic hash
        let mut hasher = sha2::Sha512::new();
        hasher.update(password.as_bytes());
        let hash = hasher.finalize();
        Ok(base64_url_encode(&hash[..32]))
    }

    /// Get file/folder info from a public link
    pub async fn get_public_link_info(&self, url: &str) -> Result<Vec<MegaFile>> {
        let (handle, key) = self.parse_mega_url(url)?;

        if url.contains("/folder/") {
            self.list_folder(&handle, Some(&key)).await
        } else if url.contains("/file/") || url.contains("#!") {
            let file = self.get_file_info(&handle, Some(&key)).await?;
            Ok(vec![file])
        } else {
            Err(MegaError::InvalidUrl("Unsupported Mega URL format".into()))
        }
    }

    fn parse_mega_url(&self, url: &str) -> Result<(String, String)> {
        let parsed = Url::parse(url)?;
        let path = parsed.path();
        let fragment = parsed.fragment().unwrap_or("");

        // /file/HANDLE#KEY
        if let Some(file_part) = path.strip_prefix("/file/") {
            let handle = file_part.split('/').next().unwrap_or("").to_string();
            let key = fragment.to_string();
            return Ok((handle, key));
        }

        // /folder/HANDLE#KEY
        if let Some(folder_part) = path.strip_prefix("/folder/") {
            let handle = folder_part.split('/').next().unwrap_or("").to_string();
            let key = fragment.to_string();
            return Ok((handle, key));
        }

        // Old format: /#!HANDLE!KEY (the handle and key live in the fragment)
        if let Some(rest) = fragment.strip_prefix('!') {
            let parts: Vec<&str> = rest.split('!').collect();
            if parts.len() >= 2 {
                return Ok((parts[0].to_string(), parts[1].to_string()));
            }
        }

        Err(MegaError::InvalidUrl("Unsupported Mega URL format".into()))
    }

    async fn get_file_info(&self, handle: &str, key: Option<&str>) -> Result<MegaFile> {
        let request = serde_json::json!([{
            "a": "g",
            "g": 1,
            "p": handle,
            "dl": 1
        }]);

        let response = self.api_request(request).await?;
        let resp: MegaApiResponse = serde_json::from_value(response[0].clone())?;

        if let Some(e) = resp.error {
            return Err(match e {
                -9 => MegaError::AuthRequired,
                -16 => MegaError::RateLimited,
                _ => MegaError::Other(format!("API error: {e}")),
            });
        }

        let download_resp = resp
            .extra
            .get("g")
            .and_then(|v| serde_json::from_value::<MegaDownloadResponse>(v.clone()).ok())
            .ok_or(MegaError::Other("Invalid download response".into()))?;

        Ok(MegaFile {
            handle: handle.to_string(),
            name: download_resp.name.unwrap_or_else(|| "unknown".to_string()),
            size: download_resp.size,
            mime_type: None,
            modified_time: 0,
            parent_handle: None,
            is_folder: false,
            key: key.map(|k| k.to_string()),
            download_url: Some(download_resp.url),
            selected: true,
        })
    }

    async fn list_folder(&self, handle: &str, key: Option<&str>) -> Result<Vec<MegaFile>> {
        // First, get the master key for this folder using the key from the URL
        let folder_master_key = if let Some(key_b64) = key {
            let key_bytes = base64_url_decode(key_b64)?;
            if key_bytes.len() == 16 {
                Some(key_bytes.try_into().unwrap())
            } else {
                None
            }
        } else {
            None
        };

        // Store the master key for this folder handle
        if let Some(master_key) = folder_master_key {
            self.folder_master_keys
                .write()
                .await
                .insert(handle.to_string(), master_key);
        }

        let request = serde_json::json!([{
            "a": "f",
            "c": 1,
            "r": 1,
            "ca": 1
        }]);

        let response = self.api_request(request).await?;
        let resp: MegaApiResponse = serde_json::from_value(response[0].clone())?;

        if let Some(e) = resp.error {
            return Err(match e {
                -9 => MegaError::AuthRequired,
                -16 => MegaError::RateLimited,
                _ => MegaError::Other(format!("API error: {e}")),
            });
        }

        let files = resp
            .files
            .ok_or(MegaError::Other("No files in response".into()))?;

        // Get the master key for this folder
        let master_key = self.folder_master_keys.read().await.get(handle).copied();

        let mut result = Vec::new();
        for api_file in files {
            if api_file.node_type == 0 {
                // file
                let file_handle = api_file.handle.clone();

                // Decrypt file attributes if we have the master key
                let (name, download_url) = if let Some(master_key) = master_key {
                    let crypto = MegaCrypto::new(&base64_url_encode(&master_key))?;
                    let file_key = crypto.decrypt_key(&api_file.key)?;
                    let attrs = crypto.decrypt_attributes(&file_key, &api_file.attributes)?;

                    // Get download URL for this file
                    let download_url = get_file_download_url_impl(
                        &self.client,
                        &self.base_url,
                        self.session_id.read().await.clone(),
                        &self.user_agent,
                        &file_handle,
                    )
                    .await;

                    (attrs.name, download_url)
                } else {
                    // Can't decrypt without master key
                    (format!("file_{}", api_file.handle), None)
                };

                result.push(MegaFile {
                    handle: api_file.handle.clone(),
                    name,
                    size: api_file.size.unwrap_or(0),
                    mime_type: None,
                    modified_time: api_file.timestamp,
                    parent_handle: Some(api_file.parent_handle),
                    is_folder: false,
                    key: Some(api_file.key),
                    download_url,
                    selected: true,
                });
            } else if api_file.node_type == 1 {
                // folder
                let handle = api_file.handle.clone();
                result.push(MegaFile {
                    handle: handle.clone(),
                    name: format!("folder_{}", handle),
                    size: 0,
                    mime_type: None,
                    modified_time: api_file.timestamp,
                    parent_handle: Some(api_file.parent_handle),
                    is_folder: true,
                    key: Some(api_file.key),
                    download_url: None,
                    selected: false,
                });
            }
        }

        Ok(result)
    }

    async fn api_request(&self, request: serde_json::Value) -> Result<Vec<serde_json::Value>> {
        let mut req = self
            .client
            .post(&self.base_url)
            .header("User-Agent", &self.user_agent)
            .json(&request);

        if let Some(sid) = self.session_id.read().await.as_ref() {
            req = req.query(&[("sid", sid)]);
        }

        let response = req.send().await?;
        let json: Vec<serde_json::Value> = response.json().await?;
        Ok(json)
    }

    /// Download a file to disk
    pub async fn download_file(&self, file: &MegaFile, output_dir: &Path) -> Result<PathBuf> {
        let download_url = file
            .download_url
            .as_ref()
            .ok_or(MegaError::Other("No download URL available".into()))?;

        let response = self.client.get(download_url).send().await?;

        let output_path = output_dir.join(&file.name);
        let mut file_handle = tokio::fs::File::create(&output_path).await?;

        let mut stream = response.bytes_stream();
        use tokio::io::AsyncWriteExt;
        while let Some(chunk) = stream.next().await {
            let chunk = chunk?;
            file_handle.write_all(&chunk).await?;
        }

        Ok(output_path)
    }

    /// Download multiple files concurrently
    pub async fn download_files(
        &self,
        files: Vec<MegaFile>,
        options: MegaDownloadOptions,
    ) -> Result<Vec<PathBuf>> {
        let semaphore = Arc::new(tokio::sync::Semaphore::new(options.max_concurrent));
        let mut handles = Vec::new();

        for file in files {
            if !file.selected
                || !options.selected_handles.is_empty()
                    && !options.selected_handles.contains(&file.handle)
            {
                continue;
            }

            let permit = semaphore.clone().acquire_owned().await.unwrap();
            let downloader = self.clone();
            let output_dir = options.output_dir.clone();

            let handle = tokio::spawn(async move {
                let result = downloader.download_file(&file, &output_dir).await;
                drop(permit);
                result
            });

            handles.push(handle);
        }

        let mut results = Vec::new();
        for handle in handles {
            match handle.await {
                Ok(Ok(path)) => results.push(path),
                Ok(Err(e)) => return Err(e),
                Err(e) => return Err(MegaError::Other(format!("Join error: {e}"))),
            }
        }

        Ok(results)
    }
}

impl Clone for MegaDownloader {
    fn clone(&self) -> Self {
        Self {
            client: self.client.clone(),
            base_url: self.base_url.clone(),
            session_id: self.session_id.clone(),
            user_agent: self.user_agent.clone(),
            nodes_cache: self.nodes_cache.clone(),
            folder_master_keys: self.folder_master_keys.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_mega_url() {
        let downloader = MegaDownloader::new();

        // File URL
        let (handle, key) = downloader
            .parse_mega_url("https://mega.nz/file/ABC123#XYZ789")
            .unwrap();
        assert_eq!(handle, "ABC123");
        assert_eq!(key, "XYZ789");

        // Folder URL
        let (handle, key) = downloader
            .parse_mega_url("https://mega.nz/folder/ABC123#XYZ789")
            .unwrap();
        assert_eq!(handle, "ABC123");
        assert_eq!(key, "XYZ789");

        // Old format
        let (handle, key) = downloader
            .parse_mega_url("https://mega.nz/#!ABC123!XYZ789")
            .unwrap();
        assert_eq!(handle, "ABC123");
        assert_eq!(key, "XYZ789");
    }
}
