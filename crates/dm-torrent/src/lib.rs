//! Torrent and magnet-link support, built on [`librqbit`].
//!
//! The wrapper keeps librqbit types out of the rest of the application: callers
//! get plain [`TorrentProgress`] snapshots and a small job handle.

use std::path::PathBuf;
use std::sync::Arc;

use serde::Serialize;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("torrent engine error: {0}")]
    Engine(String),
}

pub type Result<T> = std::result::Result<T, Error>;

fn engine_err(err: impl std::fmt::Display) -> Error {
    Error::Engine(err.to_string())
}

/// Owns the librqbit session (DHT, trackers, peer connections) for the app.
pub struct TorrentEngine {
    session: Arc<librqbit::Session>,
}

impl TorrentEngine {
    /// Create a session whose default download folder is `download_dir`.
    pub async fn new(download_dir: PathBuf) -> Result<Self> {
        std::fs::create_dir_all(&download_dir).map_err(engine_err)?;
        let session = librqbit::Session::new(download_dir)
            .await
            .map_err(engine_err)?;
        Ok(Self { session })
    }

    /// Add a magnet link, an HTTP(S) `.torrent` URL, or any source understood
    /// by librqbit. `output_dir` overrides the session default for this torrent,
    /// which lets the app change its download folder at runtime.
    pub async fn add(
        &self,
        source: &str,
        paused: bool,
        output_dir: Option<PathBuf>,
    ) -> Result<TorrentJob> {
        let add = librqbit::AddTorrent::from_url(source.to_string());
        self.add_inner(add, paused, output_dir).await
    }

    /// Add a `.torrent` file that is already in memory.
    pub async fn add_bytes(
        &self,
        bytes: Vec<u8>,
        paused: bool,
        output_dir: Option<PathBuf>,
    ) -> Result<TorrentJob> {
        let add = librqbit::AddTorrent::from_bytes(bytes);
        self.add_inner(add, paused, output_dir).await
    }

    async fn add_inner(
        &self,
        add: librqbit::AddTorrent<'_>,
        paused: bool,
        output_dir: Option<PathBuf>,
    ) -> Result<TorrentJob> {
        let opts = librqbit::AddTorrentOptions {
            paused,
            output_folder: output_dir.map(|path| path.to_string_lossy().into_owned()),
            ..Default::default()
        };
        let response = self
            .session
            .add_torrent(add, Some(opts))
            .await
            .map_err(engine_err)?;
        let handle = response
            .into_handle()
            .ok_or_else(|| Error::Engine("torrent is already being downloaded".into()))?;
        Ok(TorrentJob {
            handle,
            session: self.session.clone(),
        })
    }
}

/// A cheap, cloneable handle to one torrent inside the session.
#[derive(Clone)]
pub struct TorrentJob {
    handle: Arc<librqbit::ManagedTorrent>,
    session: Arc<librqbit::Session>,
}

/// Serializable snapshot the UI can render.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TorrentProgress {
    pub name: Option<String>,
    pub state: String,
    pub error: Option<String>,
    pub progress_bytes: u64,
    pub total_bytes: u64,
    pub uploaded_bytes: u64,
    pub finished: bool,
}

impl TorrentJob {
    pub fn id(&self) -> usize {
        self.handle.id()
    }

    pub fn name(&self) -> Option<String> {
        self.handle.name()
    }

    /// Absolute path of the payload (a directory for multi-file torrents).
    pub fn output_path(&self) -> PathBuf {
        let folder = self.handle.output_folder().to_path_buf();
        match self.handle.name() {
            Some(name) => folder.join(name),
            None => folder,
        }
    }

    pub fn progress(&self) -> TorrentProgress {
        let stats = self.handle.stats();
        let state = if stats.finished {
            "completed"
        } else {
            match stats.state {
                librqbit::TorrentStatsState::Initializing { paused } => {
                    if paused {
                        "paused"
                    } else {
                        "initializing"
                    }
                }
                librqbit::TorrentStatsState::Live => "downloading",
                librqbit::TorrentStatsState::Paused => "paused",
                librqbit::TorrentStatsState::Error => "error",
            }
        };
        TorrentProgress {
            name: self.handle.name(),
            state: state.to_string(),
            error: stats.error.clone(),
            progress_bytes: stats.progress_bytes,
            total_bytes: stats.total_bytes,
            uploaded_bytes: stats.uploaded_bytes,
            finished: stats.finished,
        }
    }

    pub fn is_paused(&self) -> bool {
        self.handle.is_paused()
    }

    pub async fn pause(&self) -> Result<()> {
        self.session.pause(&self.handle).await.map_err(engine_err)
    }

    pub async fn resume(&self) -> Result<()> {
        self.session.unpause(&self.handle).await.map_err(engine_err)
    }

    pub async fn wait_until_completed(&self) -> Result<()> {
        self.handle.wait_until_completed().await.map_err(engine_err)
    }

    /// Remove the torrent from the session; optionally delete its files.
    pub async fn remove(&self, delete_files: bool) -> Result<()> {
        self.session
            .delete(
                librqbit::api::TorrentIdOrHash::Id(self.handle.id()),
                delete_files,
            )
            .await
            .map_err(engine_err)
    }
}
