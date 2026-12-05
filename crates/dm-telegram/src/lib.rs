//! Telegram media downloader using tdln binary (TDL Next).
//!
//! Provides functionality to extract media from Telegram channels/groups/messages
//! and download them using the tdln binary which uses tdlib (Telegram Database Library).
//! This provides proper Telegram API access with authentication, unlike web scrapers.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use thiserror::Error;
use tokio::process::Command as TokioCommand;
use tokio::sync::RwLock;
use url::Url;

#[derive(Debug, Error)]
pub enum TelegramError {
    #[error("tdln binary not found: {0}")]
    BinaryNotFound(String),
    #[error("tdln execution failed: {0}")]
    ExecutionFailed(String),
    #[error("JSON parse error: {0}")]
    JsonParse(#[from] serde_json::Error),
    #[error("Authentication required: {0}")]
    AuthRequired(String),
    #[error("Chat not found: {0}")]
    ChatNotFound(String),
    #[error("No media found in message")]
    NoMedia,
    #[error("Invalid URL: {0}")]
    InvalidUrl(String),
    #[error("IO error: {0}")]
    Io(#[from] std::io::Error),
    #[error("Other: {0}")]
    Other(String),
}

pub type Result<T> = std::result::Result<T, TelegramError>;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TelegramMediaFile {
    pub id: i64,
    pub message_id: i64,
    pub file_name: String,
    pub file_size: i64,
    pub mime_type: String,
    pub date: i64,
    pub caption: String,
    pub download_url: Option<String>,
    pub local_path: Option<PathBuf>,
    #[serde(default)]
    pub selected: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TelegramChat {
    pub id: i64,
    pub title: String,
    pub username: Option<String>,
    pub type_: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TelegramDownloadOptions {
    pub output_dir: PathBuf,
    pub selected_files: Vec<i64>, // message IDs to download
    pub max_concurrent: usize,
}

/// TDLN output structures for JSON parsing
#[allow(dead_code)]
#[derive(Debug, Deserialize)]
struct TdlnDownloadResult {
    #[serde(default)]
    completed: Vec<TdlnCompletedFile>,
    #[serde(default)]
    skipped_existing: u64,
    #[serde(default)]
    skipped_filtered: u64,
    #[serde(default)]
    skipped_deleted: u64,
    #[serde(default)]
    deleted_ids: Vec<String>,
    #[serde(default)]
    failed: Vec<TdlnFailedFile>,
}

#[allow(dead_code)]
#[derive(Debug, Deserialize)]
struct TdlnCompletedFile {
    task_id: String,
    destination: String,
    total_bytes: u64,
    resumed_bytes: u64,
}

#[allow(dead_code)]
#[derive(Debug, Deserialize)]
struct TdlnFailedFile {
    task_id: String,
    error: String,
}

/// Export file structure from tdln chat export. The `file` field is usually a
/// plain filename string, but older/raw exports may use an object.
#[allow(dead_code)]
#[derive(Debug, Deserialize)]
struct TdlnExportFile {
    #[serde(default)]
    id: i64,
    #[serde(default)]
    messages: Vec<TdlnExportMessage>,
}

#[allow(dead_code)]
#[derive(Debug, Deserialize)]
struct TdlnExportMessage {
    id: i64,
    #[serde(default)]
    date: i64,
    #[serde(default, rename = "type")]
    type_: String,
    #[serde(default)]
    media_type: Option<String>,
    #[serde(default)]
    file: Option<serde_json::Value>,
    #[serde(default)]
    text: Option<String>,
    #[serde(default)]
    caption: Option<String>,
}

/// Chat list item
#[allow(dead_code)]
#[derive(Debug, Deserialize)]
struct TdlnChat {
    id: i64,
    title: String,
    username: Option<String>,
    #[serde(rename = "type")]
    type_: String,
}

#[allow(dead_code)]
pub struct TelegramDownloader {
    tdln_path: PathBuf,
    api_id: i32,
    api_hash: String,
    phone_number: Option<String>,
    chats_cache: Arc<RwLock<HashMap<i64, TelegramChat>>>,
    media_cache: Arc<RwLock<HashMap<i64, Vec<TelegramMediaFile>>>>,
}

impl TelegramDownloader {
    pub fn new() -> Result<Self> {
        // Find tdln binary - check PATH first, then common locations
        let tdln_path = Self::find_tdln_binary()?;

        Ok(Self {
            tdln_path,
            api_id: 0,
            api_hash: String::new(),
            phone_number: None,
            chats_cache: Arc::new(RwLock::new(HashMap::new())),
            media_cache: Arc::new(RwLock::new(HashMap::new())),
        })
    }

    pub fn with_credentials(
        mut self,
        api_id: i32,
        api_hash: String,
        phone: Option<String>,
    ) -> Self {
        self.api_id = api_id;
        self.api_hash = api_hash;
        self.phone_number = phone;
        self
    }

    fn find_tdln_binary() -> Result<PathBuf> {
        let mut candidates: Vec<PathBuf> = Vec::new();
        let mut push = |dir: &Path| {
            for name in ["tdln.exe", "tdln"] {
                candidates.push(dir.join(name));
            }
            for folder in ["resources", "bin", "telegram download"] {
                for name in ["tdln.exe", "tdln"] {
                    candidates.push(dir.join(folder).join(name));
                }
            }
        };

        // Scan PATH directly: tdln does not implement `--version`, so probing
        // with a command would reject a perfectly usable binary.
        if let Some(paths) = std::env::var_os("PATH") {
            for dir in std::env::split_paths(&paths) {
                push(&dir);
            }
        }

        if let Ok(current_dir) = std::env::current_dir() {
            push(&current_dir);
            let mut cursor = current_dir.as_path();
            for _ in 0..4 {
                if let Some(parent) = cursor.parent() {
                    push(parent);
                    cursor = parent;
                }
            }
        }

        if let Ok(exe) = std::env::current_exe() {
            if let Some(dir) = exe.parent() {
                push(dir);
                let mut cursor = dir;
                for _ in 0..4 {
                    if let Some(parent) = cursor.parent() {
                        push(parent);
                        cursor = parent;
                    }
                }
            }
        }

        // Development fallback: the repository's provided tools folder.
        if let Some(manifest_dir) = option_env!("CARGO_MANIFEST_DIR") {
            let root = Path::new(manifest_dir).join("../..");
            push(&root);
        }

        for path in [
            "C:\\Program Files\\tdln\\tdln.exe",
            "C:\\Program Files (x86)\\tdln\\tdln.exe",
        ] {
            candidates.push(PathBuf::from(path));
        }

        for path in candidates {
            if path.is_file() {
                return Ok(path);
            }
        }

        Err(TelegramError::BinaryNotFound(
            "tdln binary not found. Put tdln.exe next to the app, in a `telegram download` folder, or on PATH".into()
        ))
    }

    async fn run_export(
        &self,
        chat_identifier: &str,
        range: &str,
        export_path: &Path,
    ) -> Result<std::process::Output> {
        const MAX_ATTEMPTS: u32 = 3;
        let mut attempt = 0;
        loop {
            attempt += 1;
            let output = TokioCommand::new(&self.tdln_path)
                .args([
                    "chat",
                    "export",
                    "-c",
                    chat_identifier,
                    "-T",
                    "id",
                    "-i",
                    range,
                ])
                .arg("-o")
                .arg(export_path)
                .args(["--with-content", "--no-color"])
                .output()
                .await
                .map_err(|e| TelegramError::ExecutionFailed(format!("Failed to run tdln: {e}")))?;

            if output.status.success() || attempt >= MAX_ATTEMPTS {
                return Ok(output);
            }
            let stderr = String::from_utf8_lossy(&output.stderr);
            if !is_transient_network_error(&stderr) {
                return Ok(output);
            }
            tokio::time::sleep(Duration::from_secs(u64::from(attempt) * 2)).await;
        }
    }

    async fn run_download(&self, url: &str, output_dir: &str) -> Result<std::process::Output> {
        const MAX_ATTEMPTS: u32 = 3;
        let mut attempt = 0;
        loop {
            attempt += 1;
            let output = TokioCommand::new(&self.tdln_path)
                .args([
                    "download",
                    "--dir",
                    output_dir,
                    "--json",
                    "--overwrite",
                    "--no-color",
                ])
                .arg("--url")
                .arg(url)
                .output()
                .await
                .map_err(|e| {
                    TelegramError::ExecutionFailed(format!("Failed to run tdln download: {e}"))
                })?;

            if output.status.success() || attempt >= MAX_ATTEMPTS {
                return Ok(output);
            }
            let stderr = String::from_utf8_lossy(&output.stderr);
            if !is_transient_network_error(&stderr) {
                return Ok(output);
            }
            tokio::time::sleep(Duration::from_secs(u64::from(attempt) * 2)).await;
        }
    }

    /// List the media in a Telegram post by exporting just that message.
    pub async fn extract_media_from_url(&self, url: &str) -> Result<Vec<TelegramMediaFile>> {
        let (chat_identifier, message_id) = Self::parse_telegram_url(url)?;

        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let export_path =
            std::env::temp_dir().join(format!("dm-telegram-{}-{stamp}.json", std::process::id()));
        let range = format!("{message_id},{message_id}");

        let output = self
            .run_export(&chat_identifier, &range, &export_path)
            .await?;

        let stderr = String::from_utf8_lossy(&output.stderr).to_string();
        if !output.status.success() {
            let _ = tokio::fs::remove_file(&export_path).await;
            return Err(TelegramError::ExecutionFailed(format!(
                "tdln export failed: {}",
                stderr.trim()
            )));
        }

        let text = tokio::fs::read_to_string(&export_path).await.map_err(|e| {
            TelegramError::ExecutionFailed(format!("tdln export failed: {e}. {stderr}"))
        })?;
        let _ = tokio::fs::remove_file(&export_path).await;

        let text = text.trim_start_matches('\u{feff}');
        let export = serde_json::from_str::<TdlnExportFile>(text)?;
        let mut media_files = Vec::new();

        for message in export.messages {
            if let Some(value) = message.file.as_ref() {
                let Some((file_name, file_size, mime_type)) = export_file_info(value) else {
                    continue;
                };
                let mime_type = mime_type.unwrap_or_else(|| mime_for_name(&file_name).to_string());
                media_files.push(TelegramMediaFile {
                    id: message.id,
                    message_id: message.id,
                    file_name,
                    file_size,
                    mime_type,
                    date: message.date,
                    caption: message
                        .caption
                        .clone()
                        .or_else(|| message.text.clone())
                        .unwrap_or_default(),
                    download_url: Some(url.to_string()),
                    local_path: None,
                    selected: true,
                });
            }
        }

        if media_files.is_empty() {
            return Err(TelegramError::NoMedia);
        }

        Ok(media_files)
    }

    fn parse_telegram_url(url: &str) -> Result<(String, i64)> {
        let parsed = Url::parse(url).map_err(|_| TelegramError::InvalidUrl(url.to_string()))?;

        let host = parsed.host_str().unwrap_or("");
        let path = parsed.path();

        if host.ends_with("t.me") || host.ends_with("telegram.me") {
            let segments: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();

            // Private supergroup links: /c/<chat-id>/<message-id>
            if segments.len() >= 3 && segments[0] == "c" {
                let chat_identifier = format!("c/{}", segments[1]);
                let message_id = segments[2]
                    .parse::<i64>()
                    .map_err(|_| TelegramError::InvalidUrl("Invalid message ID".into()))?;
                return Ok((chat_identifier, message_id));
            }

            if segments.len() >= 2 {
                let chat_identifier = segments[0].to_string();
                let message_id = segments[1]
                    .parse::<i64>()
                    .map_err(|_| TelegramError::InvalidUrl("Invalid message ID".into()))?;

                return Ok((chat_identifier, message_id));
            }
        }

        Err(TelegramError::InvalidUrl(
            "Unsupported Telegram URL format".into(),
        ))
    }

    /// Download the selected posts. Files that share a URL are downloaded
    /// once. `--group` is intentionally not passed: it would download every
    /// message in an album instead of just the linked post.
    pub async fn download_files(
        &self,
        files: Vec<TelegramMediaFile>,
        options: TelegramDownloadOptions,
    ) -> Result<Vec<TelegramMediaFile>> {
        std::fs::create_dir_all(&options.output_dir)?;
        let output_dir = options.output_dir.to_string_lossy().into_owned();

        let mut downloaded = Vec::new();
        let mut seen_urls = HashSet::new();

        for file in files {
            if !file.selected {
                continue;
            }

            let url = file.download_url.clone().unwrap_or_default();
            if url.is_empty() || !seen_urls.insert(url.clone()) {
                continue;
            }

            let output = self.run_download(&url, &output_dir).await?;

            let stdout = String::from_utf8_lossy(&output.stdout);
            let stderr = String::from_utf8_lossy(&output.stderr);

            if !output.status.success() {
                return Err(TelegramError::ExecutionFailed(format!(
                    "tdln download failed: {}",
                    stderr.trim()
                )));
            }

            let mut completed_any = false;
            let results = parse_download_results(&stdout);
            for result in results {
                for completed in result.completed {
                    completed_any = true;
                    let path = windows_path(&completed.destination);
                    let name = path
                        .file_name()
                        .and_then(|name| name.to_str())
                        .unwrap_or("telegram-file")
                        .to_string();
                    downloaded.push(TelegramMediaFile {
                        id: file.id,
                        message_id: file.message_id,
                        file_name: name.clone(),
                        file_size: completed.total_bytes as i64,
                        mime_type: mime_for_name(&name).to_string(),
                        date: file.date,
                        caption: file.caption.clone(),
                        download_url: Some(url.clone()),
                        local_path: Some(path),
                        selected: true,
                    });
                }
            }

            if !completed_any {
                return Err(TelegramError::ExecutionFailed(format!(
                    "tdln did not report a downloaded file. {}",
                    stderr.trim()
                )));
            }
        }

        Ok(downloaded)
    }

    /// Get media files from multiple URLs (for chat export with multiple messages)
    pub async fn extract_media_from_multiple_urls(
        &self,
        urls: Vec<String>,
    ) -> Result<Vec<TelegramMediaFile>> {
        let mut all_media = Vec::new();
        for url in urls {
            match self.extract_media_from_url(&url).await {
                Ok(media) => all_media.extend(media),
                Err(e) => {
                    eprintln!("Failed to extract media from {}: {}", url, e);
                }
            }
        }
        Ok(all_media)
    }

    /// Get list of chats (requires authentication)
    pub async fn get_chats(&self) -> Result<Vec<TelegramChat>> {
        // This would require authenticated session
        // For now, return empty
        Ok(vec![])
    }

    /// Login to Telegram using tdln
    pub async fn tdln_login(
        &self,
        phone: &str,
        namespace: &str,
    ) -> std::result::Result<String, TelegramError> {
        let output = TokioCommand::new(&self.tdln_path)
            .args(["login", "-n", namespace, "-T", "sms", phone])
            .output()
            .await
            .map_err(|e| {
                TelegramError::ExecutionFailed(format!("Failed to run tdln login: {}", e))
            })?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(TelegramError::ExecutionFailed(format!(
                "tdln login failed: {}",
                stderr
            )));
        }

        Ok(String::from_utf8_lossy(&output.stdout).to_string())
    }

    /// Logout from Telegram
    pub async fn tdln_logout(&self) -> std::result::Result<String, TelegramError> {
        let output = TokioCommand::new(&self.tdln_path)
            .args(["logout"])
            .output()
            .await
            .map_err(|e| {
                TelegramError::ExecutionFailed(format!("Failed to run tdln logout: {}", e))
            })?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(TelegramError::ExecutionFailed(format!(
                "tdln logout failed: {}",
                stderr
            )));
        }

        Ok(String::from_utf8_lossy(&output.stdout).to_string())
    }
}

/// tdln emits a pretty-printed JSON result (not JSONL). Some versions prefix
/// it with log lines, so try the whole body first and then the outermost
/// object before falling back to line-by-line parsing.
fn parse_download_results(stdout: &str) -> Vec<TdlnDownloadResult> {
    let trimmed = stdout.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    if let Ok(result) = serde_json::from_str::<TdlnDownloadResult>(trimmed) {
        return vec![result];
    }
    if let (Some(start), Some(end)) = (trimmed.find('{'), trimmed.rfind('}')) {
        if start < end {
            if let Ok(result) = serde_json::from_str::<TdlnDownloadResult>(&trimmed[start..=end]) {
                return vec![result];
            }
        }
    }
    trimmed
        .lines()
        .filter_map(|line| serde_json::from_str::<TdlnDownloadResult>(line.trim()).ok())
        .collect()
}

/// Read the `file` value of an exported message. tdln normally emits a plain
/// filename string; raw exports may emit `{ "name": ..., "size": ... }`.
fn export_file_info(value: &serde_json::Value) -> Option<(String, i64, Option<String>)> {
    if let Some(name) = value.as_str() {
        return Some((name.to_string(), 0, None));
    }
    let object = value.as_object()?;
    let name = object
        .get("name")
        .or_else(|| object.get("file_name"))
        .and_then(|value| value.as_str())?
        .to_string();
    let size = object
        .get("size")
        .and_then(|value| value.as_u64())
        .unwrap_or(0) as i64;
    let mime = object
        .get("mime_type")
        .and_then(|value| value.as_str())
        .map(str::to_string);
    Some((name, size, mime))
}

/// tdln reports Windows extended-length paths (`\\?\C:\...`). Store the
/// normal path so Explorer, `open_file`, and history display behave.
/// Telegram sometimes drops the first connection. Retry only these errors;
/// authentication, missing chat, and other failures are surfaced immediately.
fn is_transient_network_error(stderr: &str) -> bool {
    let stderr = stderr.to_lowercase();
    [
        "transient disconnect",
        "network/protocol error",
        "connection attempt failed",
        "connection reset",
        "timed out",
        "os error 10060",
        "temporarily unavailable",
    ]
    .iter()
    .any(|needle| stderr.contains(needle))
}

fn windows_path(destination: &str) -> PathBuf {
    let trimmed = destination.strip_prefix(r"\\?\").unwrap_or(destination);
    PathBuf::from(trimmed)
}

fn mime_for_name(name: &str) -> &'static str {
    let extension = Path::new(name)
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match extension.as_str() {
        "jpg" | "jpeg" => "image/jpeg",
        "png" => "image/png",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "mp4" | "m4v" => "video/mp4",
        "mkv" => "video/x-matroska",
        "webm" => "video/webm",
        "mov" => "video/quicktime",
        "mp3" => "audio/mpeg",
        "m4a" => "audio/mp4",
        "flac" => "audio/flac",
        "ogg" | "opus" => "audio/ogg",
        "pdf" => "application/pdf",
        "zip" => "application/zip",
        "rar" => "application/vnd.rar",
        "7z" => "application/x-7z-compressed",
        _ => "application/octet-stream",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_telegram_url() {
        let (chat, msg) =
            TelegramDownloader::parse_telegram_url("https://t.me/channel/12345").unwrap();
        assert_eq!(chat, "channel");
        assert_eq!(msg, 12345);

        let (chat, msg) =
            TelegramDownloader::parse_telegram_url("https://t.me/c/123456789/98765").unwrap();
        assert_eq!(chat, "c/123456789");
        assert_eq!(msg, 98765);
    }

    #[test]
    fn detects_transient_network_errors() {
        assert!(is_transient_network_error(
            "network/protocol error: transient disconnect: connection attempt failed"
        ));
        assert!(is_transient_network_error(
            "A connection attempt failed because the connected party did not properly respond (os error 10060)"
        ));
        assert!(!is_transient_network_error("AUTH_KEY_UNREGISTERED"));
        assert!(!is_transient_network_error("chat not found"));
    }
}
