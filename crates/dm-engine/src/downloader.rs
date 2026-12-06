//! The segmented download engine.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use futures_util::StreamExt;
use reqwest::header::{ACCEPT_ENCODING, IF_RANGE, RANGE};
use reqwest::{Client, StatusCode};
use sha2::{Digest, Sha256};
use tokio::sync::mpsc;
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;
use url::Url;

use crate::error::{Error, Result};
use crate::probe::{self, RemoteInfo};
use crate::rate::RateLimiter;
use crate::state::{self, DownloadState, SegmentState};
use crate::util;

const STATE_VERSION: u32 = 1;

/// Tunables for a single download.
#[derive(Debug, Clone)]
pub struct DownloadOptions {
    /// Directory the file is written to. Created if missing.
    pub output_dir: PathBuf,
    /// Override the filename derived from the server/URL.
    pub filename: Option<String>,
    /// Maximum number of parallel connections (segments) per file.
    pub connections: usize,
    /// Don't create segments smaller than this many bytes.
    pub min_segment_size: u64,
    /// Retries per segment before the download fails.
    pub max_retries: u32,
    /// Optional global speed cap, in bytes per second.
    pub speed_limit: Option<u64>,
    /// Pick up a previous `.dmstate` sidecar if it matches the server.
    pub resume: bool,
    /// Optional expected SHA-256 (hex) of the finished file.
    pub sha256: Option<String>,
}

impl Default for DownloadOptions {
    fn default() -> Self {
        Self {
            output_dir: PathBuf::from("."),
            filename: None,
            connections: 8,
            min_segment_size: 1024 * 1024,
            max_retries: 5,
            speed_limit: None,
            resume: true,
            sha256: None,
        }
    }
}

/// Periodic progress sample.
#[derive(Debug, Clone)]
pub struct Progress {
    pub downloaded: u64,
    pub total: Option<u64>,
    pub speed_bps: f64,
    pub eta_secs: Option<f64>,
    pub connections: usize,
}

/// Result of a download attempt.
#[derive(Debug, Clone)]
pub enum DownloadOutcome {
    Completed {
        path: PathBuf,
        bytes: u64,
        sha256: Option<String>,
    },
    Paused {
        path: PathBuf,
        downloaded: u64,
    },
}

/// Special handling for known file hosters that require extra steps.
/// Returns a processed URL that can be downloaded directly.
pub async fn resolve_special_url(client: &Client, url: &str) -> Result<String> {
    let parsed = Url::parse(url)?;
    let host = parsed.host_str().unwrap_or("").to_ascii_lowercase();

    // Telegram (t.me, telegram.me, web.telegram.org)
    if host.ends_with("t.me") || host.ends_with("telegram.me") || host.ends_with("web.telegram.org")
    {
        // For t.me/message links, try to extract the actual media URL
        let media_url = extract_telegram_media_url(client, url).await?;
        if let Some(m) = media_url {
            return Ok(m);
        }
        // Fallback: follow redirects
        let resp = client.get(url).send().await?;
        let final_url = resp.url().to_string();
        if final_url != url {
            return Ok(final_url);
        }
    }

    // Mega (mega.nz, mega.co.nz)
    if host.ends_with("mega.nz") || host.ends_with("mega.co.nz") {
        // Try to extract file download URL using Mega's web API
        let mega_url = extract_mega_download_url(client, url).await?;
        if let Some(m) = mega_url {
            return Ok(m);
        }
        // Fallback: follow redirects
        let resp = client.get(url).send().await?;
        let final_url = resp.url().to_string();
        if final_url != url {
            return Ok(final_url);
        }
    }

    Ok(url.to_string())
}

/// Try to extract the actual media file URL from a Telegram message link
async fn extract_telegram_media_url(client: &Client, url: &str) -> Result<Option<String>> {
    // Fetch the message page HTML
    let resp = client.get(url).send().await?;
    let html = resp.text().await?;

    // Look for the actual media/video URL in the HTML using simple string search
    // Telegram web pages embed the media URL in various ways
    let search_patterns = [
        r#"data-video-url=""#,
        r#"data-audio-url=""#,
        r#"data-document-url=""#,
        r#"href=""#,
        r#"src=""#,
        r#"content=""#,
    ];

    for pattern in search_patterns {
        let mut start = 0;
        while let Some(pos) = html[start..].find(pattern) {
            let actual_pos = start + pos + pattern.len();
            let remaining = &html[actual_pos..];

            // Find the end quote
            if let Some(end) = remaining.find('"') {
                let candidate = &remaining[..end];
                if candidate.starts_with("http")
                    && (candidate.contains(".mp4")
                        || candidate.contains(".webm")
                        || candidate.contains(".mkv")
                        || candidate.contains(".mp3")
                        || candidate.contains(".m4a")
                        || candidate.contains(".flac")
                        || candidate.contains(".zip")
                        || candidate.contains(".rar")
                        || candidate.contains(".7z"))
                {
                    return Ok(Some(candidate.to_string()));
                }
            }
            start = actual_pos + 1;
        }
    }

    Ok(None)
}

