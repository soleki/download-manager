use std::path::{Path, PathBuf};

use url::Url;

/// Replace characters that are illegal in Windows/POSIX filenames and trim
/// trailing dots/spaces. Always returns a non-empty name.
pub fn sanitize_filename(name: &str) -> String {
    let trimmed = name.trim().trim_matches('.');
    let mut out = String::with_capacity(trimmed.len());
    for ch in trimmed.chars() {
        // Control characters and the Windows reserved set.
        let bad = matches!(ch, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*')
            || (ch as u32) < 0x20;
        out.push(if bad { '_' } else { ch });
    }
    let out = out.trim().trim_matches('.').to_string();
    let out = if out.is_empty() {
        "download".to_string()
    } else {
        out
    };
    // Keep well under PATH_MAX limits while preserving the extension.
    if out.chars().count() > 200 {
        out.chars().take(200).collect()
    } else {
        out
    }
}

/// Best-effort filename from the final URL path.
pub fn filename_from_url(url: &Url) -> Option<String> {
    let last = url.path_segments()?.rfind(|s| !s.is_empty())?;
    let decoded = percent_encoding::percent_decode_str(last).decode_utf8_lossy();
    let name = sanitize_filename(&decoded);
    if name.is_empty() {
        None
    } else {
        Some(name)
    }
}

/// Return `dir/name`, or `dir/stem (n).ext` if it already exists, so we never
/// silently overwrite a user's file.
pub fn unique_path(dir: &Path, name: &str) -> PathBuf {
    let candidate = dir.join(name);
    if !candidate.exists() {
        return candidate;
    }

    let stem = Path::new(name)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("download");
    let ext = Path::new(name).extension().and_then(|s| s.to_str());

    for n in 1..10_000u32 {
        let fname = match ext {
            Some(e) => format!("{stem} ({n}).{e}"),
            None => format!("{stem} ({n})"),
        };
        let p = dir.join(fname);
        if !p.exists() {
            return p;
        }
    }

    dir.join(format!("{stem}-{}", std::process::id()))
}

/// Path of the sidecar resume-state file for a download target.
pub fn state_path(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(".dmstate");
    PathBuf::from(name)
}

/// File extension implied by a MIME type. Many download endpoints omit the
/// extension from the URL and `Content-Disposition`, but still send a useful
/// `Content-Type` (for example `application/x-rar-compressed`).
pub fn extension_for_content_type(content_type: Option<&str>) -> Option<&'static str> {
    let mime = content_type?.split(';').next()?.trim().to_ascii_lowercase();
    Some(match mime.as_str() {
        "application/x-rar-compressed" | "application/vnd.rar" | "application/x-rar" => "rar",
        "application/zip" | "application/x-zip-compressed" => "zip",
        "application/x-7z-compressed" => "7z",
        "application/x-tar" => "tar",
        "application/gzip" | "application/x-gzip" => "gz",
        "application/x-bzip2" => "bz2",
        "application/x-xz" => "xz",
        "application/zstd" => "zst",
        "application/pdf" => "pdf",
        "application/x-msdownload"
        | "application/vnd.microsoft.portable-executable"
        | "application/x-msdos-program"
        | "application/x-dosexec" => "exe",
        "application/vnd.android.package-archive" => "apk",
        "application/x-iso9660-image" | "application/x-cd-image" => "iso",
        "application/x-apple-diskimage" => "dmg",
        "application/x-msi" | "application/x-ms-installer" => "msi",
        "application/x-deb" | "application/vnd.debian.binary-package" => "deb",
        "application/x-rpm" => "rpm",
        "application/msword" => "doc",
        "application/vnd.openxmlformats-officedocument.wordprocessingml.document" => "docx",
        "application/vnd.ms-excel" => "xls",
        "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet" => "xlsx",
        "application/vnd.ms-powerpoint" => "ppt",
        "application/vnd.openxmlformats-officedocument.presentationml.presentation" => "pptx",
        "application/epub+zip" => "epub",
        "application/x-shockwave-flash" => "swf",
        "audio/mpeg" => "mp3",
        "audio/mp4" | "audio/x-m4a" => "m4a",
        "audio/aac" => "aac",
        "audio/flac" | "audio/x-flac" => "flac",
        "audio/ogg" => "ogg",
        "audio/wav" | "audio/x-wav" => "wav",
        "audio/opus" => "opus",
        "video/mp4" => "mp4",
        "video/webm" => "webm",
        "video/x-matroska" => "mkv",
        "video/quicktime" => "mov",
        "video/x-msvideo" => "avi",
        "video/x-flv" => "flv",
        "video/mp2t" => "ts",
        "application/vnd.apple.mpegurl" | "application/x-mpegurl" => "m3u8",
        "application/dash+xml" => "mpd",
        "image/jpeg" => "jpg",
        "image/png" => "png",
        "image/gif" => "gif",
        "image/webp" => "webp",
        "image/avif" => "avif",
        "image/bmp" => "bmp",
        "image/svg+xml" => "svg",
        "image/tiff" => "tiff",
        "font/ttf" => "ttf",
        "font/otf" => "otf",
        "font/woff" => "woff",
        "font/woff2" => "woff2",
        "text/plain" => "txt",
        "text/html" => "html",
        "text/css" => "css",
        "text/csv" => "csv",
        "application/json" => "json",
        "application/xml" | "text/xml" => "xml",
        _ => return None,
    })
}

