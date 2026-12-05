use std::fs;
use std::path::PathBuf;

fn main() {
    tauri_build::build();
    copy_tdln_binary();
}

/// If the repository ships a local `tdln` binary, place it next to the built
/// executable so Telegram downloads work even when the app is started from
/// the target directory by double-clicking it.
fn copy_tdln_binary() {
    let Ok(manifest_dir) = std::env::var("CARGO_MANIFEST_DIR") else {
        return;
    };
    let repo_root = PathBuf::from(&manifest_dir)
        .parent()
        .and_then(|path| path.parent())
        .map(PathBuf::from);
    let Some(repo_root) = repo_root else {
        return;
    };

    let name = if cfg!(windows) { "tdln.exe" } else { "tdln" };
    let source = repo_root.join("telegram download").join(name);
    if !source.is_file() {
        return;
    }

    let Ok(out_dir) = std::env::var("OUT_DIR") else {
        return;
    };
    // target/<profile>/build/<package>/<hash>/out -> target/<profile>
    let Some(profile_dir) = PathBuf::from(out_dir)
        .ancestors()
        .find(|path| path.file_name().and_then(|name| name.to_str()) == Some("build"))
        .and_then(|path| path.parent())
        .map(PathBuf::from)
    else {
        return;
    };
    let destination = profile_dir.join(name);

    let same = fs::metadata(&destination).ok().map(|meta| meta.len())
        == fs::metadata(&source).ok().map(|meta| meta.len());
    if !same {
        let _ = fs::copy(&source, &destination);
    }
}
