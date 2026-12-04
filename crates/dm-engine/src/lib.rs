//! `dm-engine` — a segmented, resumable, multi-connection HTTP(S) download engine.
//!
//! The engine is intentionally UI-agnostic: it knows nothing about browsers,
//! databases or windows. It accepts a URL plus [`DownloadOptions`], reports
//! [`Progress`] through a channel, honours a [`CancellationToken`] for
//! pause/cancel, and returns a [`DownloadOutcome`].
//!
//! ```
//! # async fn demo() -> dm_engine::Result<()> {
//! use dm_engine::{DownloadOptions, Downloader};
//!
//! let engine = Downloader::new()?;
//! let outcome = engine
//!     .download(
//!         "https://example.com/big.iso",
//!         DownloadOptions::default(),
//!         None,
//!         None,
//!     )
//!     .await?;
//! println!("{outcome:?}");
//! # Ok(())
//! # }
//! ```

pub mod downloader;
pub mod error;
pub mod probe;
pub mod rate;
pub mod state;
pub mod util;

pub use downloader::{
    plan_segments, resolve_special_url, DownloadOptions, DownloadOutcome, Downloader, Progress,
};
pub use error::{Error, Result};
pub use probe::RemoteInfo;