/// Extension from the last path segment of a URL, if it looks like one.
pub fn extension_from_url(url: &Url) -> Option<String> {
    let last = url.path_segments()?.rfind(|s| !s.is_empty())?;
    let decoded = percent_encoding::percent_decode_str(last).decode_utf8_lossy();
    let ext = Path::new(decoded.as_ref()).extension()?.to_str()?;
    let ext = ext.to_ascii_lowercase();
    if ext.is_empty() || ext.len() > 12 || !ext.chars().all(|ch| ch.is_ascii_alphanumeric()) {
        None
    } else {
        Some(ext)
    }
}

/// Detect a file type from its leading bytes. Used as a last-resort fallback
/// when the server sends neither a useful filename nor a useful content type.
pub fn extension_from_magic(head: &[u8]) -> Option<&'static str> {
    if head.starts_with(b"Rar!\x1a\x07") {
        return Some("rar");
    }
    if head.starts_with(b"PK\x03\x04")
        || head.starts_with(b"PK\x05\x06")
        || head.starts_with(b"PK\x07\x08")
    {
        return Some("zip");
    }
    if head.starts_with(b"7z\xbc\xaf\x27\x1c") {
        return Some("7z");
    }
    if head.starts_with(b"%PDF-") {
        return Some("pdf");
    }
    if head.starts_with(b"\x1f\x8b") {
        return Some("gz");
    }
    if head.starts_with(b"BZh") {
        return Some("bz2");
    }
    if head.starts_with(b"\xfd7zXZ\x00") {
        return Some("xz");
    }
    if head.starts_with(b"\x28\xb5\x2f\xfd") {
        return Some("zst");
    }
    if head.len() >= 262 && &head[257..262] == b"ustar" {
        return Some("tar");
    }
    if head.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Some("png");
    }
    if head.starts_with(b"\xff\xd8\xff") {
        return Some("jpg");
    }
    if head.starts_with(b"GIF87a") || head.starts_with(b"GIF89a") {
        return Some("gif");
    }
    if head.len() >= 12 && &head[0..4] == b"RIFF" {
        return match &head[8..12] {
            b"WEBP" => Some("webp"),
            b"WAVE" => Some("wav"),
            b"AVI " => Some("avi"),
            _ => None,
        };
    }
    if head.len() >= 12 && &head[4..8] == b"ftyp" {
        return match &head[8..12] {
            b"M4A " => Some("m4a"),
            b"qt  " => Some("mov"),
            b"heic" | b"heix" | b"mif1" => Some("heic"),
            b"avif" => Some("avif"),
            _ => Some("mp4"),
        };
    }
    if head.starts_with(b"fLaC") {
        return Some("flac");
    }
    if head.starts_with(b"OggS") {
        return Some("ogg");
    }
    if head.starts_with(b"ID3") || (head.len() > 1 && head[0] == 0xff && head[1] & 0xe0 == 0xe0) {
        return Some("mp3");
    }
    if head.starts_with(b"FLV\x01") {
        return Some("flv");
    }
    if head.starts_with(b"BM") {
        return Some("bmp");
    }
    if head.starts_with(b"II*\x00") || head.starts_with(b"MM\x00*") {
        return Some("tiff");
    }
    if head.starts_with(b"SQLite format 3\x00") {
        return Some("db");
    }
    if head.starts_with(b"\x7fELF") {
        return Some("elf");
    }
    if head.starts_with(b"MZ") {
        return Some("exe");
    }
    if head.starts_with(b"d8:announce") {
        return Some("torrent");
    }
    None
}

