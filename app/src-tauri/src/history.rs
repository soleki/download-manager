//! Persistent download history with file-type categories.
//!
//! The history is a small JSON document next to `settings.json`. It is written
//! on every completion and capped so it cannot grow without bound.

use std::path::Path;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryEntry {
    pub id: String,
    pub name: String,
    pub url: String,
    pub path: String,
    pub kind: String,
    pub category: String,
    pub size: u64,
    #[serde(default)]
    pub sha256: Option<String>,
    pub completed_at: u64,
    pub source: String,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct HistoryFile {
    #[serde(default)]
    entries: Vec<HistoryEntry>,
}

const HISTORY_LIMIT: usize = 2000;

pub fn load(path: &Path) -> Vec<HistoryEntry> {
    let Ok(text) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    let text = text.trim_start_matches('\u{feff}');
    serde_json::from_str::<HistoryFile>(text)
        .map(|file| file.entries)
        .unwrap_or_default()
}

pub fn save(path: &Path, entries: &[HistoryEntry]) {
    let file = HistoryFile {
        entries: entries.to_vec(),
    };
    let Ok(json) = serde_json::to_string_pretty(&file) else {
        return;
    };
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let _ = std::fs::write(path, json);
}

/// Insert `entry` at the front, replacing any older record with the same path.
pub fn record(entries: &mut Vec<HistoryEntry>, entry: HistoryEntry) {
    entries.retain(|existing| existing.path != entry.path);
    entries.insert(0, entry);
    entries.truncate(HISTORY_LIMIT);
}

/// Map a file name (and download kind) to an IDM-style category.
pub fn category_for(name: &str, kind: &str) -> String {
    let extension = Path::new(name)
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();

    let category = match extension.as_str() {
        "mp4" | "m4v" | "mkv" | "webm" | "mov" | "avi" | "flv" | "ts" | "mpg" | "mpeg" | "wmv"
        | "3gp" => "video",
        "mp3" | "m4a" | "aac" | "flac" | "wav" | "ogg" | "opus" | "wma" => "audio",
        "jpg" | "jpeg" | "png" | "gif" | "webp" | "avif" | "bmp" | "svg" | "tiff" | "ico" => {
            "image"
        }
        "pdf" | "doc" | "docx" | "xls" | "xlsx" | "ppt" | "pptx" | "txt" | "csv" | "epub"
        | "rtf" | "odt" | "ods" => "document",
        "zip" | "rar" | "7z" | "tar" | "gz" | "bz2" | "xz" | "zst" | "iso" => "archive",
        "exe" | "msi" | "apk" | "dmg" | "deb" | "rpm" | "appimage" | "bin" => "program",
        _ => "",
    };

    if !category.is_empty() {
        return category.to_string();
    }
    if kind == "torrent" {
        "torrent".to_string()
    } else {
        "other".to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_common_extensions() {
        assert_eq!(category_for("movie.MKV", "http"), "video");
        assert_eq!(category_for("song.flac", "http"), "audio");
        assert_eq!(category_for("photo.jpeg", "http"), "image");
        assert_eq!(category_for("manual.pdf", "http"), "document");
        assert_eq!(category_for("archive.rar", "http"), "archive");
        assert_eq!(category_for("setup.exe", "http"), "program");
        assert_eq!(category_for("weird.bin", "http"), "program");
        assert_eq!(category_for("no-extension", "http"), "other");
        assert_eq!(category_for("no-extension", "torrent"), "torrent");
    }

    #[test]
    fn keeps_newest_entry_per_path() {
        let mut entries = Vec::new();
        let entry = |id: &str, name: &str| HistoryEntry {
            id: id.to_string(),
            name: name.to_string(),
            url: "https://example.com".to_string(),
            path: "/tmp/file.rar".to_string(),
            kind: "http".to_string(),
            category: "archive".to_string(),
            size: 1,
            sha256: None,
            completed_at: 0,
            source: "app".to_string(),
        };
        record(&mut entries, entry("a", "old"));
        record(&mut entries, entry("b", "new"));
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].id, "b");
    }
}