/// Try to extract a direct download URL from a Mega link
async fn extract_mega_download_url(_client: &Client, url: &str) -> Result<Option<String>> {
    // Mega links can be:
    // - File: https://mega.nz/file/FILEID#KEY
    // - Folder: https://mega.nz/folder/FOLDERID#KEY
    // - Old format: https://mega.co.nz/#!FILEID!KEY

    let parsed = Url::parse(url)?;
    let path = parsed.path();
    let fragment = parsed.fragment().unwrap_or("");

    // Check if it's a file link with a key
    if path.contains("/file/") && !fragment.is_empty() {
        let file_id = path
            .split("/file/")
            .nth(1)
            .and_then(|s| s.split('/').next())
            .ok_or_else(|| crate::error::Error::Other("Invalid Mega file URL".into()))?;
        let download_url = format!("https://mega.nz/file/{}/download?key={}", file_id, fragment);
        return Ok(Some(download_url));
    }

    // Old format: /#!FILEID!KEY
    if path == "/#!" || path.starts_with("/#!") {
        let parts: Vec<&str> = path.split('!').collect();
        if parts.len() >= 3 {
            let file_id = parts[1];
            let key = parts[2];
            let download_url = format!("https://mega.nz/file/{}/download?key={}", file_id, key);
            return Ok(Some(download_url));
        }
    }

    // For folder links, we can't easily download individual files without the Mega API
    // The user would need to use the browser extension or Mega's web interface

    Ok(None)
}

#[derive(Debug)]
struct Segment {
    start: u64,
    /// Inclusive end; `u64::MAX` means "unknown / until EOF".
    end: u64,
    done: AtomicU64,
    /// Whether this segment is safe to request with a `Range` header and
    /// resume from `done`.
    ranged: bool,
}

impl Segment {
    fn new(start: u64, end: u64, done: u64, ranged: bool) -> Self {
        Self {
            start,
            end,
            done: AtomicU64::new(done),
            ranged,
        }
    }

    /// Length of the segment, or `None` when the total size is unknown.
    fn len(&self) -> Option<u64> {
        if self.end == u64::MAX {
            None
        } else {
            Some(self.end - self.start + 1)
        }
    }
}

/// Split `total` bytes into up to `connections` contiguous, inclusive ranges.
pub fn plan_segments(total: u64, connections: usize, min_segment_size: u64) -> Vec<(u64, u64)> {
    if total == 0 {
        return Vec::new();
    }
    let min = min_segment_size.max(1);
    let count = (connections.max(1) as u64).min(total / min).max(1);
    let base = total / count;
    let rem = total % count;

    let mut out = Vec::with_capacity(count as usize);
    let mut start = 0u64;
    for i in 0..count {
        let mut len = base;
        if i < rem {
            len += 1;
        }
        let end = start + len - 1;
        out.push((start, end));
        start = end + 1;
    }
    out
}

/// Cloned per download so the monitor task can persist consistent snapshots.
#[derive(Clone)]
struct StateTemplate {
    url: String,
    final_url: String,
    etag: Option<String>,
    last_modified: Option<String>,
    total: u64,
    ranges: bool,
    filename: String,
    sha256: Option<String>,
}

impl StateTemplate {
    fn snapshot(&self, segments: &[Arc<Segment>]) -> DownloadState {
        DownloadState {
            version: STATE_VERSION,
            url: self.url.clone(),
            final_url: self.final_url.clone(),
            etag: self.etag.clone(),
            last_modified: self.last_modified.clone(),
            total: self.total,
            ranges: self.ranges,
            filename: self.filename.clone(),
            segments: segments
                .iter()
                .map(|s| SegmentState {
                    start: s.start,
                    end: s.end,
                    done: s.done.load(Ordering::SeqCst),
                })
                .collect(),
            sha256: self.sha256.clone(),
        }
    }
}

/// The download engine. Cheap to clone; the inner HTTP client is shared.
#[derive(Clone)]
pub struct Downloader {
    pub client: Client,
}