/// If `path` has no extension, sniff its first bytes and rename it in place.
/// Best effort: on any I/O error, the original path is returned unchanged.
pub fn add_extension_from_magic(path: PathBuf) -> PathBuf {
    if path.extension().is_some() {
        return path;
    }

    let mut head = [0u8; 512];
    let read = {
        use std::io::Read;
        std::fs::File::open(&path).and_then(|mut file| file.read(&mut head))
    };
    let Ok(n) = read else {
        return path;
    };
    let Some(ext) = extension_from_magic(&head[..n]) else {
        return path;
    };
    let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
        return path;
    };
    let new_name = format!("{name}.{ext}");
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let target = unique_path(parent, &new_name);
    match std::fs::rename(&path, &target) {
        Ok(()) => target,
        Err(_) => path,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitizes_illegal_characters() {
        assert_eq!(sanitize_filename("a/b\\c:d*e?f"), "a_b_c_d_e_f");
        assert_eq!(sanitize_filename("  ..hidden..  "), "hidden");
        assert_eq!(sanitize_filename(""), "download");
    }

    #[test]
    fn extracts_name_from_url() {
        let u = Url::parse("https://example.com/files/My%20Video.mp4?x=1").unwrap();
        assert_eq!(filename_from_url(&u).as_deref(), Some("My Video.mp4"));
    }

    #[test]
    fn state_path_appends_suffix() {
        let p = state_path(Path::new("/tmp/a.bin"));
        assert_eq!(p, Path::new("/tmp/a.bin.dmstate"));
    }

    #[test]
    fn maps_common_content_types_to_extensions() {
        assert_eq!(
            extension_for_content_type(Some("application/x-rar-compressed")),
            Some("rar")
        );
        assert_eq!(
            extension_for_content_type(Some("application/zip; charset=binary")),
            Some("zip")
        );
        assert_eq!(extension_for_content_type(Some("video/mp4")), Some("mp4"));
        assert_eq!(
            extension_for_content_type(Some("application/octet-stream")),
            None
        );
        assert_eq!(extension_for_content_type(None), None);
    }

    #[test]
    fn extracts_extension_from_url() {
        let url = Url::parse("https://example.com/download/file.RAR?token=1").unwrap();
        assert_eq!(extension_from_url(&url).as_deref(), Some("rar"));
        let url = Url::parse("https://example.com/download/12345").unwrap();
        assert_eq!(extension_from_url(&url), None);
    }

    #[test]
    fn detects_magic_bytes() {
        assert_eq!(
            extension_from_magic(b"Rar!\x1a\x07\x01\x00rest"),
            Some("rar")
        );
        assert_eq!(extension_from_magic(b"PK\x03\x04rest"), Some("zip"));
        assert_eq!(extension_from_magic(b"%PDF-1.7"), Some("pdf"));
        assert_eq!(extension_from_magic(b"\x1f\x8b\x08"), Some("gz"));
        assert_eq!(extension_from_magic(b"not a known file"), None);
    }
}
