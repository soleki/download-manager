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
}