impl Downloader {
    pub fn new() -> Result<Self> {
        Self::with_user_agent(concat!("dm-engine/", env!("CARGO_PKG_VERSION")))
    }

    pub fn with_user_agent(user_agent: &str) -> Result<Self> {
        let client = Client::builder()
            .user_agent(user_agent)
            .connect_timeout(Duration::from_secs(30))
            .pool_max_idle_per_host(32)
            .build()?;
        Ok(Self { client })
    }

    /// Download `url`.
    ///
    /// * `cancel` — cancel the token to pause; resumable progress is saved to a
    ///   `.dmstate` sidecar and `Paused` is returned.
    /// * `progress` — optional channel receiving a sample roughly every 400 ms.
    pub async fn download(
        &self,
        url: &str,
        opts: DownloadOptions,
        cancel: Option<CancellationToken>,
        progress: Option<mpsc::UnboundedSender<Progress>>,
    ) -> Result<DownloadOutcome> {
        let cancel = cancel.unwrap_or_default();
        let info = probe::probe(&self.client, url).await?;

        // A page URL (or an expired direct link) often returns HTTP 200 with an
        // HTML body. Saving that as the "download" is never what the user
        // wanted, so fail loudly instead of storing a broken file.
        let html_response = info
            .content_type
            .as_deref()
            .map(|value| {
                let value = value.to_ascii_lowercase();
                value.starts_with("text/html") || value.starts_with("application/xhtml")
            })
            .unwrap_or(false);
        if html_response {
            let lower_path = info.url.path().to_ascii_lowercase();
            let explicit_html = lower_path.ends_with(".html")
                || lower_path.ends_with(".htm")
                || lower_path.ends_with(".xhtml")
                || opts
                    .filename
                    .as_deref()
                    .map(|name| {
                        let name = name.to_ascii_lowercase();
                        name.ends_with(".html")
                            || name.ends_with(".htm")
                            || name.ends_with(".xhtml")
                    })
                    .unwrap_or(false);
            if !explicit_html {
                return Err(Error::Other(
                    "The server returned a web page (HTML), not a downloadable file".into(),
                ));
            }
        }

        let ranges = info.ranges && info.total.is_some();
        let total = info.total.unwrap_or(0);

        let mut name = opts
            .filename
            .clone()
            .or_else(|| info.filename.clone())
            .or_else(|| util::filename_from_url(&info.url))
            .unwrap_or_else(|| "download".to_string());
        name = util::sanitize_filename(&name);

        // Servers frequently send a filename with no extension. Fill it in from
        // the content type, then from the final URL (e.g. `file` + rar). This
        // also fixes names suggested by browsers that omit the extension.
        if Path::new(&name).extension().is_none() {
            if let Some(ext) = util::extension_for_content_type(info.content_type.as_deref())
                .map(str::to_string)
                .or_else(|| util::extension_from_url(&info.url))
            {
                name = format!("{name}.{ext}");
            }
        }

        std::fs::create_dir_all(&opts.output_dir)?;

        // Try to pick up an existing sidecar before choosing the target path.
        let candidate = opts.output_dir.join(&name);
        let candidate_state = util::state_path(&candidate);

        let mut resume_state = if opts.resume && ranges {
            state::load(&candidate_state).await?
        } else {
            None
        };

        if let Some(st) = resume_state.as_ref() {
            let compatible = state_is_compatible(st, url, total, ranges, &info);
            if !compatible || !candidate.exists() {
                resume_state = None;
                let _ = tokio::fs::remove_file(&candidate_state).await;
            }
        }

        let resuming = resume_state.is_some();
        let path = if resuming {
            candidate
        } else {
            util::unique_path(&opts.output_dir, &name)
        };
        let state_path = util::state_path(&path);

        // Truly empty resource: just create the file.
        if total == 0 && ranges {
            std::fs::File::create(&path)?;
            return Ok(DownloadOutcome::Completed {
                path,
                bytes: 0,
                sha256: None,
            });
        }

        let segments: Vec<Arc<Segment>> = match resume_state {
            Some(st) => st
                .segments
                .iter()
                .map(|s| Arc::new(Segment::new(s.start, s.end, s.done, true)))
                .collect(),
            None => {
                let plan = if ranges {
                    plan_segments(total, opts.connections, opts.min_segment_size)
                } else if total > 0 {
                    vec![(0, total - 1)]
                } else {
                    vec![(0, u64::MAX)]
                };
                plan.into_iter()
                    .map(|(start, end)| Arc::new(Segment::new(start, end, 0, ranges)))
                    .collect()
            }
        };

        if segments.is_empty() {
            return Err(Error::Other("server reported an empty resource".into()));
        }

        let file = Arc::new(
            std::fs::OpenOptions::new()
                .create(true)
                .truncate(false)
                .read(true)
                .write(true)
                .open(&path)?,
        );
        if !resuming {
            file.set_len(0)?;
        }
        if total > 0 {
            file.set_len(total)?;
        }

        let initial_done: u64 = segments.iter().map(|s| s.done.load(Ordering::SeqCst)).sum();
        let downloaded = Arc::new(AtomicU64::new(initial_done));
        let limiter = opts
            .speed_limit
            .filter(|r| *r > 0)
            .map(|r| Arc::new(RateLimiter::new(r)));

        let template = StateTemplate {
            url: url.to_string(),
            final_url: info.url.to_string(),
            etag: info.etag.clone(),
            last_modified: info.last_modified.clone(),
            total,
            ranges,
            filename: name.clone(),
            sha256: opts.sha256.clone(),
        };

        let monitor_cancel = CancellationToken::new();
        let monitor = {
            let stop = monitor_cancel.clone();
            let segs = segments.clone();
            let downloaded = Arc::clone(&downloaded);
            let tx = progress.clone();
            let state_path = state_path.clone();
            let template = template.clone();
            tokio::spawn(async move {
                monitor_task(stop, segs, downloaded, tx, state_path, template).await
            })
        };

        let mut join = JoinSet::new();
        for seg in &segments {
            let client = self.client.clone();
            let url = info.url.clone();
            let etag = info.etag.clone();
            let seg = Arc::clone(seg);
            let file = Arc::clone(&file);
            let cancel = cancel.clone();
            let limiter = limiter.clone();
            let downloaded = Arc::clone(&downloaded);
            let max_retries = opts.max_retries;
            join.spawn(async move {
                download_segment(
                    &client,
                    url,
                    seg,
                    file,
                    cancel,
                    limiter,
                    etag,
                    max_retries,
                    downloaded,
                )
                .await
            });
        }

        let mut first_err: Option<Error> = None;
        while let Some(res) = join.join_next().await {
            match res {
                Ok(Ok(())) => {}
                Ok(Err(Error::Cancelled)) => {}
                Ok(Err(err)) => {
                    if first_err.is_none() {
                        first_err = Some(err);
                    }
                    cancel.cancel();
                }
                Err(err) => {
                    if first_err.is_none() {
                        first_err = Some(Error::Other(format!("worker failed: {err}")));
                    }
                    cancel.cancel();
                }
            }
        }

        monitor_cancel.cancel();
        let _ = monitor.await;
        let _ = file.sync_data();

        if let Some(err) = first_err {
            persist(&state_path, &template, &segments).await;
            return Err(err);
        }

        if cancel.is_cancelled() {
            persist(&state_path, &template, &segments).await;
            return Ok(DownloadOutcome::Paused {
                path,
                downloaded: downloaded.load(Ordering::SeqCst),
            });
        }

        let bytes = downloaded.load(Ordering::SeqCst);

        // Final size sanity check for non-resumable downloads.
        if let Some(expected) = info.total {
            if bytes != expected {
                return Err(Error::Other(format!(
                    "size mismatch: expected {expected} bytes, got {bytes}"
                )));
            }
        }

        let mut digest = None;
        if let Some(expected) = &opts.sha256 {
            let actual = sha256_file(&path).await?;
            if !actual.eq_ignore_ascii_case(expected) {
                return Err(Error::ChecksumMismatch {
                    expected: expected.clone(),
                    actual,
                });
            }
            digest = Some(actual);
        }

        if ranges {
            let _ = tokio::fs::remove_file(&state_path).await;
        }

        // Last-resort extension fix: if headers and URL told us nothing, sniff
        // the file signature so archives/binaries still open correctly.
        let path = util::add_extension_from_magic(path);

        Ok(DownloadOutcome::Completed {
            path,
            bytes,
            sha256: digest,
        })
    }
}

