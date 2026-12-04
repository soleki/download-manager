//! Telegram media downloader using tdln binary (TDL Next).
//!
//! Provides functionality to extract media from Telegram channels/groups/messages
//! and download them using the tdln binary which uses tdlib (Telegram Database Library).
//! This provides proper Telegram API access with authentication, unlike web scrapers.

use std::collections::HashMap;
use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;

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
    completed: Vec<TdlnCompletedFile>,
    skipped_existing: u64,
    skipped_filtered: u64,
    skipped_deleted: u64,
    deleted_ids: Vec<String>,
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

/// Export file structure from tdln chat export
#[allow(dead_code)]
#[derive(Debug, Deserialize)]
struct TdlnExportFile {
    id: i64,
    messages: Vec<TdlnExportMessage>,
}

#[allow(dead_code)]
#[derive(Debug, Deserialize)]
struct TdlnExportMessage {
    id: i64,
    date: i64,
    #[serde(rename = "type")]
    type_: String,
    media_type: Option<String>,
    file: Option<TdlnExportFileInfo>,
    text: Option<String>,
    caption: Option<String>,
}

#[allow(dead_code)]
#[derive(Debug, Deserialize)]
struct TdlnExportFileInfo {
    name: Option<String>,
    size: Option<u64>,
    mime_type: Option<String>,
    path: Option<String>,
    file_id: Option<String>,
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
        // Check if tdln is in PATH
        if let Ok(output) = Command::new("tdln").arg("--version").output() {
            if output.status.success() {
                return Ok(PathBuf::from("tdln"));
            }
        }

        // Check common locations
        let current_dir = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        let possible_paths = vec![
            current_dir.join("tdln.exe"),
            current_dir.join("tdln"),
            current_dir.join("telegram download").join("tdln.exe"),
            current_dir.join("telegram download").join("tdln"),
            PathBuf::from("C:\\Program Files\\tdln\\tdln.exe"),
            PathBuf::from("C:\\Program Files (x86)\\tdln\\tdln.exe"),
        ];

        for path in possible_paths {
            if path.exists() {
                return Ok(path);
            }
        }

        Err(TelegramError::BinaryNotFound(
            "tdln binary not found. Please install TDL Next from https://github.com/beautifulrem/tdl-next or place tdln.exe in the application directory".into()
        ))
    }

    /// Get media files from a Telegram URL using tdln chat export
    pub async fn extract_media_from_url(&self, url: &str) -> Result<Vec<TelegramMediaFile>> {
        let (chat_identifier, message_id) = Self::parse_telegram_url(url)?;

        // Export the chat to get media info
        let messages = self.export_chat_messages(&chat_identifier).await?;

        // Find the specific message
        let message = messages
            .iter()
            .find(|m| m.id == message_id)
            .ok_or_else(|| {
                TelegramError::ChatNotFound(format!("Message {} not found in chat", message_id))
            })?;

        // Extract media from the message
        let mut media_files = Vec::new();
        self.extract_media_from_tdln_message(message, &mut media_files)?;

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

    async fn export_chat_messages(&self, chat_identifier: &str) -> Result<Vec<TdlnExportMessage>> {
        // Use tdln to export chat messages
        let output = TokioCommand::new(&self.tdln_path)
            .args([
                "chat",
                "export",
                "-c",
                chat_identifier,
                "-T",
                "last",
                "-i",
                "100", // Limit to last 100 messages
                "-o",
                "-", // Output to stdout
                "--with-content",
                "--jsonl",
            ])
            .output()
            .await
            .map_err(|e| TelegramError::ExecutionFailed(format!("Failed to run tdln: {}", e)))?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(TelegramError::ExecutionFailed(format!(
                "tdln export failed: {}",
                stderr
            )));
        }

        let stdout = String::from_utf8_lossy(&output.stdout);
        let mut messages = Vec::new();

        for line in stdout.lines() {
            if line.trim().is_empty() {
                continue;
            }
            match serde_json::from_str::<TdlnExportMessage>(line) {
                Ok(msg) => messages.push(msg),
                Err(_) => {
                    // Try parsing as full export file
                    if let Ok(export) = serde_json::from_str::<TdlnExportFile>(line) {
                        messages.extend(export.messages);
                    }
                }
            }
        }

        Ok(messages)
    }

    fn extract_media_from_tdln_message(
        &self,
        message: &TdlnExportMessage,
        media_files: &mut Vec<TelegramMediaFile>,
    ) -> Result<()> {
        if let Some(file_info) = &message.file {
            let file_name = file_info
                .name
                .clone()
                .unwrap_or_else(|| format!("file_{}", message.id));
            let mime_type = file_info
                .mime_type
                .clone()
                .unwrap_or_else(|| "application/octet-stream".to_string());

            // The file path from tdln export is the local cached path
            let _download_url = file_info.path.clone();

            media_files.push(TelegramMediaFile {
                id: message.id,
                message_id: message.id,
                file_name,
                file_size: file_info.size.unwrap_or(0) as i64,
                mime_type,
                date: message.date,
                caption: message
                    .caption
                    .clone()
                    .unwrap_or(message.text.clone().unwrap_or_default()),
                download_url: file_info.path.clone(),
                local_path: file_info.path.as_ref().map(PathBuf::from),
                selected: true,
            });
        }

        Ok(())
    }

    /// Download selected media files using tdln
    pub async fn download_files(
        &self,
        files: Vec<TelegramMediaFile>,
        options: TelegramDownloadOptions,
    ) -> Result<Vec<TelegramMediaFile>> {
        // Create output directory
        std::fs::create_dir_all(&options.output_dir)?;

        let mut downloaded = Vec::new();

        // Use tdln download command for each file
        // tdln can download from URLs directly
        for mut file in files {
            if !file.selected {
                continue;
            }

            // Use tdln download command
            let output = TokioCommand::new(&self.tdln_path)
                .args([
                    "download",
                    "--dir",
                    options.output_dir.to_str().unwrap(),
                    "--json",
                    "--overwrite",
                ])
                .arg("--url")
                .arg(file.download_url.clone().unwrap_or_default())
                .output()
                .await
                .map_err(|e| {
                    TelegramError::ExecutionFailed(format!("Failed to run tdln download: {}", e))
                })?;

            if !output.status.success() {
                let _stderr = String::from_utf8_lossy(&output.stderr);
                continue; // Skip failed downloads
            }

            // Parse JSON output
            for line in String::from_utf8_lossy(&output.stdout).lines() {
                if line.trim().is_empty() {
                    continue;
                }
                if let Ok(result) = serde_json::from_str::<TdlnDownloadResult>(line) {
                    for completed in result.completed {
                        file.local_path = Some(PathBuf::from(&completed.destination));
                        file.download_url = Some(completed.destination.clone());
                    }
                }
            }

            downloaded.push(file);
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
}
