use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::error::Result;

/// Progress of a single segment. `done` is the number of bytes already
/// written starting at `start`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SegmentState {
    pub start: u64,
    pub end: u64,
    pub done: u64,
}

/// Everything needed to resume a download after a pause or a crash.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DownloadState {
    pub version: u32,
    pub url: String,
    pub final_url: String,
    pub etag: Option<String>,
    pub last_modified: Option<String>,
    pub total: u64,
    pub ranges: bool,
    pub filename: String,
    pub segments: Vec<SegmentState>,
    pub sha256: Option<String>,
}

/// Load a state file. Missing files and corrupt JSON both yield `Ok(None)` so a
/// damaged sidecar can never block a fresh download.
pub async fn load(path: &Path) -> Result<Option<DownloadState>> {
    match tokio::fs::read(path).await {
        Ok(bytes) => match serde_json::from_slice::<DownloadState>(&bytes) {
            Ok(state) => Ok(Some(state)),
            Err(err) => {
                tracing::warn!(path = %path.display(), %err, "ignoring corrupt download state");
                Ok(None)
            }
        },
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err.into()),
    }
}

/// Atomically persist a state file (write temp + rename).
pub async fn save(path: &Path, state: &DownloadState) -> Result<()> {
    let bytes = serde_json::to_vec_pretty(state)?;
    let tmp = path.with_extension("dmstate.tmp");
    tokio::fs::write(&tmp, &bytes).await?;
    tokio::fs::rename(&tmp, path).await?;
    Ok(())
}