fn state_is_compatible(
    st: &DownloadState,
    url: &str,
    total: u64,
    ranges: bool,
    info: &RemoteInfo,
) -> bool {
    if st.version != STATE_VERSION || st.url != url || st.total != total || st.ranges != ranges {
        return false;
    }
    if let (Some(a), Some(b)) = (st.etag.as_deref(), info.etag.as_deref()) {
        if a != b {
            return false;
        }
    }
    if let (Some(a), Some(b)) = (st.last_modified.as_deref(), info.last_modified.as_deref()) {
        if a != b {
            return false;
        }
    }
    if st.segments.is_empty() {
        return false;
    }

    // Segments must cover [0, total) exactly, in order.
    let mut expected_start = 0u64;
    for s in &st.segments {
        if s.start != expected_start || s.end < s.start {
            return false;
        }
        let len = s.end - s.start + 1;
        if s.done > len {
            return false;
        }
        expected_start = s.end + 1;
    }
    expected_start == total
}

async fn monitor_task(
    stop: CancellationToken,
    segments: Vec<Arc<Segment>>,
    downloaded: Arc<AtomicU64>,
    tx: Option<mpsc::UnboundedSender<Progress>>,
    state_path: PathBuf,
    template: StateTemplate,
) {
    let mut ticker = tokio::time::interval(Duration::from_millis(400));
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

    let mut last_bytes = downloaded.load(Ordering::SeqCst);
    let mut last_time = Instant::now();
    let mut ticks: u64 = 0;

    loop {
        tokio::select! {
            _ = stop.cancelled() => break,
            _ = ticker.tick() => {
                let now_bytes = downloaded.load(Ordering::SeqCst);
                let elapsed = last_time.elapsed().as_secs_f64().max(0.001);
                let speed = now_bytes.saturating_sub(last_bytes) as f64 / elapsed;
                last_bytes = now_bytes;
                last_time = Instant::now();

                if let Some(tx) = &tx {
                    let total = if template.total > 0 { Some(template.total) } else { None };
                    let eta = total.and_then(|t| {
                        if speed > 0.0 && t > now_bytes {
                            Some((t - now_bytes) as f64 / speed)
                        } else {
                            None
                        }
                    });
                    let _ = tx.send(Progress {
                        downloaded: now_bytes,
                        total,
                        speed_bps: speed,
                        eta_secs: eta,
                        connections: segments.len(),
                    });
                }

                ticks += 1;
                if ticks % 5 == 0 {
                    persist(&state_path, &template, &segments).await;
                }
            }
        }
    }
}

async fn persist(path: &Path, template: &StateTemplate, segments: &[Arc<Segment>]) {
    if !template.ranges || template.total == 0 {
        return;
    }
    let snapshot = template.snapshot(segments);
    if let Err(err) = state::save(path, &snapshot).await {
        tracing::warn!(path = %path.display(), %err, "failed to save download state");
    }
}

#[allow(clippy::too_many_arguments)]
async fn download_segment(
    client: &Client,
    url: Url,
    seg: Arc<Segment>,
    file: Arc<std::fs::File>,
    cancel: CancellationToken,
    limiter: Option<Arc<RateLimiter>>,
    etag: Option<String>,
    max_retries: u32,
    downloaded: Arc<AtomicU64>,
) -> Result<()> {
    let mut attempts: u32 = 0;

    'outer: loop {
        if cancel.is_cancelled() {
            return Err(Error::Cancelled);
        }

        let done = seg.done.load(Ordering::SeqCst);
        let len = seg.len();
        if let Some(len) = len {
            if done >= len {
                return Ok(());
            }
        }

        let mut req = client.get(url.clone()).header(ACCEPT_ENCODING, "identity");
        if seg.ranged {
            let start = seg.start + done;
            req = req.header(RANGE, format!("bytes={start}-{}", seg.end));
            if let Some(tag) = etag.as_deref() {
                if !tag.is_empty() && !tag.starts_with("W/") {
                    req = req.header(IF_RANGE, tag);
                }
            }
        }

        let resp = match req.send().await {
            Ok(resp) => resp,
            Err(err) => {
                attempts += 1;
                if attempts > max_retries {
                    return Err(err.into());
                }
                backoff(attempts).await;
                continue 'outer;
            }
        };

        let status = resp.status();
        if status == StatusCode::RANGE_NOT_SATISFIABLE && seg.ranged {
            // Our range is already fully satisfied.
            return Ok(());
        }
        if !status.is_success() {
            attempts += 1;
            if attempts > max_retries {
                return Err(Error::HttpStatus(status.as_u16()));
            }
            backoff(attempts).await;
            continue 'outer;
        }
        if seg.ranged && status != StatusCode::PARTIAL_CONTENT {
            return Err(Error::RangeUnsupported);
        }

        let mut stream = resp.bytes_stream();
        loop {
            if cancel.is_cancelled() {
                return Err(Error::Cancelled);
            }
            match stream.next().await {
                None => break,
                Some(Ok(chunk)) => {
                    if chunk.is_empty() {
                        continue;
                    }
                    let done_now = seg.done.load(Ordering::SeqCst);
                    let mut chunk: &[u8] = &chunk;
                    if let Some(len) = len {
                        let allowed = (len - done_now) as usize;
                        if allowed == 0 {
                            break;
                        }
                        if chunk.len() > allowed {
                            chunk = &chunk[..allowed];
                        }
                    }
                    if let Some(limiter) = &limiter {
                        limiter.acquire(chunk.len() as u64).await;
                    }
                    if cancel.is_cancelled() {
                        return Err(Error::Cancelled);
                    }
                    let offset = seg.start + done_now;
                    write_all_at(&file, chunk, offset)?;
                    seg.done.fetch_add(chunk.len() as u64, Ordering::SeqCst);
                    downloaded.fetch_add(chunk.len() as u64, Ordering::SeqCst);
                    attempts = 0;
                }
                Some(Err(_err)) => {
                    if !seg.ranged {
                        return Err(Error::Other(
                            "connection lost during a non-resumable download".into(),
                        ));
                    }
                    attempts += 1;
                    if attempts > max_retries {
                        return Err(Error::Other("connection lost".into()));
                    }
                    backoff(attempts).await;
                    continue 'outer;
                }
            }
        }

        let done = seg.done.load(Ordering::SeqCst);
        match len {
            Some(len) if done >= len => return Ok(()),
            Some(_) if seg.ranged => {
                attempts += 1;
                if attempts > max_retries {
                    return Err(Error::Other(
                        "connection closed before the segment completed".into(),
                    ));
                }
                backoff(attempts).await;
                continue 'outer;
            }
            Some(_) => {
                return Err(Error::Other(
                    "connection closed before the download completed".into(),
                ))
            }
            None => return Ok(()),
        }
    }
}

async fn backoff(attempt: u32) {
    let ms = 250u64.saturating_mul(1u64 << attempt.min(5));
    tokio::time::sleep(Duration::from_millis(ms.min(8_000))).await;
}

fn write_all_at(file: &std::fs::File, mut buf: &[u8], mut offset: u64) -> std::io::Result<()> {
    while !buf.is_empty() {
        let n = write_at(file, buf, offset)?;
        if n == 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::WriteZero,
                "failed to write the whole buffer",
            ));
        }
        buf = &buf[n..];
        offset += n as u64;
    }
    Ok(())
}

#[cfg(windows)]
fn write_at(file: &std::fs::File, buf: &[u8], offset: u64) -> std::io::Result<usize> {
    use std::os::windows::fs::FileExt;
    file.seek_write(buf, offset)
}

#[cfg(unix)]
fn write_at(file: &std::fs::File, buf: &[u8], offset: u64) -> std::io::Result<usize> {
    use std::os::unix::fs::FileExt;
    file.write_at(buf, offset)
}

async fn sha256_file(path: &Path) -> Result<String> {
    let path = path.to_owned();
    let digest = tokio::task::spawn_blocking(move || -> std::io::Result<String> {
        use std::io::Read;
        let mut file = std::fs::File::open(&path)?;
        let mut hasher = Sha256::new();
        let mut buf = [0u8; 64 * 1024];
        loop {
            let n = file.read(&mut buf)?;
            if n == 0 {
                break;
            }
            hasher.update(&buf[..n]);
        }
        Ok(hex::encode(hasher.finalize()))
    })
    .await
    .map_err(|err| Error::Other(format!("hashing task failed: {err}")))??;
    Ok(digest)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plans_even_segments() {
        let segs = plan_segments(1000, 4, 100);
        assert_eq!(segs, vec![(0, 249), (250, 499), (500, 749), (750, 999)]);
    }

    #[test]
    fn plans_single_segment_for_small_files() {
        assert_eq!(plan_segments(500, 16, 1024), vec![(0, 499)]);
        assert_eq!(plan_segments(0, 16, 1024), Vec::<(u64, u64)>::new());
    }

    #[test]
    fn segments_cover_total_with_remainder() {
        let segs = plan_segments(1003, 4, 1);
        assert_eq!(segs.first().unwrap().0, 0);
        assert_eq!(segs.last().unwrap().1, 1002);
        let total: u64 = segs.iter().map(|(a, b)| b - a + 1).sum();
        assert_eq!(total, 1003);
    }
}
