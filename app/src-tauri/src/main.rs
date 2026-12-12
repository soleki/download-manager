#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod adblock;
mod history;

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use axum::extract::State as AxumState;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response as AxumResponse};
use axum::routing::{get, post};
use axum::{Json, Router};
use dm_engine::{DownloadOptions, DownloadOutcome, Downloader, Progress as HttpProgress};
use dm_mega::{MegaDownloadOptions, MegaDownloader, MegaFile};
use dm_telegram::{PidCallback, TelegramDownloadOptions, TelegramDownloader, TelegramMediaFile};
use dm_torrent::{TorrentEngine, TorrentJob};
use history::HistoryEntry;
use serde::{Deserialize, Serialize};
use tauri::image::Image;
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::webview::{DownloadEvent, PageLoadEvent, WebviewBuilder};
use tauri::window::WindowBuilder;
use tauri::{
    AppHandle, Emitter, Manager, PhysicalPosition, PhysicalSize, WebviewUrl, WebviewWindowBuilder,
    Window, WindowEvent,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::Command as TokioCommand;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use tower_http::cors::{Any, CorsLayer};

/// Local port the browser extension talks to.
const BRIDGE_PORT: u16 = 6801;

/// Accent colors offered in Settings. The ids match `theme.css`.
const THEMES: &[&str] = &["blue", "violet", "teal", "green", "amber", "rose"];

/// Registry value used for "Start with Windows".
#[cfg(windows)]
const AUTOSTART_VALUE: &str = "DownloadManager";

/// IDM-style download button injected into every tab of the built-in browser.
/// The placeholders are replaced with the running app's bridge port and a
/// per-process token before the script is evaluated.
const VIDEO_OVERLAY_SCRIPT: &str = include_str!("video_overlay.js");

/// Some CDNs reject the default engine user-agent; a browser-like one avoids
/// unnecessary 403s.
const USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) \
    AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

struct AppState {
    engine: Downloader,
    jobs: Mutex<HashMap<String, JobRecord>>,
    next_id: AtomicU64,
    download_dir: Mutex<PathBuf>,
    settings_path: PathBuf,
    history: Mutex<Vec<HistoryEntry>>,
    history_path: PathBuf,
    torrent_engine: Arc<tokio::sync::OnceCell<TorrentEngine>>,
    browser_home: Mutex<Option<String>>,
    browser: Mutex<BrowserState>,
    pending: Mutex<VecDeque<PendingDownload>>,
    pending_seq: AtomicU64,
    telegram_downloader: Arc<tokio::sync::OnceCell<TelegramDownloader>>,
    mega_downloader: Arc<tokio::sync::OnceCell<MegaDownloader>>,
    telegram_namespace: Mutex<String>,
    telegram_login: Arc<tokio::sync::Mutex<Option<TelegramLoginSession>>>,
    telegram_login_seq: AtomicU64,
    telegram_temp_dir: Arc<Mutex<Option<PathBuf>>>,
    pending_telegram_picker: Mutex<Option<PickerRequest>>,
    pending_mega_picker: Mutex<Option<PickerRequest>>,
    /// Lets the injected video-overlay script reach the local bridge without
    /// exposing the mutating endpoint to arbitrary web pages.
    bridge_token: String,
    /// Accent color id from `THEMES`.
    theme: Mutex<String>,
    /// Whether the app is registered to launch with Windows.
    start_with_windows: Mutex<bool>,
}

/// Payload for a pending Telegram or Mega picker window. The frontend fetches
/// this on startup so opening the window never races the event listener.
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct PickerRequest {
    url: String,
    download_dir: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct TelegramAuthState {
    is_logged_in: bool,
    phone_number: Option<String>,
    namespace: String,
    username: Option<String>,
    first_name: Option<String>,
    user_id: Option<i64>,
    error: Option<String>,
}

/// Interactive `tdln login` process. The stdin pipe is kept so the web UI can
/// submit the login code / 2FA password (or poll a fresh QR code).
struct TelegramLoginSession {
    id: u64,
    pid: u32,
    stdin: Option<tokio::process::ChildStdin>,
}

struct JobRecord {
    view: JobView,
    connections: usize,
    filename: Option<String>,
    source: String,
    dest_dir: Option<PathBuf>,
    category: Option<String>,
    cancel: Option<CancellationToken>,
    torrent: Option<TorrentJob>,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct JobFile {
    name: String,
    path: String,
    size: u64,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct JobView {
    id: String,
    url: String,
    name: String,
    kind: String,
    state: String,
    downloaded: u64,
    total: u64,
    speed_bps: f64,
    eta_secs: Option<f64>,
    error: Option<String>,
    path: Option<String>,
    /// Every file this job produced. Telegram/MEGA albums and torrents can
    /// contain more than one; the main window lists them on demand.
    files: Vec<JobFile>,
    started_at: u64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Settings {
    download_dir: String,
    browser_home: String,
    bridge_port: u16,
    telegram_namespace: String,
    theme: String,
    start_with_windows: bool,
    version: String,
}

#[derive(Default, Serialize, Deserialize)]
struct StoredSettings {
    #[serde(default)]
    download_dir: Option<String>,
    #[serde(default)]
    browser_home: Option<String>,
    #[serde(default)]
    telegram_namespace: Option<String>,
    #[serde(default)]
    theme: Option<String>,
    #[serde(default)]
    start_with_windows: Option<bool>,
}

/// State for the multi-tab browser. Tab webviews are labelled
/// `browser-page-{id}` and the trusted chrome is `browser-chrome`.
#[derive(Default)]
struct BrowserState {
    tabs: Vec<TabInfo>,
    active: Option<String>,
    counter: u64,
}

#[derive(Clone)]
struct TabInfo {
    id: String,
    title: String,
    url: String,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct TabView {
    id: String,
    title: String,
    url: String,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct TabsView {
    tabs: Vec<TabView>,
    active: Option<String>,
}

/// A download shown in the IDM-style dialog. Direct files start automatically;
/// video pages wait for a quality choice.
#[derive(Clone)]
struct PendingDownload {
    id: String,
    url: String,
    filename: Option<String>,
    connections: Option<usize>,
    source: String,
    dest_dir: PathBuf,
    category: String,
    /// Resolved by probing the URL (or yt-dlp for video pages).
    video: bool,
    formats: Vec<VideoFormatOption>,
    job_id: Option<String>,
    /// `queued`, `preparing`, `ready`, `duplicate`, `downloading`, `completed`,
    /// `error`.
    state: String,
    size: Option<u64>,
    downloaded: u64,
    speed_bps: f64,
    eta_secs: Option<f64>,
    path: Option<String>,
    error: Option<String>,
    /// Non-fatal note for the picker (for example "audio only" when ffmpeg
    /// is unavailable).
    warning: Option<String>,
    allow_duplicate: bool,
    prepared: bool,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct PendingView {
    id: String,
    url: String,
    filename: String,
    category: String,
    category_label: String,
    dest_dir: String,
    source: String,
    index: usize,
    total: usize,
    video: bool,
    formats: Vec<VideoFormatOption>,
    job_id: Option<String>,
    state: String,
    size: Option<u64>,
    downloaded: u64,
    speed_bps: f64,
    eta_secs: Option<f64>,
    path: Option<String>,
    error: Option<String>,
    /// Non-fatal note shown by the picker alongside the quality list.
    warning: Option<String>,
    /// A file with this name is already in the destination folder.
    target_exists: bool,
    /// The name the engine will actually write when the user allows an
    /// overwrite (`name (1).ext`).
    unique_name: String,
}

fn current_download_dir(app: &AppHandle) -> PathBuf {
    let st = app.state::<AppState>();
    let dir = st
        .download_dir
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    dir
}

fn current_telegram_namespace(app: &AppHandle) -> String {
    let st = app.state::<AppState>();
    let namespace = st
        .telegram_namespace
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    namespace
}

fn current_browser_home(app: &AppHandle) -> Option<String> {
    let st = app.state::<AppState>();
    let home = st
        .browser_home
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    home.filter(|value| !value.trim().is_empty())
}

fn normalize_theme(value: &str) -> String {
    let value = value.trim().to_ascii_lowercase();
    if THEMES.contains(&value.as_str()) {
        value
    } else {
        "blue".to_string()
    }
}

fn current_theme(app: &AppHandle) -> String {
    let st = app.state::<AppState>();
    let theme = st.theme.lock().unwrap_or_else(|e| e.into_inner());
    theme.clone()
}

fn current_start_with_windows(app: &AppHandle) -> bool {
    let st = app.state::<AppState>();
    let enabled = *st
        .start_with_windows
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    enabled
}

fn settings_payload(app: &AppHandle) -> Settings {
    Settings {
        download_dir: current_download_dir(app).to_string_lossy().into_owned(),
        browser_home: current_browser_home(app).unwrap_or_default(),
        bridge_port: BRIDGE_PORT,
        telegram_namespace: current_telegram_namespace(app),
        theme: current_theme(app),
        start_with_windows: current_start_with_windows(app),
        version: env!("CARGO_PKG_VERSION").to_string(),
    }
}

/// Persist every user setting in one place so changing one never clears another.
fn persist_settings(app: &AppHandle) {
    let stored = StoredSettings {
        download_dir: Some(current_download_dir(app).to_string_lossy().into_owned()),
        browser_home: current_browser_home(app),
        telegram_namespace: Some(current_telegram_namespace(app)),
        theme: Some(current_theme(app)),
        start_with_windows: Some(current_start_with_windows(app)),
    };
    if let Ok(json) = serde_json::to_string_pretty(&stored) {
        let st = app.state::<AppState>();
        let _ = std::fs::write(&st.settings_path, json);
    }
}

#[derive(Deserialize)]
struct AddRequest {
    url: String,
    connections: Option<usize>,
    filename: Option<String>,
}

fn jobs_snapshot(app: &AppHandle) -> Vec<JobView> {
    let st = app.state::<AppState>();
    let jobs = st.jobs.lock().unwrap_or_else(|e| e.into_inner());
    let mut views: Vec<JobView> = jobs.values().map(|r| r.view.clone()).collect();
    views.sort_by_key(|v| v.id.parse::<u64>().unwrap_or(0));
    views
}

fn emit_view(app: &AppHandle, view: JobView) {
    let _ = app.emit("job-update", view);
}

fn update_job(app: &AppHandle, id: &str, f: impl FnOnce(&mut JobRecord)) {
    let st = app.state::<AppState>();
    let view = {
        let mut jobs = st.jobs.lock().unwrap_or_else(|e| e.into_inner());
        match jobs.get_mut(id) {
            Some(rec) => {
                f(rec);
                Some(rec.view.clone())
            }
            None => None,
        }
    };
    if let Some(view) = view {
        emit_view(app, view);
    }
}

/// Create a visible job for a Telegram/Mega download whose engine reports no
/// byte-level progress. The picker can close immediately while the main window
/// still shows that work is in flight.
fn register_service_job(
    app: &AppHandle,
    url: String,
    name: String,
    kind: &str,
    source: &str,
    dest_dir: &Path,
    total: u64,
) -> String {
    let id = {
        let st = app.state::<AppState>();
        st.next_id.fetch_add(1, Ordering::SeqCst).to_string()
    };
    let record = JobRecord {
        view: JobView {
            id: id.clone(),
            url,
            name,
            kind: kind.to_string(),
            state: "downloading".to_string(),
            downloaded: 0,
            total,
            speed_bps: 0.0,
            eta_secs: None,
            error: None,
            path: None,
            files: Vec::new(),
            started_at: now_millis() as u64,
        },
        connections: 1,
        filename: None,
        source: source.to_string(),
        dest_dir: Some(dest_dir.to_path_buf()),
        category: None,
        cancel: None,
        torrent: None,
    };

    let view = {
        let st = app.state::<AppState>();
        let mut jobs = st.jobs.lock().unwrap_or_else(|e| e.into_inner());
        jobs.insert(id.clone(), record);
        jobs.get(&id).map(|rec| rec.view.clone())
    };
    if let Some(view) = view {
        emit_view(app, view);
    }
    id
}

fn files_from_paths(paths: &[PathBuf]) -> Vec<JobFile> {
    paths
        .iter()
        .filter_map(|path| {
            let name = path.file_name()?.to_str()?.to_string();
            let size = std::fs::metadata(path).map(|meta| meta.len()).unwrap_or(0);
            Some(JobFile {
                name,
                path: path.to_string_lossy().into_owned(),
                size,
            })
        })
        .collect()
}

/// Torrent jobs can produce a folder of files. List them so the main window
/// can expand the row and open one file at a time.
fn files_in_directory(dir: &Path) -> Vec<JobFile> {
    let mut files = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(path) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&path) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            if meta.is_dir() {
                stack.push(path);
            } else if meta.is_file() {
                if let Some(name) = path.file_name().and_then(|value| value.to_str()) {
                    files.push(JobFile {
                        name: name.to_string(),
                        path: path.to_string_lossy().into_owned(),
                        size: meta.len(),
                    });
                }
                if files.len() >= 500 {
                    return files;
                }
            }
        }
    }
    files.sort_by(|a, b| a.path.cmp(&b.path));
    files
}

fn complete_service_job(app: &AppHandle, id: &str, paths: &[PathBuf]) {
    let first = paths.first().cloned();
    let bytes: u64 = paths
        .iter()
        .filter_map(|path| std::fs::metadata(path).ok())
        .map(|meta| meta.len())
        .sum();
    update_job(app, id, |rec| {
        rec.view.state = "completed".into();
        rec.view.speed_bps = 0.0;
        rec.view.eta_secs = None;
        rec.view.error = None;
        if bytes > 0 {
            rec.view.total = bytes;
            rec.view.downloaded = bytes;
        } else if rec.view.total > 0 {
            rec.view.downloaded = rec.view.total;
        }
        if let Some(path) = first {
            if let Some(name) = path.file_name().and_then(|name| name.to_str()) {
                rec.view.name = name.to_string();
            }
            rec.view.path = Some(path.to_string_lossy().into_owned());
        }
        rec.view.files = files_from_paths(paths);
    });
}

fn fail_service_job(app: &AppHandle, id: &str, message: &str) {
    update_job(app, id, |rec| {
        rec.view.state = "error".into();
        rec.view.error = Some(message.to_string());
        rec.view.speed_bps = 0.0;
        rec.view.eta_secs = None;
    });
}

fn video_overlay_script(app: &AppHandle) -> String {
    let token = {
        let st = app.state::<AppState>();
        st.bridge_token.clone()
    };
    VIDEO_OVERLAY_SCRIPT
        .replace("__DM_BRIDGE_PORT__", &BRIDGE_PORT.to_string())
        .replace("__DM_BRIDGE_TOKEN__", &token)
}

fn display_name(url: &str) -> String {
    if url.to_ascii_lowercase().starts_with("magnet:") {
        return "Magnet download".to_string();
    }
    let no_query = url.split(['?', '#']).next().unwrap_or(url);
    let last = no_query.rsplit('/').next().unwrap_or("");
    if last.is_empty() {
        "download".to_string()
    } else {
        last.to_string()
    }
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0)
}

fn now_millis() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis())
        .unwrap_or(0)
}

/// Per-process secret for the injected overlay's local bridge requests. It is
/// never written to disk and changes on every launch.
fn make_bridge_token() -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    format!(
        "{:x}{:x}{:x}",
        now.as_nanos(),
        std::process::id(),
        now.subsec_nanos() as usize
    )
}

/// Persist a completed job in the history file and notify the UI.
fn record_completion(app: &AppHandle, id: &str, bytes: u64, sha256: Option<String>) {
    let (view, source, category) = {
        let st = app.state::<AppState>();
        let jobs = st.jobs.lock().unwrap_or_else(|e| e.into_inner());
        match jobs.get(id) {
            Some(record) => (
                record.view.clone(),
                record.source.clone(),
                record.category.clone(),
            ),
            None => return,
        }
    };
    let Some(path) = view.path.clone() else {
        return;
    };

    let entry = HistoryEntry {
        id: format!("{}-{id}", now_millis()),
        name: view.name.clone(),
        url: view.url.clone(),
        path,
        kind: view.kind.clone(),
        category: category
            .or_else(|| Some(history::category_for(&view.name, &view.kind)))
            .unwrap_or_else(|| "other".to_string()),
        size: bytes,
        sha256,
        completed_at: now_secs(),
        source,
    };

    {
        let st = app.state::<AppState>();
        let mut entries = st.history.lock().unwrap_or_else(|e| e.into_inner());
        history::record(&mut entries, entry);
        history::save(&st.history_path, &entries);
    }
    let _ = app.emit("history-updated", ());
}

/// Record a file that a service-specific downloader (Telegram/Mega) wrote
/// directly to disk, so it appears in the same History list as engine jobs.
fn record_direct_download(app: &AppHandle, path: &Path, url: &str, source: &str) {
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("download")
        .to_string();
    let size = std::fs::metadata(path).map(|meta| meta.len()).unwrap_or(0);
    let entry = HistoryEntry {
        id: format!("{}-{}", now_millis(), path.display()),
        name: name.clone(),
        url: url.to_string(),
        path: path.to_string_lossy().into_owned(),
        kind: "http".to_string(),
        category: history::category_for(&name, "http"),
        size,
        sha256: None,
        completed_at: now_secs(),
        source: source.to_string(),
    };

    {
        let st = app.state::<AppState>();
        let mut entries = st.history.lock().unwrap_or_else(|e| e.into_inner());
        history::record(&mut entries, entry);
        history::save(&st.history_path, &entries);
    }
    let _ = app.emit("history-updated", ());
}

/* ---------- Service-job progress (Telegram, Mega, yt-dlp) ---------- */

/// Service downloaders write directly to disk instead of reporting byte-level
/// progress. Poll the destination directory so those jobs still show a real
/// progress bar and speed in the main window.
fn start_service_progress(
    app: AppHandle,
    id: String,
    dir: PathBuf,
    expected: Vec<String>,
    preallocated: bool,
    pid: Option<Arc<AtomicU32>>,
) {
    tauri::async_runtime::spawn(async move {
        let since = SystemTime::now()
            .checked_sub(Duration::from_secs(3))
            .unwrap_or_else(SystemTime::now);
        let mut peak = 0u64;
        let mut previous = 0u64;
        let mut speed = 0.0f64;
        let mut last_at = Instant::now();

        // tdln preallocates the destination file, so the on-disk length is the
        // total size rather than the progress. Its process write counters track
        // the bytes it actually fetched. `completed_io` accumulates runs where
        // one tdln process handled several files in an album.
        let mut last_pid = 0u32;
        let mut pid_origin: Option<u64> = None;
        let mut completed_io = 0u64;
        let mut pid_progress = 0u64;

        loop {
            tokio::time::sleep(Duration::from_millis(650)).await;

            let state = {
                let st = app.state::<AppState>();
                let jobs = st.jobs.lock().unwrap_or_else(|e| e.into_inner());
                jobs.get(&id).map(|rec| rec.view.state.clone())
            };
            match state.as_deref() {
                Some("downloading") | Some("starting") => {}
                _ => break,
            }

            let (matched, _) = scan_service_progress(&dir, &expected, since, true);
            let (scanned, logical) = if matched == 0 {
                scan_service_progress(&dir, &expected, since, false)
            } else {
                scan_service_progress(&dir, &expected, since, true)
            };

            let mut bytes = scanned;
            let mut have_io = false;
            if preallocated {
                if let Some(handle) = pid.as_ref() {
                    let current = handle.load(Ordering::Relaxed);
                    if current != 0 {
                        if current != last_pid {
                            if last_pid != 0 {
                                completed_io = completed_io.saturating_add(pid_progress);
                            }
                            last_pid = current;
                            pid_origin = None;
                            pid_progress = 0;
                        }
                        if let Some(total) = process_written_bytes(current) {
                            let origin = *pid_origin.get_or_insert(total);
                            pid_progress = total.saturating_sub(origin);
                            bytes = completed_io.saturating_add(pid_progress);
                            have_io = true;
                        }
                    }
                }
                if have_io {
                    // Bytes written can include small database updates; keep the
                    // bar inside the file size we learned from the preallocation.
                    if logical > 0 {
                        bytes = bytes.min(logical);
                    }
                } else {
                    // No process counter (or the child has not started yet):
                    // fall back to the on-disk length for hosts that write
                    // progressively instead of preallocating.
                    bytes = scanned;
                }
            }

            if preallocated && logical > 0 {
                update_job(&app, &id, |rec| {
                    if rec.view.total != logical {
                        rec.view.total = logical;
                    }
                });
            }

            if bytes > previous {
                let elapsed = last_at.elapsed().as_secs_f64().max(0.15);
                let instant = (bytes - previous) as f64 / elapsed;
                speed = if speed <= 0.0 {
                    instant
                } else {
                    speed * 0.55 + instant * 0.45
                };
                previous = bytes;
                peak = peak.max(bytes);
                last_at = Instant::now();

                update_job(&app, &id, |rec| {
                    rec.view.downloaded = peak;
                    rec.view.speed_bps = speed;
                    rec.view.eta_secs = if rec.view.total > peak && speed > 1.0 {
                        Some((rec.view.total - peak) as f64 / speed)
                    } else {
                        None
                    };
                });
            } else if speed != 0.0 && last_at.elapsed() > Duration::from_secs(3) {
                speed = 0.0;
                last_at = Instant::now();
                update_job(&app, &id, |rec| {
                    rec.view.speed_bps = 0.0;
                    rec.view.eta_secs = None;
                });
            }
        }
    });
}

/// Bytes written by a process so far. Used to show progress while tdln fetches
/// media into a file it preallocated to its full size.
#[cfg(windows)]
fn process_written_bytes(pid: u32) -> Option<u64> {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{
        GetProcessIoCounters, OpenProcess, IO_COUNTERS, PROCESS_QUERY_LIMITED_INFORMATION,
    };

    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut counters = IO_COUNTERS::default();
        let result = GetProcessIoCounters(handle, &mut counters);
        let _ = CloseHandle(handle);
        result.ok()?;
        Some(counters.WriteTransferCount)
    }
}

#[cfg(target_os = "linux")]
fn process_written_bytes(pid: u32) -> Option<u64> {
    let text = std::fs::read_to_string(format!("/proc/{pid}/io")).ok()?;
    text.lines().find_map(|line| {
        let (key, value) = line.split_once(':')?;
        (key.trim() == "write_bytes").then(|| value.trim().parse().ok())?
    })
}

#[cfg(not(any(windows, target_os = "linux")))]
fn process_written_bytes(_pid: u32) -> Option<u64> {
    None
}

/// Returns `(bytes actually on disk, sum of logical file lengths)`.
fn scan_service_progress(
    dir: &Path,
    expected: &[String],
    since: SystemTime,
    matched_only: bool,
) -> (u64, u64) {
    let mut actual = 0u64;
    let mut logical = 0u64;
    let mut stack = vec![dir.to_path_buf()];
    while let Some(path) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&path) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            if meta.is_dir() {
                stack.push(path);
                continue;
            }
            if !meta.is_file() {
                continue;
            }
            let Ok(modified) = meta.modified() else {
                continue;
            };
            if modified < since {
                continue;
            }
            let name = path
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("");
            if name.ends_with(".dmstate") {
                continue;
            }
            if matched_only && !service_name_matches(name, expected) {
                continue;
            }
            let len = meta.len();
            let allocated = allocated_file_size(&path).unwrap_or(len);
            actual = actual.saturating_add(allocated.min(len));
            logical = logical.saturating_add(len);
        }
    }
    (actual, logical)
}

#[cfg(windows)]
fn allocated_file_size(path: &Path) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;
    use windows::core::PCWSTR;
    use windows::Win32::Storage::FileSystem::GetCompressedFileSizeW;

    let wide: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let mut high = 0u32;
    let low = unsafe { GetCompressedFileSizeW(PCWSTR(wide.as_ptr()), Some(&mut high)) };
    if low == u32::MAX && std::io::Error::last_os_error().raw_os_error() != Some(0) {
        return None;
    }
    Some(((high as u64) << 32) | low as u64)
}

#[cfg(unix)]
fn allocated_file_size(path: &Path) -> Option<u64> {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata(path)
        .ok()
        .map(|meta| meta.blocks().saturating_mul(512))
}

#[cfg(not(any(windows, unix)))]
fn allocated_file_size(path: &Path) -> Option<u64> {
    std::fs::metadata(path).ok().map(|meta| meta.len())
}

fn service_name_matches(name: &str, expected: &[String]) -> bool {
    if expected.is_empty() {
        return true;
    }
    let lower = name.to_ascii_lowercase();
    expected.iter().any(|value| {
        let value = value.to_ascii_lowercase();
        !value.is_empty() && (lower.contains(&value) || lower.ends_with(&value))
    })
}

/* ---------- yt-dlp (YouTube, Facebook, Instagram, ...) ---------- */

/// True when a URL is a video page that should be resolved by yt-dlp instead
/// of being downloaded as a normal HTTP file.
fn is_video_page_url(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    if lower.ends_with(".m3u8") || lower.ends_with(".mpd") {
        return false;
    }
    // Never route a direct media file through yt-dlp; the HTTP engine can
    // download it with multiple connections and real progress.
    let direct_media = tauri::Url::parse(url)
        .ok()
        .and_then(|parsed| dm_engine::util::filename_from_url(&parsed))
        .and_then(|name| {
            Path::new(&name)
                .extension()
                .and_then(|ext| ext.to_str())
                .map(|ext| ext.to_ascii_lowercase())
        })
        .map(|ext| {
            matches!(
                ext.as_str(),
                "mp4"
                    | "m4v"
                    | "webm"
                    | "mkv"
                    | "mov"
                    | "avi"
                    | "flv"
                    | "ts"
                    | "mp3"
                    | "m4a"
                    | "aac"
                    | "flac"
                    | "wav"
                    | "ogg"
                    | "opus"
            )
        })
        .unwrap_or(false);
    if direct_media {
        return false;
    }

    let Ok(parsed) = tauri::Url::parse(url) else {
        return false;
    };
    let host = parsed.host_str().unwrap_or("").to_ascii_lowercase();
    let path = parsed.path().to_ascii_lowercase();

    if host_matches(&host, "youtube.com")
        || host_matches(&host, "youtu.be")
        || host_matches(&host, "youtube-nocookie.com")
    {
        return true;
    }
    if host_matches(&host, "fb.watch") || host_matches(&host, "fb.com") {
        return true;
    }
    if host_matches(&host, "facebook.com") {
        return path.contains("/videos/")
            || path.contains("/video/")
            || path.contains("/reel/")
            || path.contains("/watch")
            || path.contains("/share/")
            || parsed.query().map(|q| q.contains("v=")).unwrap_or(false);
    }
    if host_matches(&host, "instagram.com") {
        return path.contains("/reel/")
            || path.starts_with("/reel")
            || path.contains("/tv/")
            || path.contains("/p/");
    }
    false
}

fn hide_console(cmd: &mut TokioCommand) {
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(not(windows))]
    {
        let _ = cmd;
    }
}

fn yt_dlp_candidates(app: &AppHandle) -> Vec<PathBuf> {
    let mut candidates = Vec::new();
    if let Some(value) = std::env::var_os("DM_YTDLP") {
        candidates.push(PathBuf::from(value));
    }
    let exe_name = if cfg!(windows) {
        "yt-dlp.exe"
    } else {
        "yt-dlp"
    };
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join(exe_name));
            candidates.push(dir.join("yt-dlp"));
            // Development builds: binary lives in target/release, payload in
            // target/release/resources.
            candidates.push(dir.join("resources").join(exe_name));
        }
    }
    if let Ok(dir) = app.path().app_data_dir() {
        candidates.push(dir.join("bin").join(exe_name));
    }
    candidates
}

async fn ensure_yt_dlp(app: &AppHandle) -> Result<PathBuf, String> {
    for path in yt_dlp_candidates(app) {
        if path.is_file() {
            return Ok(path);
        }
    }

    let dir = app
        .path()
        .app_data_dir()
        .map_err(|e| format!("Cannot resolve the app data folder: {e}"))?
        .join("bin");
    std::fs::create_dir_all(&dir).map_err(|e| format!("Cannot create {}: {e}", dir.display()))?;

    let exe_name = if cfg!(windows) {
        "yt-dlp.exe"
    } else {
        "yt-dlp"
    };
    let dest = dir.join(exe_name);
    if dest.is_file() {
        return Ok(dest);
    }

    // Single-file builds carry yt-dlp inside the executable; unpack it
    // instead of downloading.
    #[cfg(all(feature = "embed-tools", windows))]
    if let Some(path) = extract_embedded_tool(app, "yt-dlp.exe") {
        return Ok(path);
    }

    let asset = if cfg!(target_os = "windows") {
        "yt-dlp.exe"
    } else if cfg!(target_os = "macos") {
        "yt-dlp_macos"
    } else if cfg!(target_arch = "aarch64") {
        "yt-dlp_linux_aarch64"
    } else {
        "yt-dlp_linux"
    };
    let url = format!("https://github.com/yt-dlp/yt-dlp/releases/latest/download/{asset}");
    let part = dir.join(format!("{exe_name}.part"));
    download_to_file(&url, &part).await?;
    if std::fs::metadata(&part).map(|m| m.len()).unwrap_or(0) < 1_000_000 {
        let _ = tokio::fs::remove_file(&part).await;
        return Err("The yt-dlp download was unexpectedly small".into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&part, std::fs::Permissions::from_mode(0o755));
    }
    let _ = tokio::fs::remove_file(&dest).await;
    tokio::fs::rename(&part, &dest)
        .await
        .map_err(|e| format!("Cannot install yt-dlp: {e}"))?;
    Ok(dest)
}

/// Stream a URL to `dest`, failing when the connection stalls instead of
/// hanging forever. Slow-but-progressing transfers are allowed to finish:
/// only a chunk that takes longer than the idle limit aborts the download.
/// Streaming to disk (rather than buffering in memory) also keeps large
/// bootstrap downloads such as ffmpeg out of RAM.
async fn download_to_file(url: &str, dest: &Path) -> Result<(), String> {
    let client = reqwest::Client::builder()
        .user_agent(USER_AGENT)
        .build()
        .map_err(|e| e.to_string())?;
    let mut response = client
        .get(url)
        .send()
        .await
        .map_err(|e| format!("Could not download {url}: {e}"))?;
    if !response.status().is_success() {
        return Err(format!(
            "Could not download {url} (HTTP {})",
            response.status()
        ));
    }
    let mut file = tokio::fs::File::create(dest)
        .await
        .map_err(|e| format!("Cannot create {}: {e}", dest.display()))?;
    loop {
        let chunk = match tokio::time::timeout(Duration::from_secs(45), response.chunk()).await {
            Ok(Ok(chunk)) => chunk,
            Ok(Err(error)) => return Err(format!("Could not download {url}: {error}")),
            Err(_) => {
                return Err(format!(
                    "The download from {url} stalled. Check your connection and try again."
                ))
            }
        };
        let Some(chunk) = chunk else { break };
        file.write_all(&chunk)
            .await
            .map_err(|e| format!("Cannot write {}: {e}", dest.display()))?;
    }
    file.flush()
        .await
        .map_err(|e| format!("Cannot finish {}: {e}", dest.display()))?;
    Ok(())
}

/// Gzipped payloads embedded by the `embed-tools` feature. Generated by
/// `scripts/package-release.ps1` from the release tools; the extraction
/// below unpacks them into the app-data `bin` folder on first use, so the
/// portable build is a single self-contained executable.
#[cfg(all(feature = "embed-tools", windows))]
fn embedded_tool_bytes(name: &str) -> Option<&'static [u8]> {
    match name {
        "yt-dlp.exe" => Some(include_bytes!("../tools/yt-dlp.exe.gz")),
        "ffmpeg.exe" => Some(include_bytes!("../tools/ffmpeg.exe.gz")),
        "tdln.exe" => Some(include_bytes!("../tools/tdln.exe.gz")),
        _ => None,
    }
}

/// Extract an embedded tool next to the other downloaded helpers. Re-extraction
/// happens when the app version changes, so updated tools ship with updates.
#[cfg(all(feature = "embed-tools", windows))]
fn extract_embedded_tool(app: &AppHandle, name: &str) -> Option<PathBuf> {
    use flate2::read::GzDecoder;
    use std::io::Write as _;

    let data = embedded_tool_bytes(name)?;
    let dir = app.path().app_data_dir().ok()?.join("bin");
    std::fs::create_dir_all(&dir).ok()?;
    let dest = dir.join(name);
    let marker = dir.join(format!(".embedded-{name}.version"));
    let up_to_date = dest.is_file()
        && std::fs::read_to_string(&marker)
            .map(|value| value.trim() == env!("CARGO_PKG_VERSION"))
            .unwrap_or(false);
    if up_to_date {
        return Some(dest);
    }
    let part = dir.join(format!("{name}.part"));
    let result = (|| -> std::io::Result<()> {
        let mut decoder = GzDecoder::new(std::io::Cursor::new(data));
        let mut file = std::fs::File::create(&part)?;
        std::io::copy(&mut decoder, &mut file)?;
        file.flush()?;
        Ok(())
    })();
    if let Err(error) = result {
        eprintln!("embedded {name}: {error}");
        let _ = std::fs::remove_file(&part);
        return None;
    }
    let _ = std::fs::remove_file(&dest);
    std::fs::rename(&part, &dest).ok()?;
    let _ = std::fs::write(&marker, env!("CARGO_PKG_VERSION"));
    Some(dest)
}

fn ffmpeg_candidates(app: &AppHandle) -> Vec<PathBuf> {
    let mut candidates = Vec::new();
    if let Some(value) = std::env::var_os("DM_FFMPEG") {
        candidates.push(PathBuf::from(value));
    }
    let exe_name = if cfg!(windows) {
        "ffmpeg.exe"
    } else {
        "ffmpeg"
    };
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join(exe_name));
            candidates.push(dir.join("resources").join(exe_name));
        }
    }
    if let Ok(dir) = app.path().app_data_dir() {
        candidates.push(dir.join("bin").join(exe_name));
    }
    candidates
}

/// Locate ffmpeg: bundled or previously downloaded copies first, then PATH.
/// The PATH case returns the bare name, which yt-dlp can resolve itself.
async fn ffmpeg_exe(app: &AppHandle) -> Option<PathBuf> {
    for path in ffmpeg_candidates(app) {
        if path.is_file() {
            return Some(path);
        }
    }
    let mut cmd = TokioCommand::new("ffmpeg");
    hide_console(&mut cmd);
    let ok = tokio::time::timeout(
        Duration::from_secs(10),
        cmd.arg("-version")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status(),
    )
    .await
    .map(|result| result.map(|status| status.success()).unwrap_or(false))
    .unwrap_or(false);
    if ok {
        Some(PathBuf::from("ffmpeg"))
    } else {
        None
    }
}

fn find_file_named(dir: &Path, name: &str) -> Option<PathBuf> {
    let mut stack = vec![dir.to_path_buf()];
    while let Some(current) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&current) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if path.file_name().and_then(|n| n.to_str()) == Some(name) {
                return Some(path);
            }
        }
    }
    None
}

/// Download a static ffmpeg build into the app data `bin` folder. Used when
/// no ffmpeg is bundled with the app or found on PATH; without ffmpeg,
/// YouTube's separate video/audio streams cannot be merged, so the quality
/// picker would only offer the audio track.
#[cfg(windows)]
async fn download_ffmpeg(app: &AppHandle) -> Result<PathBuf, String> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    let dir = app
        .path()
        .app_data_dir()
        .map_err(|e| format!("Cannot resolve the app data folder: {e}"))?
        .join("bin");
    std::fs::create_dir_all(&dir).map_err(|e| format!("Cannot create {}: {e}", dir.display()))?;
    let dest = dir.join("ffmpeg.exe");
    let zip = dir.join("ffmpeg-essentials.zip.part");
    download_to_file(
        "https://www.gyan.dev/ffmpeg/builds/ffmpeg-release-essentials.zip",
        &zip,
    )
    .await?;
    if std::fs::metadata(&zip).map(|m| m.len()).unwrap_or(0) < 10_000_000 {
        let _ = tokio::fs::remove_file(&zip).await;
        return Err("The ffmpeg download was unexpectedly small".into());
    }

    let extract_dir = dir.join("ffmpeg-extract");
    let _ = tokio::fs::remove_dir_all(&extract_dir).await;
    tokio::fs::create_dir_all(&extract_dir)
        .await
        .map_err(|e| format!("Cannot create {}: {e}", extract_dir.display()))?;
    // `tar` ships with Windows 10+ and understands zip archives.
    let mut cmd = std::process::Command::new("tar");
    cmd.creation_flags(CREATE_NO_WINDOW);
    cmd.args(["-xf"]).arg(&zip).arg("-C").arg(&extract_dir);
    let status = cmd
        .status()
        .map_err(|e| format!("Could not unpack the ffmpeg download: {e}"))?;
    let found = if status.success() {
        find_file_named(&extract_dir, "ffmpeg.exe")
    } else {
        None
    };
    let Some(found) = found else {
        let _ = tokio::fs::remove_file(&zip).await;
        let _ = tokio::fs::remove_dir_all(&extract_dir).await;
        return Err("ffmpeg.exe was missing from the ffmpeg download".into());
    };
    std::fs::copy(&found, &dest).map_err(|e| format!("Cannot install {}: {e}", dest.display()))?;
    let _ = tokio::fs::remove_file(&zip).await;
    let _ = tokio::fs::remove_dir_all(&extract_dir).await;
    Ok(dest)
}

/// Find ffmpeg or download a static build. Best effort: returns `None` when
/// no usable ffmpeg exists, so callers fall back to audio-only results (with
/// a warning) instead of failing outright.
async fn ensure_ffmpeg(app: &AppHandle) -> Option<PathBuf> {
    if let Some(path) = ffmpeg_exe(app).await {
        return Some(path);
    }
    // Single-file builds carry ffmpeg inside the executable; unpack it
    // instead of downloading a ~100 MB build.
    #[cfg(all(feature = "embed-tools", windows))]
    if let Some(path) = extract_embedded_tool(app, "ffmpeg.exe") {
        return Some(path);
    }
    #[cfg(windows)]
    match download_ffmpeg(app).await {
        Ok(path) => return Some(path),
        Err(error) => eprintln!("ffmpeg: {error}"),
    }
    None
}

/// Point yt-dlp at an explicit ffmpeg binary when we found one outside PATH.
/// A bare `ffmpeg` means "on PATH", which yt-dlp searches on its own.
fn add_ffmpeg_location(cmd: &mut TokioCommand, ffmpeg: Option<&Path>) {
    if let Some(path) = ffmpeg {
        if path.as_os_str() != "ffmpeg" {
            cmd.arg("--ffmpeg-location").arg(path);
        }
    }
}

#[derive(Debug, Deserialize)]
struct YtDlpFormat {
    #[serde(default)]
    filesize: Option<u64>,
    #[serde(default)]
    filesize_approx: Option<u64>,
}

#[derive(Debug, Deserialize)]
struct YtDlpMediaFormat {
    #[serde(default)]
    format_id: Option<String>,
    #[serde(default)]
    ext: Option<String>,
    #[serde(default)]
    height: Option<u32>,
    #[serde(default)]
    vcodec: Option<String>,
    #[serde(default)]
    acodec: Option<String>,
    #[serde(default)]
    filesize: Option<u64>,
    #[serde(default)]
    filesize_approx: Option<u64>,
    #[serde(default)]
    tbr: Option<f64>,
    /// `https` for direct DASH files, `m3u8_native` for fragmented HLS.
    #[serde(default)]
    protocol: Option<String>,
}

#[derive(Debug, Deserialize)]
struct YtDlpInfo {
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    duration: Option<f64>,
    #[serde(default)]
    thumbnail: Option<String>,
    #[serde(default)]
    filesize: Option<u64>,
    #[serde(default)]
    filesize_approx: Option<u64>,
    #[serde(default)]
    requested_formats: Option<Vec<YtDlpFormat>>,
    #[serde(default)]
    requested_downloads: Option<Vec<YtDlpFormat>>,
    #[serde(default)]
    formats: Vec<YtDlpMediaFormat>,
}

/// One row in the IDM-style quality picker.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct VideoFormatOption {
    /// yt-dlp selector, for example `137+140` or `140`.
    id: String,
    label: String,
    height: Option<u32>,
    ext: String,
    size: Option<u64>,
    /// Size of the video stream alone when audio is a separate track, so the
    /// picker can show the same number YouTube displays next to the quality.
    video_size: Option<u64>,
    /// The size comes from `filesize_approx` or a bitrate estimate.
    size_approx: bool,
    audio_only: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct VideoInfoView {
    id: Option<String>,
    title: String,
    size: Option<u64>,
    duration: Option<f64>,
    thumbnail: Option<String>,
    formats: Vec<VideoFormatOption>,
    /// Set when no video option can be offered (ffmpeg unavailable), so the
    /// picker can explain why only audio is listed.
    warning: Option<String>,
}

fn format_size(format: &YtDlpMediaFormat) -> Option<u64> {
    format.filesize.or(format.filesize_approx)
}

/// yt-dlp does not know the size of every stream (notably some VP9/AV1
/// renditions). Estimate it from the reported bitrate and duration so the
/// picker can still show a useful number.
fn estimated_size(format: &YtDlpMediaFormat, duration: Option<f64>) -> Option<u64> {
    if let Some(size) = format_size(format) {
        return Some(size);
    }
    let tbr = format.tbr?;
    let duration = duration?;
    if tbr <= 0.0 || duration <= 0.0 {
        return None;
    }
    Some((tbr * 1000.0 / 8.0 * duration).round() as u64)
}

fn approximate(format: &YtDlpMediaFormat) -> bool {
    format.filesize.is_none()
}

/// Turn yt-dlp's format list into the handful of choices a person expects:
/// one row per resolution plus an audio row, with sizes when known.
fn build_video_formats(info: &YtDlpInfo, ffmpeg: bool) -> Vec<VideoFormatOption> {
    let audio = info
        .formats
        .iter()
        .filter(|format| {
            format
                .acodec
                .as_deref()
                .map(|codec| codec != "none")
                .unwrap_or(false)
                && format
                    .vcodec
                    .as_deref()
                    .map(|codec| codec == "none")
                    .unwrap_or(false)
                && format.format_id.is_some()
        })
        .max_by(|a, b| {
            let ext_rank = |format: &YtDlpMediaFormat| {
                if format.ext.as_deref() == Some("m4a") {
                    2
                } else if format.ext.as_deref() == Some("mp3") {
                    1
                } else {
                    0
                }
            };
            ext_rank(a).cmp(&ext_rank(b)).then_with(|| {
                format_size(a)
                    .unwrap_or(0)
                    .cmp(&format_size(b).unwrap_or(0))
            })
        });
    let audio_hint = audio.and_then(|format| {
        format.format_id.clone().map(|id| {
            (
                id,
                format_size(format),
                format.ext.clone().unwrap_or_default(),
            )
        })
    });

    let mut by_height: std::collections::BTreeMap<u32, &YtDlpMediaFormat> =
        std::collections::BTreeMap::new();
    for format in &info.formats {
        let has_video = format
            .vcodec
            .as_deref()
            .map(|codec| codec != "none")
            .unwrap_or(false);
        let (Some(height), Some(id), true) = (format.height, format.format_id.as_ref(), has_video)
        else {
            continue;
        };
        if id.is_empty() || height == 0 {
            continue;
        }
        let has_audio = format
            .acodec
            .as_deref()
            .map(|codec| codec != "none")
            .unwrap_or(false);
        if !has_audio && !ffmpeg {
            continue;
        }
        let better = by_height.get(&height).map_or(true, |current| {
            let score = |candidate: &YtDlpMediaFormat| {
                let codec = candidate.vcodec.as_deref().unwrap_or("");
                // H.264/AV1 in MP4 merge cleanly with the M4A audio track;
                // VP9 also remuxes into MP4 when ffmpeg is present. Prefer the
                // codec only when the bitrates are equal.
                let codec_rank = if codec.starts_with("avc1") {
                    3
                } else if codec.starts_with("av01") {
                    2
                } else if codec.starts_with("vp") {
                    1
                } else {
                    0
                };
                let ext_rank = match candidate.ext.as_deref() {
                    Some("mp4") => 2,
                    Some("webm") => 1,
                    _ => 0,
                };
                let size = estimated_size(candidate, info.duration).is_some();
                // Direct DASH files download much faster than fragmented HLS,
                // and the highest bitrate is the stream YouTube itself calls
                // "2160p" (VP9, 507.9 MiB) rather than the smaller AV1 file.
                let direct = matches!(candidate.protocol.as_deref(), Some("https") | Some("http"));
                (
                    direct as u8,
                    size as u8,
                    (candidate.tbr.unwrap_or(0.0) * 10.0) as u64,
                    codec_rank,
                    ext_rank,
                )
            };
            score(format) > score(current)
        });
        if better {
            by_height.insert(height, format);
        }
    }

    let audio_approx = audio.map(approximate).unwrap_or(false);
    let mut options = Vec::new();
    for (height, format) in by_height.iter().rev() {
        let has_audio = format
            .acodec
            .as_deref()
            .map(|codec| codec != "none")
            .unwrap_or(false);
        let selector = if has_audio {
            format.format_id.clone().unwrap_or_default()
        } else {
            match &audio_hint {
                Some((audio_id, _, _)) => {
                    format!("{}+{}", format.format_id.as_deref().unwrap_or(""), audio_id)
                }
                None => format.format_id.clone().unwrap_or_default(),
            }
        };
        let video_size = estimated_size(format, info.duration);
        let (size, size_approx) = if has_audio {
            (video_size, approximate(format))
        } else {
            let audio_size = audio_hint.as_ref().and_then(|hint| hint.1);
            match (video_size, audio_size) {
                (Some(video), Some(audio)) => (
                    Some(video.saturating_add(audio)),
                    approximate(format) || audio_approx,
                ),
                (Some(video), None) => (Some(video), true),
                (None, _) => (None, true),
            }
        };
        // Separate video+audio streams are merged into MP4 by ffmpeg.
        let ext = if !has_audio && ffmpeg {
            "mp4".to_string()
        } else {
            format.ext.clone().unwrap_or_else(|| "mp4".into())
        };
        options.push(VideoFormatOption {
            id: selector,
            label: format!("{height}p · {}", ext.to_uppercase()),
            height: Some(*height),
            ext,
            size,
            video_size: if has_audio || !ffmpeg {
                None
            } else {
                video_size
            },
            size_approx,
            audio_only: false,
        });
    }

    if let Some((audio_id, audio_size, audio_ext)) = audio_hint {
        let (ext, label) = if ffmpeg {
            ("mp3".to_string(), "Audio · MP3".to_string())
        } else {
            let ext = if audio_ext.is_empty() {
                "m4a".to_string()
            } else {
                audio_ext
            };
            (ext.clone(), format!("Audio · {}", ext.to_uppercase()))
        };
        options.push(VideoFormatOption {
            id: audio_id,
            label,
            height: None,
            ext,
            size: audio_size,
            video_size: None,
            size_approx: audio_approx,
            audio_only: true,
        });
    }

    options
}

/// Explain an audio-only picker result: the page has video streams, but
/// every one is a separate track that needs ffmpeg to merge with audio.
fn missing_video_warning(info: &YtDlpInfo, formats: &[VideoFormatOption]) -> Option<String> {
    let has_video_option = formats.iter().any(|format| !format.audio_only);
    let has_video_stream = info.formats.iter().any(|format| {
        format.height.map(|height| height > 0).unwrap_or(false)
            && format
                .vcodec
                .as_deref()
                .map(|codec| codec != "none")
                .unwrap_or(false)
    });
    if !has_video_option && has_video_stream {
        Some(
            "Only audio is available: ffmpeg, which is needed to combine the separate \
             video and audio streams, could not be found or downloaded."
                .to_string(),
        )
    } else {
        None
    }
}

async fn resolve_video_info(app: &AppHandle, url: &str) -> Result<VideoInfoView, String> {
    let binary = ensure_yt_dlp(app)
        .await
        .map_err(|e| format!("Could not prepare the video downloader: {e}"))?;
    let ffmpeg_path = ensure_ffmpeg(app).await;
    let ffmpeg = ffmpeg_path.is_some();
    let mut cmd = TokioCommand::new(&binary);
    hide_console(&mut cmd);
    add_ffmpeg_location(&mut cmd, ffmpeg_path.as_deref());
    cmd.args(["--no-warnings", "--no-playlist", "--no-color", "-J", url]);
    let output = tokio::time::timeout(Duration::from_secs(120), cmd.output())
        .await
        .map_err(|_| "Timed out while reading the video information".to_string())?
        .map_err(|e| format!("Could not run yt-dlp: {e}"))?;
    if !output.status.success() {
        return Err(clean_tool_error(&String::from_utf8_lossy(&output.stderr)));
    }
    let info: YtDlpInfo = serde_json::from_slice(&output.stdout)
        .map_err(|e| format!("Unexpected yt-dlp output: {e}"))?;
    let formats = build_video_formats(&info, ffmpeg);
    let warning = missing_video_warning(&info, &formats);
    let size = formats
        .iter()
        .filter(|format| !format.audio_only)
        .filter_map(|format| format.size)
        .max();
    Ok(VideoInfoView {
        id: info.id,
        title: info
            .title
            .filter(|value| !value.trim().is_empty())
            .unwrap_or_else(|| display_name(url)),
        size,
        duration: info.duration,
        thumbnail: info.thumbnail,
        formats,
        warning,
    })
}

fn yt_dlp_total(info: &YtDlpInfo) -> u64 {
    let mut total = 0u64;
    if let Some(formats) = info
        .requested_formats
        .as_ref()
        .or(info.requested_downloads.as_ref())
    {
        for format in formats {
            if let Some(size) = format.filesize.or(format.filesize_approx) {
                total = total.saturating_add(size);
            }
        }
    }
    if total == 0 {
        info.filesize.or(info.filesize_approx).unwrap_or(0)
    } else {
        total
    }
}

fn yt_dlp_selector(ffmpeg: bool) -> &'static str {
    if ffmpeg {
        "bv*[height<=1080][ext=mp4]+ba[ext=m4a]/b[ext=mp4]/b"
    } else {
        "b[ext=mp4]/b[ext=webm]/b"
    }
}

async fn yt_dlp_info(
    binary: &Path,
    url: &str,
    selector: &str,
    ffmpeg: Option<&Path>,
) -> Result<YtDlpInfo, String> {
    let mut cmd = TokioCommand::new(binary);
    hide_console(&mut cmd);
    add_ffmpeg_location(&mut cmd, ffmpeg);
    cmd.args([
        "--no-warnings",
        "--no-playlist",
        "--no-color",
        "-f",
        selector,
        "-J",
        url,
    ]);
    let output = tokio::time::timeout(Duration::from_secs(120), cmd.output())
        .await
        .map_err(|_| "Timed out while reading the video information".to_string())?
        .map_err(|e| format!("Could not run yt-dlp: {e}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(clean_tool_error(&stderr));
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    serde_json::from_str(stdout.trim()).map_err(|e| format!("Unexpected yt-dlp output: {e}"))
}

fn clean_tool_error(text: &str) -> String {
    let trimmed = text.trim();
    let line = trimmed
        .lines()
        .rev()
        .find(|line| !line.trim().is_empty())
        .unwrap_or(trimmed);
    line.trim_start_matches("ERROR: ").trim().to_string()
}

/// Pull the `[video-id]` marker out of a dialog-provided filename. The marker
/// was produced by an earlier yt-dlp lookup, so it lets the download start
/// without resolving the same metadata again.
fn video_marker_from_filename(name: &str) -> Option<String> {
    let stem = Path::new(name).file_stem()?.to_str()?;
    let start = stem.rfind('[')?;
    let end = stem[start..].find(']')? + start;
    let id = stem.get(start + 1..end)?;
    if (6..=32).contains(&id.len())
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        Some(id.to_string())
    } else {
        None
    }
}

/// Extract the stream size from a yt-dlp progress line such as
/// `[download]  45.2% of  2.24MiB at  1.20MiB/s ETA 00:01`.
fn parse_yt_dlp_total_size(line: &str) -> Option<u64> {
    let text = line.trim();
    let rest = text.strip_prefix("[download]")?.trim();
    let (_, rest) = rest.split_once('%')?;
    let rest = rest.trim().strip_prefix("of")?.trim();
    let rest = rest.strip_prefix('~').unwrap_or(rest).trim();
    let mut parts = rest.split_whitespace();
    let token = parts.next()?;
    let split = token
        .find(|c: char| !(c.is_ascii_digit() || c == '.'))
        .unwrap_or(token.len());
    let value: f64 = token[..split].parse().ok()?;
    let mut unit = token[split..].to_ascii_lowercase();
    if unit.is_empty() {
        unit = parts.next()?.to_ascii_lowercase();
    }
    let factor = match unit.as_str() {
        "b" | "bytes" => 1.0,
        "kib" | "kb" => 1024.0,
        "mib" | "mb" => 1024.0 * 1024.0,
        "gib" | "gb" => 1024.0 * 1024.0 * 1024.0,
        "tib" | "tb" => 1024.0 * 1024.0 * 1024.0 * 1024.0,
        _ => return None,
    };
    Some((value * factor) as u64)
}

fn find_yt_dlp_output(dir: &Path, marker: Option<&str>, since: SystemTime) -> Option<PathBuf> {
    let mut best: Option<(SystemTime, PathBuf)> = None;
    let mut stack = vec![dir.to_path_buf()];
    while let Some(path) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&path) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            if meta.is_dir() {
                stack.push(path);
                continue;
            }
            if !meta.is_file() {
                continue;
            }
            let name = path
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            if name.ends_with(".part")
                || name.ends_with(".ytdl")
                || name.ends_with(".temp")
                || name.ends_with(".frag")
                || name.ends_with(".dmstate")
            {
                continue;
            }
            if let Some(marker) = marker {
                if !name.contains(&marker.to_ascii_lowercase()) {
                    continue;
                }
            }
            let Ok(modified) = meta.modified() else {
                continue;
            };
            if modified < since {
                continue;
            }
            if best
                .as_ref()
                .map(|(when, _)| modified >= *when)
                .unwrap_or(true)
            {
                best = Some((modified, path));
            }
        }
    }
    best.map(|(_, path)| path)
}

fn job_state(app: &AppHandle, id: &str) -> Option<String> {
    let st = app.state::<AppState>();
    let jobs = st.jobs.lock().unwrap_or_else(|e| e.into_inner());
    jobs.get(id).map(|rec| rec.view.state.clone())
}

#[allow(clippy::too_many_arguments)]
async fn spawn_yt_dlp(
    app: AppHandle,
    id: String,
    url: String,
    dest: PathBuf,
    filename: Option<String>,
    format: Option<String>,
    audio_only: bool,
    expected_size: Option<u64>,
) -> Result<(), String> {
    let binary = ensure_yt_dlp(&app)
        .await
        .map_err(|e| format!("Could not prepare the video downloader: {e}"))?;
    let ffmpeg_path = ensure_ffmpeg(&app).await;
    let ffmpeg = ffmpeg_path.is_some();
    let selector = if audio_only && !ffmpeg {
        "ba[ext=m4a]/ba/b".to_string()
    } else {
        format.unwrap_or_else(|| yt_dlp_selector(ffmpeg).to_string())
    };
    let started = SystemTime::now();

    let cancel = {
        let st = app.state::<AppState>();
        let jobs = st.jobs.lock().unwrap_or_else(|e| e.into_inner());
        jobs.get(&id).and_then(|rec| rec.cancel.clone())
    }
    .unwrap_or_default();

    // The user may press Cancel while yt-dlp is still resolving metadata.
    if cancel.is_cancelled() {
        update_job(&app, &id, |rec| {
            rec.view.state = "paused".into();
            rec.view.speed_bps = 0.0;
            rec.view.eta_secs = None;
            rec.view.error = None;
            rec.cancel = None;
        });
        return Ok(());
    }

    // Metadata lookup can take several seconds on Facebook/Instagram. Mark the
    // job as active first so the UI shows work in flight instead of "starting".
    update_job(&app, &id, |rec| {
        rec.view.state = "downloading".into();
        rec.view.error = None;
        if let Some(size) = expected_size {
            rec.view.total = size;
        }
    });

    // The dialog already resolved this video and its filename carries the id
    // marker, so skip the second metadata call that would delay the transfer
    // by several seconds. Fall back to yt-dlp when the name has no marker.
    let known_marker = filename.as_deref().and_then(video_marker_from_filename);
    let info = if known_marker.is_some() {
        None
    } else {
        match yt_dlp_info(&binary, &url, &selector, ffmpeg_path.as_deref()).await {
            Ok(info) => Some(info),
            Err(error) => {
                // Metadata can fail on sites that only resolve during the
                // actual download. Keep going; the download step reports the
                // real error.
                eprintln!("yt-dlp info: {error}");
                None
            }
        }
    };

    // Cancelling during the metadata lookup must not start a fresh transfer.
    if cancel.is_cancelled() {
        update_job(&app, &id, |rec| {
            rec.view.state = "paused".into();
            rec.view.speed_bps = 0.0;
            rec.view.eta_secs = None;
            rec.view.error = None;
            rec.cancel = None;
        });
        return Ok(());
    }

    let marker = known_marker.or_else(|| info.as_ref().and_then(|info| info.id.clone()));
    let title = info
        .as_ref()
        .and_then(|info| info.title.clone())
        .filter(|title| !title.trim().is_empty())
        .or_else(|| {
            filename.as_deref().map(|name| {
                Path::new(name)
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or(name)
                    .to_string()
            })
        })
        .unwrap_or_else(|| display_name(&url));
    let reported_total = info.as_ref().map(yt_dlp_total).unwrap_or(0);

    update_job(&app, &id, |rec| {
        rec.view.state = "downloading".into();
        rec.view.name = title.clone();
        // A fragmented video stream has no known size, so `yt-dlp -J` often
        // only reports the audio stream here (e.g. 4.29 MB). Keep the size the
        // user picked in the dialog unless the real total is larger.
        if reported_total > rec.view.total {
            rec.view.total = reported_total;
        }
        rec.view.error = None;
    });

    let expected = marker
        .as_ref()
        .map(|marker| vec![format!("[{marker}]")])
        .unwrap_or_default();
    start_service_progress(app.clone(), id.clone(), dest.clone(), expected, false, None);

    let mut cmd = TokioCommand::new(&binary);
    hide_console(&mut cmd);
    add_ffmpeg_location(&mut cmd, ffmpeg_path.as_deref());
    cmd.arg("--no-warnings")
        .arg("--no-playlist")
        .arg("--no-color")
        .arg("--newline")
        .arg("--retries")
        .arg("3")
        // YouTube throttles a single long connection. Splitting the request
        // into ranged chunks is several times faster (and still resumable).
        .arg("--http-chunk-size")
        .arg("10M")
        .arg("--concurrent-fragments")
        .arg("16")
        .arg("-f")
        .arg(&selector);
    if audio_only && ffmpeg {
        cmd.arg("-x")
            .arg("--audio-format")
            .arg("mp3")
            .arg("--audio-quality")
            .arg("0");
    } else if ffmpeg {
        cmd.arg("--merge-output-format").arg("mp4");
    }
    // Prefer the exact name shown in the dialog (it already contains the video
    // id marker). Otherwise fall back to yt-dlp's title/id template.
    let output_template = filename
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(|name| {
            let stem = Path::new(name)
                .file_stem()
                .and_then(|value| value.to_str())
                .unwrap_or(name);
            // `%` starts a template field in yt-dlp; literal percent needs `%%`.
            let stem = stem.replace('%', "%%");
            format!("{stem}.%(ext)s")
        })
        .unwrap_or_else(|| "%(title).150B [%(id)s].%(ext)s".to_string());

    cmd.arg("-P")
        .arg(&dest)
        .arg("-o")
        .arg(&output_template)
        .arg(&url)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("Could not start yt-dlp: {e}"))?;
    let stdout = child.stdout.take().ok_or("yt-dlp stdout was unavailable")?;
    let mut stderr = child.stderr.take().ok_or("yt-dlp stderr was unavailable")?;
    let stdout_app = app.clone();
    let stdout_id = id.clone();
    let stdout_task = tokio::spawn(async move {
        use tokio::io::AsyncBufReadExt;

        let mut reader = tokio::io::BufReader::new(stdout);
        let mut buf = String::new();
        let mut line: Vec<u8> = Vec::new();
        // yt-dlp downloads the video and audio as separate streams. Every
        // stream starts with a `[download] Destination:` line, and fragmented
        // streams (DASH/HLS) refine their size estimate as they go. Track the
        // finished streams by their real file size and let the current stream
        // contribute its latest estimate. Actual downloaded bytes come from
        // `start_service_progress`, which watches the files on disk.
        let mut stream_total: Option<u64> = None;
        let mut completed_bytes: u64 = 0;
        loop {
            line.clear();
            // Read raw bytes: media titles are not guaranteed to be valid
            // UTF-8. Dropping the pipe on a decode error makes yt-dlp itself
            // fail with `OSError: [Errno 22]` when it next writes progress.
            match reader.read_until(b'\n', &mut line).await {
                Ok(0) | Err(_) => break,
                Ok(_) => {
                    let text = String::from_utf8_lossy(&line);
                    if text.contains("[download] Destination:") {
                        // A new stream begins: bank the final size of the one
                        // that just finished.
                        if let Some(previous) = stream_total.take() {
                            completed_bytes = completed_bytes.saturating_add(previous);
                        }
                    }
                    let reported = parse_yt_dlp_total_size(&text);
                    if let Some(total) = reported {
                        stream_total = Some(total);
                    }
                    if let Some(total) = stream_total {
                        let aggregate = completed_bytes.saturating_add(total);
                        // Until the second stream starts, the reported size only
                        // covers the video track. Showing it as the total makes
                        // the bar jump from 100% back to 45% later, so keep the
                        // combined size from the dialog until both streams are
                        // accounted for.
                        let display_total = if completed_bytes > 0 {
                            aggregate
                        } else {
                            expected_size.map_or(aggregate, |expected| expected.max(aggregate))
                        };
                        update_job(&stdout_app, &stdout_id, |rec| {
                            // Ignore the tiny seed estimate of a fragmented
                            // stream; start moving once it is meaningful.
                            if display_total >= 1_048_576 || expected_size.is_some() {
                                rec.view.total = display_total;
                            }
                        });
                    }
                    buf.push_str(&text);
                }
            }
        }
        buf
    });
    let stderr_task = tokio::spawn(async move {
        let mut buf = String::new();
        let _ = stderr.read_to_string(&mut buf).await;
        buf
    });

    let status = tokio::select! {
        result = child.wait() => result.map_err(|e| format!("yt-dlp failed: {e}"))?,
        _ = cancel.cancelled() => {
            // yt-dlp re-executes itself on Windows, so killing only the direct
            // child leaves the real downloader running (and holding the file).
            if let Some(pid) = child.id() {
                kill_process_tree(pid).await;
            }
            let _ = child.kill().await;
            let _ = stdout_task.await;
            let _ = stderr_task.await;
            // Keep the job in the main window as a stopped download; the
            // partial fragments are only removed when the user deletes it.
            update_job(&app, &id, |rec| {
                rec.view.state = "paused".into();
                rec.view.speed_bps = 0.0;
                rec.view.eta_secs = None;
                rec.view.error = None;
                rec.cancel = None;
            });
            return Ok(());
        }
    };
    let _stdout = stdout_task.await.unwrap_or_default();
    let stderr = stderr_task.await.unwrap_or_default();

    if !status.success() {
        if matches!(job_state(&app, &id).as_deref(), Some("paused") | None) {
            return Ok(());
        }
        let error = clean_tool_error(&stderr);
        fail_service_job(
            &app,
            &id,
            if error.is_empty() {
                "The video download failed"
            } else {
                &error
            },
        );
        return Ok(());
    }

    // yt-dlp exits successfully without writing anything when the target file
    // already exists ("has already been downloaded"). Accept that existing file
    // instead of reporting a failure.
    let Some(path) = find_yt_dlp_output(&dest, marker.as_deref(), started).or_else(|| {
        marker
            .as_deref()
            .and_then(|marker| find_yt_dlp_output(&dest, Some(marker), UNIX_EPOCH))
    }) else {
        fail_service_job(&app, &id, "yt-dlp finished but no video file was found");
        return Ok(());
    };

    record_direct_download(
        &app,
        &path,
        &url,
        if audio_only { "audio" } else { "video" },
    );
    complete_service_job(&app, &id, &[path]);
    Ok(())
}

fn is_torrent(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    lower.starts_with("magnet:")
        || lower.ends_with(".torrent")
        || lower.contains(".torrent?")
        || lower.contains(".torrent#")
}

fn host_matches(host: &str, domain: &str) -> bool {
    host == domain || host.ends_with(&format!(".{domain}"))
}

/// A Telegram post link that can be resolved by the tdln picker.
fn is_telegram_link(url: &str) -> bool {
    let Ok(parsed) = tauri::Url::parse(url) else {
        return false;
    };
    let host = parsed.host_str().unwrap_or("").to_ascii_lowercase();
    if !(host_matches(&host, "t.me") || host_matches(&host, "telegram.me")) {
        return false;
    }
    parsed
        .path_segments()
        .map(|segments| segments.filter(|part| !part.is_empty()).count() >= 2)
        .unwrap_or(false)
}

/// A Mega public file or folder link.
fn is_mega_link(url: &str) -> bool {
    let Ok(parsed) = tauri::Url::parse(url) else {
        return false;
    };
    let host = parsed.host_str().unwrap_or("").to_ascii_lowercase();
    if !(host_matches(&host, "mega.nz") || host_matches(&host, "mega.co.nz")) {
        return false;
    }
    let path = parsed.path();
    path.starts_with("/file/")
        || path.starts_with("/folder/")
        || parsed
            .fragment()
            .map(|f| f.starts_with('!') || f.starts_with("F!") || f.starts_with("N!"))
            .unwrap_or(false)
}

fn normalize_category(value: &str) -> Option<String> {
    match value {
        "video" | "audio" | "image" | "document" | "archive" | "program" | "torrent" | "other" => {
            Some(value.to_string())
        }
        _ => None,
    }
}

/// Everything needed to create one job. Grouped so callers stay readable and
/// the engine entry point keeps a small signature.
struct DownloadSpec {
    url: String,
    connections: Option<usize>,
    filename: Option<String>,
    source: String,
    dest_dir: Option<PathBuf>,
    category: Option<String>,
    yt_format: Option<String>,
    audio_only: bool,
    /// Sum of the video and audio streams picked in the dialog. yt-dlp reports
    /// each stream separately, so this is the total the popup should show.
    expected_size: Option<u64>,
}

async fn start_download(app: &AppHandle, spec: DownloadSpec) -> Result<JobView, String> {
    let DownloadSpec {
        url,
        connections,
        filename,
        source,
        dest_dir,
        category,
        yt_format,
        audio_only,
        expected_size,
    } = spec;
    let source = source.as_str();
    let url = url.trim().to_string();
    if url.is_empty() {
        return Err("Enter a URL or magnet link".into());
    }
    let lower = url.to_ascii_lowercase();
    if !(lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower.starts_with("magnet:"))
    {
        return Err("Only http(s) URLs and magnet links are supported".into());
    }

    // Check if it's a Telegram URL - use tdln-based downloader
    let lower = url.to_ascii_lowercase();
    let is_telegram = lower.starts_with("https://t.me/")
        || lower.starts_with("http://t.me/")
        || lower.starts_with("https://telegram.me/")
        || lower.starts_with("http://telegram.me/");

    let filename = filename
        .as_deref()
        .map(dm_engine::util::sanitize_filename)
        .filter(|name| !name.is_empty() && name != "download");

    let id = {
        let st = app.state::<AppState>();
        st.next_id.fetch_add(1, Ordering::SeqCst).to_string()
    };
    let torrent = is_torrent(&url);
    let is_telegram_url = is_telegram && !torrent;
    let is_video = !torrent && !is_telegram_url && is_video_page_url(&url);
    let video_cancel = is_video.then(CancellationToken::new);
    let video_dest = dest_dir
        .clone()
        .unwrap_or_else(|| current_download_dir(app));
    let requested_filename = filename.clone();

    let record = JobRecord {
        view: JobView {
            id: id.clone(),
            url: url.clone(),
            name: filename.clone().unwrap_or_else(|| display_name(&url)),
            kind: if torrent {
                "torrent"
            } else if is_telegram_url {
                "telegram"
            } else if is_video {
                "video"
            } else {
                "http"
            }
            .to_string(),
            state: "starting".to_string(),
            downloaded: 0,
            total: expected_size.unwrap_or(0),
            speed_bps: 0.0,
            eta_secs: None,
            error: None,
            path: None,
            files: Vec::new(),
            started_at: now_millis() as u64,
        },
        connections: connections.unwrap_or(8).clamp(1, 32),
        filename,
        source: source.to_string(),
        dest_dir,
        category: category.and_then(|value| normalize_category(&value)),
        cancel: video_cancel,
        torrent: None,
    };

    let view = {
        let st = app.state::<AppState>();
        let mut jobs = st.jobs.lock().unwrap_or_else(|e| e.into_inner());
        jobs.insert(id.clone(), record);
        jobs.get(&id)
            .map(|r| r.view.clone())
            .unwrap_or_else(|| unreachable!())
    };
    emit_view(app, view.clone());

    if torrent {
        let bg_app = app.clone();
        let bg_id = id.clone();
        let bg_url = url.clone();
        tauri::async_runtime::spawn(async move {
            if let Err(err) = spawn_torrent(bg_app.clone(), bg_id.clone(), bg_url).await {
                update_job(&bg_app, &bg_id, |rec| {
                    rec.view.state = "error".into();
                    rec.view.error = Some(err);
                });
            }
        });
    } else if is_telegram_url {
        // Use Telegram downloader (tdln-based)
        let bg_app = app.clone();
        let bg_id = id.clone();
        let bg_url = url.clone();
        tauri::async_runtime::spawn(async move {
            if let Err(err) = spawn_telegram_download(bg_app.clone(), bg_id.clone(), bg_url).await {
                update_job(&bg_app, &bg_id, |rec| {
                    rec.view.state = "error".into();
                    rec.view.error = Some(err);
                });
            }
        });
    } else if is_video {
        let bg_app = app.clone();
        let bg_id = id.clone();
        let bg_url = url.clone();
        tauri::async_runtime::spawn(async move {
            if let Err(err) = spawn_yt_dlp(
                bg_app.clone(),
                bg_id.clone(),
                bg_url,
                video_dest,
                requested_filename,
                yt_format,
                audio_only,
                expected_size,
            )
            .await
            {
                update_job(&bg_app, &bg_id, |rec| {
                    rec.view.state = "error".into();
                    rec.view.error = Some(err);
                    rec.view.speed_bps = 0.0;
                    rec.view.eta_secs = None;
                });
            }
        });
    } else {
        spawn_http(app.clone(), id, url);
    }

    Ok(view)
}

fn spawn_http(app: AppHandle, id: String, url: String) {
    let (engine, connections, filename, dir) = {
        let st = app.state::<AppState>();
        let jobs = st.jobs.lock().unwrap_or_else(|e| e.into_inner());
        let (connections, filename, dest) = jobs
            .get(&id)
            .map(|r| (r.connections, r.filename.clone(), r.dest_dir.clone()))
            .unwrap_or((8, None, None));
        drop(jobs);
        let dir = dest.unwrap_or_else(|| current_download_dir(&app));
        (st.engine.clone(), connections, filename, dir)
    };

    let cancel = CancellationToken::new();
    {
        let st = app.state::<AppState>();
        let mut jobs = st.jobs.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(rec) = jobs.get_mut(&id) {
            rec.cancel = Some(cancel.clone());
            rec.view.state = "downloading".into();
            rec.view.error = None;
        }
    }
    if let Some(view) = jobs_snapshot(&app).into_iter().find(|v| v.id == id) {
        emit_view(&app, view);
    }

    let (tx, mut rx) = mpsc::unbounded_channel::<HttpProgress>();
    {
        let app = app.clone();
        let id = id.clone();
        tokio::spawn(async move {
            while let Some(p) = rx.recv().await {
                update_job(&app, &id, |rec| {
                    rec.view.downloaded = p.downloaded;
                    if let Some(total) = p.total {
                        rec.view.total = total;
                    }
                    rec.view.speed_bps = p.speed_bps;
                    rec.view.eta_secs = p.eta_secs;
                });
            }
        });
    }

    tokio::spawn(async move {
        let result = engine
            .download(
                &url,
                DownloadOptions {
                    output_dir: dir,
                    filename,
                    connections,
                    ..Default::default()
                },
                Some(cancel),
                Some(tx),
            )
            .await;

        match result {
            Ok(DownloadOutcome::Completed {
                path,
                bytes,
                sha256,
            }) => {
                update_job(&app, &id, |rec| {
                    rec.view.state = "completed".into();
                    rec.view.downloaded = bytes;
                    rec.view.total = bytes;
                    rec.view.speed_bps = 0.0;
                    rec.view.eta_secs = None;
                    if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                        rec.view.name = name.to_string();
                    }
                    rec.view.path = Some(path.to_string_lossy().into_owned());
                    rec.view.files = files_from_paths(std::slice::from_ref(&path));
                    rec.cancel = None;
                });
                record_completion(&app, &id, bytes, sha256);
            }
            Ok(DownloadOutcome::Paused { path, downloaded }) => {
                update_job(&app, &id, |rec| {
                    rec.view.state = "paused".into();
                    rec.view.downloaded = downloaded;
                    rec.view.speed_bps = 0.0;
                    rec.view.eta_secs = None;
                    rec.view.path = Some(path.to_string_lossy().into_owned());
                    rec.cancel = None;
                });
            }
            Err(err) => {
                let paused = {
                    let st = app.state::<AppState>();
                    let jobs = st.jobs.lock().unwrap_or_else(|e| e.into_inner());
                    jobs.get(&id)
                        .and_then(|r| r.cancel.as_ref())
                        .map(|c| c.is_cancelled())
                        .unwrap_or(false)
                };
                update_job(&app, &id, |rec| {
                    rec.view.state = if paused { "paused" } else { "error" }.into();
                    if !paused {
                        rec.view.error = Some(err.to_string());
                    }
                    rec.view.speed_bps = 0.0;
                    rec.view.eta_secs = None;
                    rec.cancel = None;
                });
            }
        }
    });
}

async fn spawn_torrent(app: AppHandle, id: String, url: String) -> Result<(), String> {
    let (cell, dir) = {
        let st = app.state::<AppState>();
        let jobs = st.jobs.lock().unwrap_or_else(|e| e.into_inner());
        let dest = jobs.get(&id).and_then(|r| r.dest_dir.clone());
        drop(jobs);
        (
            Arc::clone(&st.torrent_engine),
            dest.unwrap_or_else(|| current_download_dir(&app)),
        )
    };

    update_job(&app, &id, |rec| {
        rec.view.state = "initializing".into();
    });

    let init_dir = dir.clone();
    let engine = cell
        .get_or_try_init(|| async move {
            TorrentEngine::new(init_dir)
                .await
                .map_err(|e| e.to_string())
        })
        .await?;
    let job = engine
        .add(&url, false, Some(dir))
        .await
        .map_err(|e| e.to_string())?;

    // The job may have been removed while metadata was being fetched.
    let still_wanted = {
        let st = app.state::<AppState>();
        let jobs = st.jobs.lock().unwrap_or_else(|e| e.into_inner());
        jobs.contains_key(&id)
    };
    if !still_wanted {
        let _ = job.remove(false).await;
        return Ok(());
    }

    let progress = job.progress();
    let output = job.output_path().to_string_lossy().into_owned();
    {
        let st = app.state::<AppState>();
        let mut jobs = st.jobs.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(rec) = jobs.get_mut(&id) {
            rec.torrent = Some(job.clone());
            rec.view.state = if progress.finished {
                "completed"
            } else {
                "downloading"
            }
            .into();
            rec.view.downloaded = progress.progress_bytes;
            rec.view.total = progress.total_bytes;
            if let Some(name) = progress.name {
                rec.view.name = name;
            }
            rec.view.path = Some(output);
        }
    }
    if let Some(view) = jobs_snapshot(&app).into_iter().find(|v| v.id == id) {
        emit_view(&app, view);
    }
    spawn_torrent_monitor(app, id, job);
    Ok(())
}

fn spawn_torrent_monitor(app: AppHandle, id: String, job: TorrentJob) {
    tokio::spawn(async move {
        let mut last_bytes = 0u64;
        let mut last_time = Instant::now();

        loop {
            tokio::time::sleep(Duration::from_millis(600)).await;

            let exists = {
                let st = app.state::<AppState>();
                let jobs = st.jobs.lock().unwrap_or_else(|e| e.into_inner());
                jobs.contains_key(&id)
            };
            if !exists {
                break;
            }

            let p = job.progress();
            let now = Instant::now();
            let dt = now.duration_since(last_time).as_secs_f64().max(0.001);
            let speed = p.progress_bytes.saturating_sub(last_bytes) as f64 / dt;
            last_bytes = p.progress_bytes;
            last_time = now;

            let finished = p.finished;
            let errored = p.state == "error";
            let path = job.output_path().to_string_lossy().into_owned();
            let progress_bytes = p.progress_bytes;
            let total_bytes = p.total_bytes;
            let name = p.name.clone();
            let error = p.error.clone();
            let eta = if speed > 0.0 && total_bytes > progress_bytes {
                Some((total_bytes - progress_bytes) as f64 / speed)
            } else {
                None
            };

            update_job(&app, &id, |rec| {
                rec.view.downloaded = progress_bytes;
                rec.view.total = total_bytes;
                if let Some(name) = name {
                    rec.view.name = name;
                }
                if let Some(err) = error {
                    rec.view.error = Some(err);
                }
                if finished {
                    rec.view.state = "completed".into();
                    rec.view.speed_bps = 0.0;
                    rec.view.eta_secs = None;
                    rec.view.path = Some(path.clone());
                    let output = PathBuf::from(&path);
                    rec.view.files = if output.is_dir() {
                        files_in_directory(&output)
                    } else {
                        files_from_paths(std::slice::from_ref(&output))
                    };
                } else if errored {
                    rec.view.state = "error".into();
                    rec.view.speed_bps = 0.0;
                    rec.view.eta_secs = None;
                } else {
                    rec.view.speed_bps = speed;
                    rec.view.eta_secs = eta;
                    if rec.view.state != "paused" {
                        rec.view.state = "downloading".into();
                    }
                }
            });

            if finished {
                record_completion(&app, &id, total_bytes.max(progress_bytes), None);
                break;
            }
            if errored {
                break;
            }
        }
    });
}

/// Spawn a Telegram download using tdln binary
async fn spawn_telegram_download(app: AppHandle, id: String, url: String) -> Result<(), String> {
    let st = app.state::<AppState>();
    let downloader = st
        .telegram_downloader
        .get_or_try_init(|| async {
            TelegramDownloader::new_with_namespace(current_telegram_namespace(&app))
                .map_err(|e| e.to_string())
        })
        .await?;

    // Get the job to find dest_dir
    let dest_dir = {
        let st = app.state::<AppState>();
        let jobs = st.jobs.lock().unwrap_or_else(|e| e.into_inner());
        jobs.get(&id)
            .and_then(|r| r.dest_dir.clone())
            .unwrap_or_else(|| current_download_dir(&app))
    };

    // Extract media from the URL
    let media_files = downloader
        .extract_media_from_url(&url)
        .await
        .map_err(|e| e.to_string())?;

    if media_files.is_empty() {
        return Err("No media found in Telegram message".into());
    }

    let expected: Vec<String> = media_files
        .iter()
        .map(|file| file.file_name.clone())
        .collect();
    let pid_handle = Arc::new(AtomicU32::new(0));
    start_service_progress(
        app.clone(),
        id.clone(),
        dest_dir.clone(),
        expected,
        true,
        Some(pid_handle.clone()),
    );

    // Create download options
    let options = TelegramDownloadOptions {
        output_dir: dest_dir,
        selected_files: vec![], // Will download all
        max_concurrent: 4,
    };
    let on_spawn: PidCallback = Arc::new(move |pid| {
        pid_handle.store(pid, Ordering::Relaxed);
    });

    // Download files
    let downloaded = downloader
        .download_files(
            media_files
                .into_iter()
                .map(|mut f| {
                    f.selected = true;
                    f
                })
                .collect(),
            options,
            Some(on_spawn),
        )
        .await
        .map_err(|e| e.to_string())?;

    // Update job with completion status
    for downloaded_file in downloaded {
        update_job(&app, &id, |rec| {
            rec.view.state = "completed".into();
            rec.view.downloaded = downloaded_file.file_size as u64;
            rec.view.total = downloaded_file.file_size as u64;
            rec.view.speed_bps = 0.0;
            rec.view.eta_secs = None;
            rec.view.path = downloaded_file
                .local_path
                .as_ref()
                .map(|p| p.to_string_lossy().to_string());
            if let Some(path) = downloaded_file.local_path.as_ref() {
                rec.view.files = files_from_paths(std::slice::from_ref(path));
            }
            if let Some(name) = downloaded_file
                .local_path
                .as_ref()
                .and_then(|p| p.file_name().and_then(|n| n.to_str()))
            {
                rec.view.name = name.to_string();
            }
        });
    }

    record_completion(&app, &id, 0, None);
    Ok(())
}

#[tauri::command]
async fn add_download(
    app: AppHandle,
    url: String,
    connections: Option<usize>,
    filename: Option<String>,
) -> Result<Option<JobView>, String> {
    let url = url.trim().to_string();
    let download_dir = current_download_dir(&app).to_string_lossy().into_owned();
    if is_telegram_link(&url) {
        open_telegram_picker(app, url, Some(download_dir)).await?;
        return Ok(None);
    }
    if is_mega_link(&url) {
        open_mega_picker(app, url, Some(download_dir)).await?;
        return Ok(None);
    }
    if is_torrent(&url) {
        return start_download(
            &app,
            DownloadSpec {
                url,
                connections,
                filename,
                source: "app".into(),
                dest_dir: None,
                category: None,
                yt_format: None,
                audio_only: false,
                expected_size: None,
            },
        )
        .await
        .map(Some);
    }
    // Everything else goes through the IDM-style prompt, which now starts the
    // transfer automatically once the name and size are known.
    enqueue_pending(&app, url, filename, connections, "app")
        .await
        .map(|_| None)
}

#[tauri::command]
fn list_jobs(app: AppHandle) -> Vec<JobView> {
    jobs_snapshot(&app)
}

#[tauri::command]
async fn pause_job(app: AppHandle, id: String) -> Result<(), String> {
    let (cancel, torrent) = {
        let st = app.state::<AppState>();
        let jobs = st.jobs.lock().unwrap_or_else(|e| e.into_inner());
        let rec = jobs.get(&id).ok_or("no such job")?;
        (rec.cancel.clone(), rec.torrent.clone())
    };

    if let Some(cancel) = &cancel {
        cancel.cancel();
    }
    if let Some(torrent) = torrent {
        torrent.pause().await.map_err(|e| e.to_string())?;
    }

    update_job(&app, &id, |rec| {
        rec.view.state = "paused".into();
        rec.view.speed_bps = 0.0;
        rec.view.eta_secs = None;
    });
    Ok(())
}

#[tauri::command]
async fn resume_job(app: AppHandle, id: String) -> Result<(), String> {
    let (url, torrent, kind, dest_dir, filename) = {
        let st = app.state::<AppState>();
        let jobs = st.jobs.lock().unwrap_or_else(|e| e.into_inner());
        let rec = jobs.get(&id).ok_or("no such job")?;
        (
            rec.view.url.clone(),
            rec.torrent.clone(),
            rec.view.kind.clone(),
            rec.dest_dir.clone(),
            rec.filename.clone(),
        )
    };

    if let Some(torrent) = torrent {
        torrent.resume().await.map_err(|e| e.to_string())?;
        update_job(&app, &id, |rec| {
            rec.view.state = "downloading".into();
            rec.view.error = None;
        });
    } else if kind == "http" {
        spawn_http(app.clone(), id, url);
    } else if kind == "video" {
        let cancel = CancellationToken::new();
        update_job(&app, &id, |rec| {
            rec.view.state = "downloading".into();
            rec.view.error = None;
            rec.view.speed_bps = 0.0;
            rec.view.eta_secs = None;
            rec.cancel = Some(cancel.clone());
        });
        let dest = dest_dir.unwrap_or_else(|| current_download_dir(&app));
        let bg_app = app.clone();
        let bg_id = id.clone();
        tauri::async_runtime::spawn(async move {
            if let Err(err) = spawn_yt_dlp(
                bg_app.clone(),
                bg_id.clone(),
                url,
                dest,
                filename,
                None,
                false,
                None,
            )
            .await
            {
                update_job(&bg_app, &bg_id, |rec| {
                    if rec.view.state == "downloading" {
                        rec.view.state = "error".into();
                        rec.view.error = Some(err);
                    }
                });
            }
        });
    }
    Ok(())
}

/// Delete the target file and every partial/sidecar this job may have written.
/// Returns true while something is still on disk (the worker may still hold a
/// handle on Windows, so callers retry briefly).
fn delete_job_files_once(app: &AppHandle, record: &JobRecord) -> bool {
    let dir = record
        .dest_dir
        .clone()
        .unwrap_or_else(|| current_download_dir(app));
    let mut bases: Vec<PathBuf> = Vec::new();
    if let Some(path) = record.view.path.as_deref() {
        bases.push(PathBuf::from(path));
    }
    for file in &record.view.files {
        let path = PathBuf::from(&file.path);
        if !bases.contains(&path) {
            bases.push(path);
        }
    }
    if let Some(name) = record.filename.as_deref() {
        bases.push(dir.join(name));
    }
    if !record.view.name.is_empty() && record.view.name != "download" {
        bases.push(dir.join(&record.view.name));
    }

    let mut remaining = false;
    for base in &bases {
        let mut candidates = vec![base.clone()];
        for suffix in [".dmstate", ".part", ".ytdl", ".temp", ".frag"] {
            let mut name = base.as_os_str().to_os_string();
            name.push(suffix);
            candidates.push(PathBuf::from(name));
        }
        for path in candidates {
            if path.is_dir() {
                if std::fs::remove_dir_all(&path).is_err() {
                    remaining = true;
                }
            } else if path.exists() && std::fs::remove_file(&path).is_err() {
                remaining = true;
            }
        }

        // yt-dlp names fragments after the title plus the video id, e.g.
        // "Title [abc].f137.mp4.part". Match the shared stem.
        let Some(stem) = base.file_stem().and_then(|value| value.to_str()) else {
            continue;
        };
        if stem.len() < 8 {
            continue;
        }
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Some(name) = path.file_name().and_then(|value| value.to_str()) else {
                continue;
            };
            let lower = name.to_ascii_lowercase();
            let partial = lower.ends_with(".part")
                || lower.ends_with(".ytdl")
                || lower.ends_with(".temp")
                || lower.ends_with(".frag");
            if partial && name.starts_with(stem) && std::fs::remove_file(&path).is_err() {
                remaining = true;
            }
        }
    }

    // yt-dlp also leaves complete per-format files behind when a merged
    // download is cancelled between the video and audio streams, for example
    // `Title [id].f137.mp4` and `Title [id].f140.m4a`. Those share the chosen
    // file stem, so sweep the whole prefix for video jobs.
    if record.view.kind == "video" {
        if let Some(name) = record.filename.as_deref() {
            let stem = Path::new(name)
                .file_stem()
                .and_then(|value| value.to_str())
                .unwrap_or(name);
            if stem.len() >= 8 {
                if let Ok(entries) = std::fs::read_dir(&dir) {
                    for entry in entries.flatten() {
                        let path = entry.path();
                        let file_name = path
                            .file_name()
                            .and_then(|value| value.to_str())
                            .unwrap_or("");
                        let Some(rest) = file_name.strip_prefix(stem) else {
                            continue;
                        };
                        // Only touch yt-dlp's per-format artifacts such as
                        // `.f269.mp4`, never arbitrary files whose names happen
                        // to share the chosen stem.
                        let format_file = rest.strip_prefix(".f").is_some_and(|tail| {
                            tail.chars().take_while(char::is_ascii_digit).count() > 0
                        });
                        if !format_file {
                            continue;
                        }
                        if path.is_dir() {
                            if std::fs::remove_dir_all(&path).is_err() {
                                remaining = true;
                            }
                        } else if std::fs::remove_file(&path).is_err() {
                            remaining = true;
                        }
                    }
                }
            }
        }
    }

    remaining
}

#[tauri::command]
async fn remove_job(app: AppHandle, id: String, delete_files: Option<bool>) -> Result<(), String> {
    let record = {
        let st = app.state::<AppState>();
        let mut jobs = st.jobs.lock().unwrap_or_else(|e| e.into_inner());
        jobs.remove(&id)
    };

    if let Some(record) = record {
        let delete = delete_files.unwrap_or(false);
        if let Some(cancel) = &record.cancel {
            cancel.cancel();
        }
        if let Some(torrent) = &record.torrent {
            let _ = torrent.remove(delete).await;
        }
        let _ = app.emit("job-removed", id);
        if delete {
            // The worker saves its resume sidecar only after it notices the
            // cancellation, so sweep for a few seconds instead of stopping at
            // the first moment the folder looks clean.
            let app = app.clone();
            tauri::async_runtime::spawn(async move {
                for _ in 0..26 {
                    tokio::time::sleep(Duration::from_millis(120)).await;
                    delete_job_files_once(&app, &record);
                }
            });
        }
    }
    Ok(())
}

#[tauri::command]
fn get_settings(app: AppHandle) -> Settings {
    settings_payload(&app)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct DiskSpace {
    free_bytes: u64,
    total_bytes: u64,
}

/// Free/total space on the volume containing `path`, for the storage ring
/// and health card in the UI. Returns `None` when the OS cannot tell us.
#[tauri::command]
fn disk_space(path: String) -> Option<DiskSpace> {
    #[cfg(windows)]
    {
        use windows::core::PCWSTR;
        use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;

        let wide: Vec<u16> = path.encode_utf16().chain(std::iter::once(0)).collect();
        let mut free_available: u64 = 0;
        let mut total: u64 = 0;
        let mut free_total: u64 = 0;
        let result = unsafe {
            GetDiskFreeSpaceExW(
                PCWSTR(wide.as_ptr()),
                Some(&mut free_available),
                Some(&mut total),
                Some(&mut free_total),
            )
        };
        if result.is_ok() && total > 0 {
            return Some(DiskSpace {
                free_bytes: free_available,
                total_bytes: total,
            });
        }
    }
    None
}

/// Change the folder new downloads go to. Existing jobs keep their files where
/// they are; the setting is persisted between launches.
#[tauri::command]
fn set_download_dir(app: AppHandle, path: String) -> Result<Settings, String> {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return Err("Choose a download folder first".into());
    }

    let dir = PathBuf::from(trimmed);
    std::fs::create_dir_all(&dir).map_err(|e| format!("Cannot create that folder: {e}"))?;

    let probe = dir.join(format!(".dm-write-test-{}", std::process::id()));
    std::fs::write(&probe, b"").map_err(|e| format!("That folder is not writable: {e}"))?;
    let _ = std::fs::remove_file(&probe);

    {
        let st = app.state::<AppState>();
        *st.download_dir.lock().unwrap_or_else(|e| e.into_inner()) = dir.clone();
    }
    persist_settings(&app);

    Ok(settings_payload(&app))
}

/// Add or remove the per-user Windows startup entry. The entry launches with
/// `--tray`, so sign-in goes straight to the notification area.
fn apply_autostart(enabled: bool) -> Result<(), String> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        const RUN_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
        let mut cmd = std::process::Command::new("reg");
        if enabled {
            let exe = std::env::current_exe()
                .map_err(|e| format!("Cannot locate the app executable: {e}"))?;
            let command = format!("\"{}\" --tray", exe.display());
            cmd.args([
                "add",
                RUN_KEY,
                "/v",
                AUTOSTART_VALUE,
                "/t",
                "REG_SZ",
                "/d",
                &command,
                "/f",
            ]);
        } else {
            cmd.args(["delete", RUN_KEY, "/v", AUTOSTART_VALUE, "/f"]);
        }
        cmd.creation_flags(CREATE_NO_WINDOW);
        let output = cmd
            .output()
            .map_err(|e| format!("Could not update the Windows startup setting: {e}"))?;
        if enabled && !output.status.success() {
            let detail = String::from_utf8_lossy(&output.stderr);
            return Err(format!(
                "Windows rejected the startup setting: {}",
                detail.trim()
            ));
        }
    }
    #[cfg(not(windows))]
    {
        if enabled {
            return Err("Start with Windows is only supported on Windows".into());
        }
    }
    Ok(())
}

#[tauri::command]
fn set_theme(app: AppHandle, theme: String) -> Settings {
    {
        let st = app.state::<AppState>();
        *st.theme.lock().unwrap_or_else(|e| e.into_inner()) = normalize_theme(&theme);
    }
    persist_settings(&app);
    settings_payload(&app)
}

#[tauri::command]
fn set_start_with_windows(app: AppHandle, enabled: bool) -> Result<Settings, String> {
    apply_autostart(enabled)?;
    {
        let st = app.state::<AppState>();
        *st.start_with_windows
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = enabled;
    }
    persist_settings(&app);
    Ok(settings_payload(&app))
}

#[tauri::command]
fn open_folder(app: AppHandle, id: Option<String>) -> Result<(), String> {
    let selected = id.and_then(|id| {
        let st = app.state::<AppState>();
        let jobs = st.jobs.lock().unwrap_or_else(|e| e.into_inner());
        jobs.get(&id).and_then(|r| r.view.path.clone())
    });
    match selected {
        Some(path) => reveal(Path::new(&path)),
        None => reveal(&current_download_dir(&app)),
    }
}

fn reveal(path: &Path) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        // Explorer joins `/select,` with the following path argument itself, so
        // Rust's normal argument quoting handles spaces in the file name.
        let mut cmd = std::process::Command::new("explorer");
        if path.exists() {
            cmd.arg("/select,").arg(path);
        } else if let Some(parent) = path.parent() {
            cmd.arg(parent);
        } else {
            cmd.arg(path);
        }
        cmd.spawn().map(|_| ()).map_err(|e| e.to_string())
    }

    #[cfg(target_os = "macos")]
    {
        // `open -R` reveals the file in Finder and selects it.
        let mut cmd = std::process::Command::new("open");
        if path.exists() {
            cmd.arg("-R").arg(path);
        } else if let Some(parent) = path.parent() {
            cmd.arg(parent);
        } else {
            cmd.arg(path);
        }
        cmd.spawn().map(|_| ()).map_err(|e| e.to_string())
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let target = if path.exists() {
            path
        } else {
            path.parent().unwrap_or(path)
        };
        let parent = target.parent().unwrap_or(target);

        // Try file managers that support selecting an item, then fall back to
        // simply opening the containing folder.
        let attempts: &[(&str, &[&str])] = if target.is_file() {
            &[
                ("nautilus", &["--select"]),
                ("dolphin", &["--select"]),
                ("thunar", &[]),
                ("nemo", &[]),
                ("caja", &[]),
            ]
        } else {
            &[("xdg-open", &[])]
        };

        for (program, flags) in attempts {
            let mut cmd = std::process::Command::new(program);
            for flag in *flags {
                cmd.arg(flag);
            }
            if target.is_file() {
                cmd.arg(target);
            } else {
                cmd.arg(parent);
            }
            if cmd.spawn().is_ok() {
                return Ok(());
            }
        }

        // Last resort: open the folder.
        std::process::Command::new("xdg-open")
            .arg(parent)
            .spawn()
            .map(|_| ())
            .map_err(|e| e.to_string())
    }
}

#[tauri::command]
fn open_file(path: String) -> Result<(), String> {
    let path = PathBuf::from(path);
    if !path.exists() {
        return Err("That file is no longer on disk".into());
    }
    open_path(&path)
}

#[tauri::command]
fn reveal_path(path: String) -> Result<(), String> {
    reveal(&PathBuf::from(path))
}

fn open_path(path: &Path) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        std::process::Command::new("cmd")
            .args(["/C", "start", ""])
            .arg(path)
            .spawn()
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .arg(path)
            .spawn()
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        std::process::Command::new("xdg-open")
            .arg(path)
            .spawn()
            .map(|_| ())
            .map_err(|e| e.to_string())
    }
}

/* ---------- GitHub releases / in-app update check ---------- */

/// Public repository that hosts the app releases and browser extensions.
const RELEASES_REPO: &str = "soleki/download-manager";

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct UpdateCheck {
    available: bool,
    current: String,
    latest: Option<String>,
    url: Option<String>,
    notes: Option<String>,
    /// Direct-download URL of the standalone exe asset, when the release
    /// carries one. The in-app installer uses this (from the GitHub API
    /// response, never from the frontend) to update without a browser.
    asset_url: Option<String>,
    asset_name: Option<String>,
    asset_size: Option<u64>,
}

#[derive(Clone, Debug, Deserialize)]
struct GithubAsset {
    name: String,
    #[serde(default)]
    browser_download_url: String,
    #[serde(default)]
    size: u64,
}

#[derive(Deserialize)]
struct GithubRelease {
    tag_name: String,
    html_url: String,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    assets: Vec<GithubAsset>,
}

/// The asset the in-app installer can swap in place: the raw standalone exe.
/// Zips are left to the browser download path.
fn pick_update_asset(assets: &[GithubAsset]) -> Option<&GithubAsset> {
    assets
        .iter()
        .find(|asset| asset.name.eq_ignore_ascii_case("download-manager.exe"))
        .filter(|asset| !asset.browser_download_url.is_empty())
}

fn version_parts(value: &str) -> Vec<u64> {
    let trimmed = value.trim().trim_start_matches(['v', 'V']);
    // Only the leading numeric version (`1.2.3`); a `-beta` suffix must not be
    // read as a fourth component.
    let prefix: String = trimmed
        .chars()
        .take_while(|ch| ch.is_ascii_digit() || *ch == '.')
        .collect();
    prefix
        .split('.')
        .filter(|part| !part.is_empty())
        .filter_map(|part| part.parse::<u64>().ok())
        .collect()
}

fn version_is_newer(latest: &str, current: &str) -> bool {
    let latest = version_parts(latest);
    let current = version_parts(current);
    for index in 0..latest.len().max(current.len()) {
        let next = latest.get(index).copied().unwrap_or(0);
        let now = current.get(index).copied().unwrap_or(0);
        if next != now {
            return next > now;
        }
    }
    false
}

async fn fetch_latest_release() -> Option<GithubRelease> {
    let current = env!("CARGO_PKG_VERSION");
    let client = reqwest::Client::builder()
        .user_agent(format!("DownloadManager/{current}"))
        .timeout(Duration::from_secs(15))
        .build()
        .ok()?;
    let endpoint = format!("https://api.github.com/repos/{RELEASES_REPO}/releases/latest");
    if let Ok(response) = client.get(endpoint).send().await {
        if response.status().is_success() {
            if let Ok(release) = response.json::<GithubRelease>().await {
                return Some(release);
            }
        }
    }

    // Fallback when the API is rate-limited (unauthenticated limits are
    // per-IP and shared connections exhaust them quickly): the web
    // `/releases/latest` URL redirects to the tag page, and the exe asset
    // URL follows a fixed pattern. A HEAD on the asset yields its size.
    let page = client
        .head(format!(
            "https://github.com/{RELEASES_REPO}/releases/latest"
        ))
        .send()
        .await
        .ok()?;
    if !page.status().is_success() {
        return None;
    }
    let page_url = page.url().clone();
    let tag = page_url
        .path_segments()
        .and_then(|mut segments| segments.next_back())
        .filter(|segment| !segment.is_empty() && *segment != "latest")?
        .to_string();
    let asset_url =
        format!("https://github.com/{RELEASES_REPO}/releases/download/{tag}/download-manager.exe");
    let size = client
        .head(&asset_url)
        .send()
        .await
        .ok()
        .and_then(|response| response.content_length())
        .unwrap_or(0);
    Some(GithubRelease {
        tag_name: tag,
        html_url: page_url.to_string(),
        body: None,
        assets: vec![GithubAsset {
            name: "download-manager.exe".to_string(),
            browser_download_url: asset_url,
            size,
        }],
    })
}

/// Ask GitHub for the newest published release. Failures are reported as "no
/// update" so a flaky connection never blocks the app or shows a scary dialog.
#[tauri::command]
async fn check_for_update() -> UpdateCheck {
    let current = env!("CARGO_PKG_VERSION").to_string();
    let mut result = UpdateCheck {
        available: false,
        current: current.clone(),
        latest: None,
        url: None,
        notes: None,
        asset_url: None,
        asset_name: None,
        asset_size: None,
    };
    let Some(release) = fetch_latest_release().await else {
        return result;
    };
    result.available = version_is_newer(&release.tag_name, &current);
    if let Some(asset) = pick_update_asset(&release.assets) {
        result.asset_url = Some(asset.browser_download_url.clone());
        result.asset_name = Some(asset.name.clone());
        result.asset_size = Some(asset.size);
    }
    result.latest = Some(release.tag_name);
    result.url = Some(release.html_url);
    result.notes = release.body.filter(|body| !body.trim().is_empty());
    result
}

#[derive(Clone, Serialize)]
struct UpdateProgress {
    received: u64,
    total: u64,
}

fn ps_quote(value: &Path) -> String {
    format!("'{}'", value.display().to_string().replace('\'', "''"))
}

/// PowerShell helper run after the app exits: wait for the old process,
/// replace the exe with the downloaded one, relaunch, and clean up. Windows
/// cannot overwrite a running executable, hence the indirection. The script
/// logs its result next to itself for diagnosis.
fn build_apply_update_script(
    target: &Path,
    source: &Path,
    pid: u32,
    relaunch_tray: bool,
    log: &Path,
) -> String {
    // Passing an empty -ArgumentList array is a parameter-validation error
    // in Windows PowerShell, so only pass the argument in tray mode; the
    // relaunch is guarded so cleanup always runs.
    let start_line = if relaunch_tray {
        "try { Start-Process -FilePath $target -ArgumentList '--tray' -WorkingDirectory (Split-Path $target) } catch {}\n"
    } else {
        "try { Start-Process -FilePath $target -WorkingDirectory (Split-Path $target) } catch {}\n"
    };
    format!(
        "$ErrorActionPreference = 'Stop'\n\
         $target = {target}\n\
         $source = {source}\n\
         $log = {log}\n\
         try {{\n\
         \x20 while (Get-Process -Id {pid} -ErrorAction SilentlyContinue) {{ Start-Sleep -Milliseconds 250 }}\n\
         \x20 Start-Sleep -Milliseconds 300\n\
         \x20 Copy-Item -LiteralPath $source -Destination $target -Force\n\
         \x20 \"OK\" | Out-File -Append $log\n\
         }} catch {{\n\
         \x20 \"FAILED: $_\" | Out-File -Append $log\n\
         }}\n\
         try {{ Remove-Item -LiteralPath $source -Force -ErrorAction SilentlyContinue }} catch {{}}\n\
         {start_line}\
         Start-Sleep -Seconds 2\n\
         try {{ Remove-Item -LiteralPath $PSCommandPath -Force -ErrorAction SilentlyContinue }} catch {{}}\n",
        target = ps_quote(target),
        source = ps_quote(source),
        log = ps_quote(log),
    )
}

/// Download the newest release's standalone exe and replace the running app.
///
/// The asset URL and version always come from the GitHub API response inside
/// this command — the frontend never supplies a URL to download or a path to
/// overwrite. On success the app exits and a helper script swaps the exe and
/// relaunches it, so the invoke promise normally never resolves.
#[tauri::command]
async fn download_and_install_update(app: AppHandle) -> Result<(), String> {
    #[cfg(not(windows))]
    {
        let _ = &app;
        return Err("In-app updates are only supported on Windows".into());
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;

        let current = env!("CARGO_PKG_VERSION").to_string();
        let release = fetch_latest_release()
            .await
            .ok_or_else(|| "Could not reach GitHub to check for updates".to_string())?;
        if !version_is_newer(&release.tag_name, &current) {
            return Err(format!("You already have the latest version ({current})"));
        }
        let latest = release.tag_name.clone();
        let asset = pick_update_asset(&release.assets)
            .ok_or_else(|| {
                "This release has no directly installable exe; use the release page instead"
                    .to_string()
            })?
            .clone();
        if !asset.browser_download_url.starts_with(&format!(
            "https://github.com/{RELEASES_REPO}/releases/download/"
        )) {
            return Err("Unexpected update download location; refusing to install".into());
        }

        let updates_dir = app
            .path()
            .app_data_dir()
            .map_err(|e| format!("Cannot resolve the app data folder: {e}"))?
            .join("updates");
        tokio::fs::create_dir_all(&updates_dir)
            .await
            .map_err(|e| format!("Cannot create {}: {e}", updates_dir.display()))?;
        let staged = updates_dir.join("download-manager.exe.new");
        let _ = tokio::fs::remove_file(&staged).await;

        let client = reqwest::Client::builder()
            .user_agent(format!("DownloadManager/{current}"))
            .build()
            .map_err(|e| e.to_string())?;
        let mut response = client
            .get(&asset.browser_download_url)
            .send()
            .await
            .map_err(|e| format!("Could not download the update: {e}"))?;
        if !response.status().is_success() {
            return Err(format!(
                "Could not download the update (HTTP {})",
                response.status()
            ));
        }
        let mut file = tokio::fs::File::create(&staged)
            .await
            .map_err(|e| format!("Cannot create {}: {e}", staged.display()))?;
        let mut received: u64 = 0;
        let mut last_emit: u64 = 0;
        loop {
            let chunk = match tokio::time::timeout(Duration::from_secs(45), response.chunk()).await
            {
                Ok(Ok(chunk)) => chunk,
                Ok(Err(error)) => {
                    let _ = tokio::fs::remove_file(&staged).await;
                    return Err(format!("Could not download the update: {error}"));
                }
                Err(_) => {
                    let _ = tokio::fs::remove_file(&staged).await;
                    return Err(
                        "The update download stalled. Check your connection and try again.".into(),
                    );
                }
            };
            let Some(chunk) = chunk else { break };
            file.write_all(&chunk)
                .await
                .map_err(|e| format!("Cannot write {}: {e}", staged.display()))?;
            received = received.saturating_add(chunk.len() as u64);
            if received - last_emit >= 512 * 1024 {
                last_emit = received;
                let _ = app.emit(
                    "update-download-progress",
                    UpdateProgress {
                        received,
                        total: asset.size,
                    },
                );
            }
        }
        file.flush()
            .await
            .map_err(|e| format!("Cannot finish {}: {e}", staged.display()))?;
        drop(file);

        if received < 10_000_000 || (asset.size > 0 && received != asset.size) {
            let _ = tokio::fs::remove_file(&staged).await;
            return Err("The update download was incomplete; nothing was installed".into());
        }
        let _ = app.emit(
            "update-download-progress",
            UpdateProgress {
                received,
                total: asset.size.max(received),
            },
        );

        let target = std::env::current_exe()
            .map_err(|e| format!("Cannot locate the app executable: {e}"))?;
        let script_path = updates_dir.join("apply-update.ps1");
        let script = build_apply_update_script(
            &target,
            &staged,
            std::process::id(),
            launched_hidden(),
            &updates_dir.join("update.log"),
        );
        tokio::fs::write(&script_path, script)
            .await
            .map_err(|e| format!("Cannot write {}: {e}", script_path.display()))?;

        let mut cmd = std::process::Command::new("powershell");
        cmd.creation_flags(CREATE_NO_WINDOW);
        cmd.args([
            "-NoProfile",
            "-ExecutionPolicy",
            "Bypass",
            "-WindowStyle",
            "Hidden",
            "-File",
        ])
        .arg(&script_path);
        cmd.spawn()
            .map_err(|e| format!("Could not start the update helper: {e}"))?;

        eprintln!("update: installing {latest}; restarting");
        app.exit(0);
        Ok(())
    }
}

#[tauri::command]
fn open_external_url(url: String) -> Result<(), String> {
    let trimmed = url.trim();
    if !(trimmed.starts_with("https://") || trimmed.starts_with("http://")) {
        return Err("Only http(s) links can be opened".into());
    }
    open_path(Path::new(trimmed))
}

#[tauri::command]
fn get_history(app: AppHandle) -> Vec<HistoryEntry> {
    let st = app.state::<AppState>();
    let entries = st.history.lock().unwrap_or_else(|e| e.into_inner());
    entries.clone()
}

#[tauri::command]
fn remove_history(app: AppHandle, id: String) -> Vec<HistoryEntry> {
    let entries = {
        let st = app.state::<AppState>();
        let mut entries = st.history.lock().unwrap_or_else(|e| e.into_inner());
        entries.retain(|entry| entry.id != id);
        history::save(&st.history_path, &entries);
        entries.clone()
    };
    let _ = app.emit("history-updated", ());
    entries
}

#[tauri::command]
fn clear_history(app: AppHandle) -> Vec<HistoryEntry> {
    {
        let st = app.state::<AppState>();
        let mut entries = st.history.lock().unwrap_or_else(|e| e.into_inner());
        entries.clear();
        history::save(&st.history_path, &entries);
    }
    let _ = app.emit("history-updated", ());
    Vec::new()
}

const BROWSER_CHROME_HEIGHT: f64 = 118.0;
const GOOGLE_SEARCH: &str = "https://www.google.com/search";

fn browser_home_url(app: &AppHandle) -> tauri::Url {
    current_browser_home(app)
        .and_then(|home| home.parse::<tauri::Url>().ok())
        .filter(is_browser_url)
        .unwrap_or_else(|| {
            "about:blank"
                .parse()
                .expect("about:blank is always a valid URL")
        })
}

fn is_browser_url(url: &tauri::Url) -> bool {
    matches!(url.scheme(), "http" | "https") || url.as_str() == "about:blank"
}

/// Validate the user's home page. An empty string means "blank new tab".
fn normalize_home_input(input: &str) -> Result<String, String> {
    let input = input.trim();
    if input.is_empty() || input.eq_ignore_ascii_case("about:blank") {
        return Ok(String::new());
    }

    let lower = input.to_ascii_lowercase();
    let candidate = if lower.starts_with("http://") || lower.starts_with("https://") {
        input.to_string()
    } else if lower.starts_with("localhost") || lower.starts_with("127.0.0.1") {
        format!("http://{input}")
    } else if input.contains("://") {
        return Err("Only http(s) home pages are allowed".into());
    } else {
        format!("https://{input}")
    };

    let url: tauri::Url = candidate
        .parse()
        .map_err(|_| "That home page is not valid".to_string())?;
    if !is_browser_url(&url) || url.as_str() == "about:blank" {
        return Err("Only http(s) home pages are allowed".into());
    }
    Ok(url.to_string())
}

/// Turn address-bar input into a URL, searching Google for plain text.
fn normalize_browser_url(app: &AppHandle, input: &str) -> Result<tauri::Url, String> {
    let input = input.trim();
    if input.is_empty() {
        return Ok(browser_home_url(app));
    }
    let lower = input.to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") {
        let url: tauri::Url = input.parse().map_err(|_| "That address is not valid")?;
        if !is_browser_url(&url) {
            return Err("Only http(s) addresses are allowed".into());
        }
        return Ok(url);
    }
    if lower.starts_with("localhost") || lower.starts_with("127.0.0.1") {
        return format!("http://{input}")
            .parse()
            .map_err(|_| "That address is not valid".to_string());
    }
    if lower.contains("://") {
        return Err("Only http(s) addresses are allowed".into());
    }
    if input.contains('.') && !input.contains(' ') {
        return format!("https://{input}")
            .parse()
            .map_err(|_| "That address is not valid".to_string());
    }

    let mut search: tauri::Url = GOOGLE_SEARCH.parse().expect("valid search URL");
    search.query_pairs_mut().append_pair("q", input);
    Ok(search)
}

/// Use a browser-suggested file name only when it looks like a real one.
fn plausible_filename(name: &str) -> bool {
    let name = name.trim();
    if name.is_empty() || name.to_ascii_lowercase().starts_with("unconfirmed") {
        return false;
    }
    Path::new(name)
        .extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| (1..=12).contains(&ext.len()))
        .unwrap_or(false)
}

fn category_for_url(url: &str, filename: Option<&str>) -> String {
    let name = filename
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_string)
        .or_else(|| {
            tauri::Url::parse(url)
                .ok()
                .and_then(|parsed| dm_engine::util::filename_from_url(&parsed))
        })
        .unwrap_or_else(|| display_name(url));
    let kind = if is_torrent(url) { "torrent" } else { "http" };
    history::category_for(&name, kind)
}

fn category_label(category: &str) -> String {
    match category {
        "video" => "Video",
        "audio" => "Audio",
        "image" => "Image",
        "document" => "Document",
        // IDM calls this class "Compressed"; keep the internal id as `archive`.
        "archive" => "Compressed",
        "program" => "Program",
        "torrent" => "Torrent",
        _ => "Other",
    }
    .to_string()
}

fn tab_label(id: &str) -> String {
    format!("browser-page-{id}")
}

fn tabs_view(app: &AppHandle) -> TabsView {
    let st = app.state::<AppState>();
    let browser = st.browser.lock().unwrap_or_else(|e| e.into_inner());
    TabsView {
        tabs: browser
            .tabs
            .iter()
            .map(|tab| TabView {
                id: tab.id.clone(),
                title: tab.title.clone(),
                url: tab.url.clone(),
            })
            .collect(),
        active: browser.active.clone(),
    }
}

fn emit_tabs(app: &AppHandle) {
    let view = tabs_view(app);
    if let Some(window) = app.get_window("browser") {
        let title = view
            .tabs
            .iter()
            .find(|tab| Some(&tab.id) == view.active.as_ref())
            .map(|tab| tab.title.trim())
            .filter(|title| !title.is_empty())
            .unwrap_or("Download Manager Browser");
        let _ = window.set_title(&format!("{title} — Download Manager"));
    }
    let _ = app.emit("browser-tabs", view);
}

fn update_tab_state(app: &AppHandle, id: &str, url: Option<String>, title: Option<String>) {
    {
        let st = app.state::<AppState>();
        let mut browser = st.browser.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(tab) = browser.tabs.iter_mut().find(|tab| tab.id == id) {
            if let Some(url) = url {
                tab.url = url;
            }
            if let Some(title) = title {
                tab.title = title;
            }
        }
    }
    emit_tabs(app);
}

fn active_tab_id(app: &AppHandle) -> Option<String> {
    let st = app.state::<AppState>();
    let browser = st.browser.lock().unwrap_or_else(|e| e.into_inner());
    browser.active.clone()
}

fn active_webview(app: &AppHandle) -> Result<tauri::Webview, String> {
    let id = active_tab_id(app).ok_or_else(|| "The browser is not open".to_string())?;
    app.get_webview(&tab_label(&id))
        .ok_or_else(|| "The browser is not open".to_string())
}

/// Route downloads started in the built-in browser into the confirmation queue.
fn handle_browser_download(app: &AppHandle, event: DownloadEvent<'_>) -> bool {
    match event {
        DownloadEvent::Requested { url, destination } => {
            if !matches!(url.scheme(), "http" | "https") {
                return true;
            }
            let url_str = url.to_string();
            // Ad pages fire fake downloads; never turn them into prompts.
            if adblock::is_blocked(&url_str) {
                return false;
            }
            let suggested = destination
                .file_name()
                .and_then(|name| name.to_str())
                .map(str::to_string)
                .filter(|name| plausible_filename(name))
                .filter(|name| {
                    // If the browser's name is just the URL slug, let the engine
                    // probe Content-Disposition (or infer an extension) instead.
                    dm_engine::util::filename_from_url(&url)
                        .map(|from_url| !from_url.eq_ignore_ascii_case(name))
                        .unwrap_or(true)
                });
            let app = app.clone();
            let download_dir = current_download_dir(&app).to_string_lossy().into_owned();
            tauri::async_runtime::spawn(async move {
                if is_telegram_link(&url_str) {
                    let _ = open_telegram_picker(app, url_str, Some(download_dir)).await;
                } else if is_mega_link(&url_str) {
                    let _ = open_mega_picker(app, url_str, Some(download_dir)).await;
                } else {
                    let _ = enqueue_pending(&app, url_str, suggested, None, "browser").await;
                }
            });
            // Cancel the webview's own download; the app takes over.
            false
        }
        _ => true,
    }
}

fn layout_browser(window: &Window) {
    let Ok(size) = window.inner_size() else {
        return;
    };
    let scale = window.scale_factor().unwrap_or(1.0);
    let bar = (BROWSER_CHROME_HEIGHT * scale).round() as u32;
    let app = window.app_handle();
    if let Some(chrome) = app.get_webview("browser-chrome") {
        let _ = chrome.set_position(PhysicalPosition::new(0, 0));
        let _ = chrome.set_size(PhysicalSize::new(size.width.max(1), bar.max(1)));
    }

    let (active, ids) = {
        let st = app.state::<AppState>();
        let browser = st.browser.lock().unwrap_or_else(|e| e.into_inner());
        (
            browser.active.clone(),
            browser
                .tabs
                .iter()
                .map(|tab| tab.id.clone())
                .collect::<Vec<_>>(),
        )
    };

    for id in ids {
        let Some(page) = app.get_webview(&tab_label(&id)) else {
            continue;
        };
        if Some(id.as_str()) == active.as_deref() {
            let _ = page.set_position(PhysicalPosition::new(0, bar as i32));
            let _ = page.set_size(PhysicalSize::new(
                size.width.max(1),
                size.height.saturating_sub(bar).max(1),
            ));
            let _ = page.show();
        } else {
            let _ = page.hide();
        }
    }
}

fn create_tab_webview(
    app: &AppHandle,
    window: &Window,
    id: &str,
    url: tauri::Url,
) -> Result<(), String> {
    let size = window.inner_size().map_err(|e| e.to_string())?;
    let scale = window.scale_factor().map_err(|e| e.to_string())?;
    let bar = (BROWSER_CHROME_HEIGHT * scale).round() as u32;
    let label = tab_label(id);
    let download_app = app.clone();
    let load_app = app.clone();
    let nav_app = app.clone();
    let load_id = id.to_string();
    let title_app = app.clone();
    let title_id = id.to_string();
    let overlay = video_overlay_script(app);

    window
        .add_child(
            WebviewBuilder::new(&label, WebviewUrl::External(url))
                .on_navigation(move |target| {
                    let text = target.to_string();
                    if adblock::is_blocked_document(&text) {
                        return false;
                    }
                    if is_telegram_link(&text) || is_mega_link(&text) {
                        let app = nav_app.clone();
                        tauri::async_runtime::spawn(async move {
                            let dir = current_download_dir(&app).to_string_lossy().into_owned();
                            if is_telegram_link(&text) {
                                let _ = open_telegram_picker(app, text, Some(dir)).await;
                            } else {
                                let _ = open_mega_picker(app, text, Some(dir)).await;
                            }
                        });
                        return false;
                    }
                    is_browser_url(target)
                })
                .on_download(move |_webview, event| handle_browser_download(&download_app, event))
                .on_page_load(move |webview, payload| {
                    let url = payload.url().to_string();
                    // The overlay script is idempotent, so evaluating it on both
                    // events covers early and late navigations.
                    let _ = webview.eval(&overlay);
                    match payload.event() {
                        PageLoadEvent::Started => {
                            update_tab_state(&load_app, &load_id, Some(url), None);
                            // Inject adblock CSS as early as possible
                            let _ = webview.eval(adblock::COSMETIC_SCRIPT);
                        }
                        PageLoadEvent::Finished => {
                            update_tab_state(&load_app, &load_id, Some(url), None);
                            // Re-inject in case it was stripped
                            let _ = webview.eval(adblock::COSMETIC_SCRIPT);
                        }
                    }
                })
                .on_document_title_changed(move |_webview, title| {
                    update_tab_state(&title_app, &title_id, None, Some(title));
                })
                .focused(false),
            PhysicalPosition::new(0, bar as i32),
            PhysicalSize::new(size.width.max(1), size.height.saturating_sub(bar).max(1)),
        )
        .map_err(|e| e.to_string())?;

    // Install network-level adblock filter. User-initiated popups become tabs;
    // unsolicited script popups are discarded by the engine.
    if let Some(webview) = app.get_webview(&label) {
        let popup_app = app.clone();
        adblock::install_with_popup(&webview, move |target| {
            let app = popup_app.clone();
            tauri::async_runtime::spawn(async move {
                let _ = browser_new_tab_inner(&app, Some(target)).await;
            });
        });
        install_video_bridge(app, &webview);
    }
    Ok(())
}

/// Receive messages from the injected video overlay. WebView2's message channel
/// is not reachable from normal page scripts across origins and needs no CORS.
#[cfg(windows)]
fn install_video_bridge(app: &AppHandle, webview: &tauri::Webview) {
    use webview2_com::{take_pwstr, WebMessageReceivedEventHandler};
    use windows::core::PWSTR;

    let bg_app = app.clone();
    let result = webview.with_webview(move |platform| {
        let controller = platform.controller();
        let core = match unsafe { controller.CoreWebView2() } {
            Ok(core) => core,
            Err(err) => {
                eprintln!("video overlay: cannot get WebView2 instance: {err}");
                return;
            }
        };

        let mut token = 0i64;
        let handler = WebMessageReceivedEventHandler::create(Box::new(move |_sender, args| {
            let Some(args) = args else {
                return Ok(());
            };
            let mut message = PWSTR::null();
            unsafe {
                let _ = args.TryGetWebMessageAsString(&mut message);
            }
            let message = take_pwstr(message);
            let Ok(value) = serde_json::from_str::<serde_json::Value>(&message) else {
                return Ok(());
            };
            if value.get("type").and_then(|value| value.as_str()) != Some("dm-download") {
                return Ok(());
            }
            let Some(url) = value.get("url").and_then(|value| value.as_str()) else {
                return Ok(());
            };
            let url = url.trim().to_string();
            if !(url.starts_with("http://") || url.starts_with("https://")) {
                return Ok(());
            }
            let app = bg_app.clone();
            tauri::async_runtime::spawn(async move {
                if is_telegram_link(&url) {
                    let dir = current_download_dir(&app).to_string_lossy().into_owned();
                    let _ = open_telegram_picker(app, url, Some(dir)).await;
                } else if is_mega_link(&url) {
                    let dir = current_download_dir(&app).to_string_lossy().into_owned();
                    let _ = open_mega_picker(app, url, Some(dir)).await;
                } else {
                    let _ = enqueue_pending(&app, url, None, None, "browser").await;
                }
            });
            Ok(())
        }));

        unsafe {
            if let Err(err) = core.add_WebMessageReceived(&handler, &mut token) {
                eprintln!("video overlay: cannot register message handler: {err}");
            }
        }
    });

    if let Err(err) = result {
        eprintln!("video overlay: cannot install bridge: {err}");
    }
}

#[cfg(not(windows))]
fn install_video_bridge(_app: &AppHandle, _webview: &tauri::Webview) {}

fn create_browser(app: &AppHandle, first: Option<tauri::Url>) -> Result<(), String> {
    if let Some(window) = app.get_window("browser") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
        return Ok(());
    }

    let window = WindowBuilder::new(app, "browser")
        .title("Download Manager Browser")
        .inner_size(1120.0, 780.0)
        .min_inner_size(720.0, 480.0)
        .center()
        .build()
        .map_err(|e| e.to_string())?;

    let size = window.inner_size().map_err(|e| e.to_string())?;
    let scale = window.scale_factor().map_err(|e| e.to_string())?;
    let bar = (BROWSER_CHROME_HEIGHT * scale).round() as u32;

    window
        .add_child(
            WebviewBuilder::new("browser-chrome", WebviewUrl::App("browser.html".into())),
            PhysicalPosition::new(0, 0),
            PhysicalSize::new(size.width.max(1), bar.max(1)),
        )
        .map_err(|e| e.to_string())?;

    // Install adblock on the trusted browser chrome as well
    if let Some(webview) = app.get_webview("browser-chrome") {
        adblock::install(&webview);
    }

    let resize_app = app.clone();
    window.on_window_event(move |event| match event {
        WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. } => {
            if let Some(window) = resize_app.get_window("browser") {
                layout_browser(&window);
            }
        }
        WindowEvent::Destroyed => {
            let st = resize_app.state::<AppState>();
            let mut browser = st.browser.lock().unwrap_or_else(|e| e.into_inner());
            browser.tabs.clear();
            browser.active = None;
        }
        _ => {}
    });

    let url = first.unwrap_or_else(|| browser_home_url(app));
    add_tab(app, Some(url))?;
    let _ = window.set_focus();
    Ok(())
}

fn add_tab(app: &AppHandle, target: Option<tauri::Url>) -> Result<String, String> {
    let window = app
        .get_window("browser")
        .ok_or_else(|| "The browser is not open".to_string())?;
    let url = target.unwrap_or_else(|| browser_home_url(app));
    let id = {
        let st = app.state::<AppState>();
        let mut browser = st.browser.lock().unwrap_or_else(|e| e.into_inner());
        browser.counter += 1;
        let id = browser.counter.to_string();
        browser.tabs.push(TabInfo {
            id: id.clone(),
            title: String::new(),
            url: url.to_string(),
        });
        browser.active = Some(id.clone());
        id
    };

    if let Err(err) = create_tab_webview(app, &window, &id, url) {
        let st = app.state::<AppState>();
        let mut browser = st.browser.lock().unwrap_or_else(|e| e.into_inner());
        browser.tabs.retain(|tab| tab.id != id);
        browser.active = browser.tabs.last().map(|tab| tab.id.clone());
        return Err(err);
    }

    layout_browser(&window);
    emit_tabs(app);
    Ok(id)
}

fn ensure_browser(app: &AppHandle) -> Result<(), String> {
    if let Some(window) = app.get_window("browser") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
        return Ok(());
    }
    create_browser(app, None)
}

async fn browser_new_tab_inner(app: &AppHandle, url: Option<String>) -> Result<TabsView, String> {
    let target = match url {
        Some(value) if !value.trim().is_empty() => Some(normalize_browser_url(app, &value)?),
        _ => None,
    };

    if app.get_window("browser").is_none() {
        create_browser(app, target)?;
    } else {
        add_tab(app, target)?;
    }
    Ok(tabs_view(app))
}

#[tauri::command]
async fn open_browser(app: AppHandle) -> Result<(), String> {
    ensure_browser(&app)
}

#[tauri::command]
async fn browser_tabs(app: AppHandle) -> TabsView {
    tabs_view(&app)
}

#[tauri::command]
async fn browser_new_tab(app: AppHandle, url: Option<String>) -> Result<TabsView, String> {
    browser_new_tab_inner(&app, url).await
}

#[tauri::command]
async fn browser_close_tab(app: AppHandle, id: String) -> Result<TabsView, String> {
    let remaining = {
        let st = app.state::<AppState>();
        let mut browser = st.browser.lock().unwrap_or_else(|e| e.into_inner());
        let Some(index) = browser.tabs.iter().position(|tab| tab.id == id) else {
            return Err("No such tab".to_string());
        };
        browser.tabs.remove(index);
        if browser.active.as_deref() == Some(id.as_str()) {
            browser.active = if browser.tabs.is_empty() {
                None
            } else {
                let next = index.min(browser.tabs.len() - 1);
                Some(browser.tabs[next].id.clone())
            };
        }
        browser.tabs.len()
    };

    if let Some(webview) = app.get_webview(&tab_label(&id)) {
        let _ = webview.close();
    }

    if remaining == 0 {
        if let Some(window) = app.get_window("browser") {
            let _ = window.close();
        }
        let empty = TabsView {
            tabs: Vec::new(),
            active: None,
        };
        let _ = app.emit("browser-tabs", empty.clone());
        return Ok(empty);
    }

    if let Some(window) = app.get_window("browser") {
        layout_browser(&window);
    }
    emit_tabs(&app);
    Ok(tabs_view(&app))
}

#[tauri::command]
async fn browser_switch_tab(app: AppHandle, id: String) -> Result<TabsView, String> {
    {
        let st = app.state::<AppState>();
        let mut browser = st.browser.lock().unwrap_or_else(|e| e.into_inner());
        if !browser.tabs.iter().any(|tab| tab.id == id) {
            return Err("No such tab".to_string());
        }
        browser.active = Some(id);
    }
    if let Some(window) = app.get_window("browser") {
        layout_browser(&window);
    }
    emit_tabs(&app);
    Ok(tabs_view(&app))
}

#[tauri::command]
async fn browser_navigate(app: AppHandle, url: String) -> Result<(), String> {
    let target = normalize_browser_url(&app, &url)?;
    let target_text = target.to_string();
    let download_dir = current_download_dir(&app).to_string_lossy().into_owned();
    if is_telegram_link(&target_text) {
        open_telegram_picker(app, target_text, Some(download_dir)).await?;
        return Ok(());
    }
    if is_mega_link(&target_text) {
        open_mega_picker(app, target_text, Some(download_dir)).await?;
        return Ok(());
    }
    active_webview(&app)?
        .navigate(target)
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn browser_back(app: AppHandle) -> Result<(), String> {
    active_webview(&app)?
        .eval("history.back()")
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn browser_forward(app: AppHandle) -> Result<(), String> {
    active_webview(&app)?
        .eval("history.forward()")
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn browser_reload(app: AppHandle) -> Result<(), String> {
    active_webview(&app)?.reload().map_err(|e| e.to_string())
}

#[tauri::command]
async fn browser_go_home(app: AppHandle) -> Result<(), String> {
    active_webview(&app)?
        .navigate(browser_home_url(&app))
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn set_browser_home(app: AppHandle, url: String) -> Result<Settings, String> {
    let normalized = normalize_home_input(&url)?;
    {
        let st = app.state::<AppState>();
        *st.browser_home.lock().unwrap_or_else(|e| e.into_inner()) = if normalized.is_empty() {
            None
        } else {
            Some(normalized)
        };
    }
    persist_settings(&app);
    Ok(settings_payload(&app))
}

/* ---------- IDM-style download confirmation ---------- */

fn pending_target(item: &PendingDownload) -> Option<PathBuf> {
    let name = item.filename.as_deref()?.trim();
    if name.is_empty() {
        None
    } else {
        Some(item.dest_dir.join(name))
    }
}

fn pending_view(app: &AppHandle) -> Option<PendingView> {
    let st = app.state::<AppState>();
    let queue = st.pending.lock().unwrap_or_else(|e| e.into_inner());
    let total = queue.len();
    let first = queue.front()?;
    let target_exists = pending_target(first)
        .map(|path| path.exists())
        .unwrap_or(false);
    let unique_name = first
        .filename
        .as_deref()
        .map(|name| {
            dm_engine::util::unique_path(&first.dest_dir, name)
                .file_name()
                .and_then(|value| value.to_str())
                .unwrap_or(name)
                .to_string()
        })
        .unwrap_or_default();
    Some(PendingView {
        id: first.id.clone(),
        url: first.url.clone(),
        filename: first.filename.clone().unwrap_or_default(),
        category: first.category.clone(),
        category_label: category_label(&first.category),
        dest_dir: first.dest_dir.to_string_lossy().into_owned(),
        source: first.source.clone(),
        index: 1,
        total,
        video: first.video,
        formats: first.formats.clone(),
        job_id: first.job_id.clone(),
        state: first.state.clone(),
        size: first.size,
        downloaded: first.downloaded,
        speed_bps: first.speed_bps,
        eta_secs: first.eta_secs,
        path: first.path.clone(),
        error: first.error.clone(),
        warning: first.warning.clone(),
        target_exists,
        unique_name,
    })
}

fn pending_by_id(app: &AppHandle, id: &str) -> Option<PendingDownload> {
    let st = app.state::<AppState>();
    let queue = st.pending.lock().unwrap_or_else(|e| e.into_inner());
    queue.iter().find(|item| item.id == id).cloned()
}

fn update_pending<F: FnOnce(&mut PendingDownload)>(app: &AppHandle, id: &str, edit: F) {
    let changed = {
        let st = app.state::<AppState>();
        let mut queue = st.pending.lock().unwrap_or_else(|e| e.into_inner());
        match queue.iter_mut().find(|item| item.id == id) {
            Some(item) => {
                edit(item);
                true
            }
            None => false,
        }
    };
    if changed {
        if let Some(view) = pending_view(app) {
            let _ = app.emit("pending-update", view);
        }
    }
}

/// Queue a download and show the IDM-style dialog. Direct files start as soon
/// as their real name and size are known; video pages wait for a quality pick.
async fn enqueue_pending(
    app: &AppHandle,
    url: String,
    filename: Option<String>,
    connections: Option<usize>,
    source: &str,
) -> Result<PendingView, String> {
    let url = url.trim().to_string();
    if url.is_empty() {
        return Err("Enter a URL or magnet link".into());
    }
    let lower = url.to_ascii_lowercase();
    if !(lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower.starts_with("magnet:"))
    {
        return Err("Only http(s) URLs and magnet links are supported".into());
    }
    if lower.starts_with("http") && adblock::is_blocked(&url) {
        return Err("Blocked by the ad and tracker filter".into());
    }

    let resolved_url = url.clone();

    // Ad pages often fire several Download requests in quick succession. Do
    // not queue the same URL more than once; focus the existing prompt instead.
    {
        let st = app.state::<AppState>();
        let queue = st.pending.lock().unwrap_or_else(|e| e.into_inner());
        if queue.iter().any(|item| item.url == resolved_url) {
            drop(queue);
            show_prompt(app);
            return pending_view(app).ok_or_else(|| "Could not queue the download".to_string());
        }
    }

    let video = is_video_page_url(&resolved_url);
    let mut filename = filename
        .as_deref()
        .map(dm_engine::util::sanitize_filename)
        .filter(|name| !name.is_empty() && name != "download");
    if filename.is_none() && !video {
        filename = tauri::Url::parse(&resolved_url)
            .ok()
            .and_then(|parsed| dm_engine::util::filename_from_url(&parsed))
            .filter(|name| {
                Path::new(name)
                    .extension()
                    .and_then(|ext| ext.to_str())
                    .map(|ext| (1..=12).contains(&ext.len()))
                    .unwrap_or(false)
            });
    }
    if video {
        // The real title arrives from yt-dlp a moment later.
        filename = None;
    }
    let category = if video {
        "video".to_string()
    } else {
        category_for_url(&resolved_url, filename.as_deref())
    };
    let id = {
        let st = app.state::<AppState>();
        st.pending_seq.fetch_add(1, Ordering::SeqCst).to_string()
    };

    {
        let st = app.state::<AppState>();
        let mut queue = st.pending.lock().unwrap_or_else(|e| e.into_inner());
        queue.push_back(PendingDownload {
            id: id.clone(),
            url: resolved_url,
            filename,
            connections,
            source: source.to_string(),
            dest_dir: current_download_dir(app),
            category,
            video,
            formats: Vec::new(),
            job_id: None,
            state: "queued".to_string(),
            size: None,
            downloaded: 0,
            speed_bps: 0.0,
            eta_secs: None,
            path: None,
            error: None,
            warning: None,
            allow_duplicate: false,
            prepared: false,
        });
    }

    let view = pending_view(app).ok_or_else(|| "Could not queue the download".to_string())?;
    show_prompt(app);
    maybe_prepare_front(app);
    Ok(view)
}

/// Resolve the front item's name/size/qualities, then either start it or show
/// the quality/duplicate choice.
fn maybe_prepare_front(app: &AppHandle) {
    let id = {
        let st = app.state::<AppState>();
        let mut queue = st.pending.lock().unwrap_or_else(|e| e.into_inner());
        match queue.front_mut() {
            Some(item) if !item.prepared && item.state == "queued" => {
                item.prepared = true;
                item.state = "preparing".to_string();
                Some(item.id.clone())
            }
            _ => None,
        }
    };
    let Some(id) = id else {
        return;
    };
    if let Some(view) = pending_view(app) {
        let _ = app.emit("pending-update", view);
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        prepare_pending(app, id).await;
    });
}

async fn prepare_pending(app: AppHandle, id: String) {
    let Some(item) = pending_by_id(&app, &id) else {
        return;
    };

    if item.video {
        match resolve_video_info(&app, &item.url).await {
            Ok(info) => {
                let ext = info
                    .formats
                    .iter()
                    .find(|format| !format.audio_only)
                    .map(|format| format.ext.clone())
                    .unwrap_or_else(|| "mp4".into());
                let marker = info
                    .id
                    .as_deref()
                    .map(|value| format!(" [{value}]"))
                    .unwrap_or_default();
                let name =
                    dm_engine::util::sanitize_filename(&format!("{}{marker}.{ext}", info.title));
                let size = info.size;
                let has_target = item.dest_dir.join(&name).exists();
                update_pending(&app, &id, |pending| {
                    pending.filename = Some(name);
                    pending.size = size;
                    pending.formats = info.formats;
                    pending.warning = info.warning;
                    pending.state = if has_target {
                        "duplicate".to_string()
                    } else {
                        "ready".to_string()
                    };
                    pending.error = None;
                });
            }
            Err(err) => update_pending(&app, &id, |pending| {
                pending.state = "error".to_string();
                pending.error = Some(err);
            }),
        }
        return;
    }

    let engine = {
        let st = app.state::<AppState>();
        st.engine.clone()
    };
    let probe = tokio::time::timeout(
        Duration::from_secs(25),
        dm_engine::probe::probe(&engine.client, &item.url),
    )
    .await;
    match probe {
        Ok(Ok(info)) => {
            let html = info
                .content_type
                .as_deref()
                .map(|value| value.to_ascii_lowercase().starts_with("text/html"))
                .unwrap_or(false);
            let named_html = |name: &str| {
                let lower = name.to_ascii_lowercase();
                lower.ends_with(".html") || lower.ends_with(".htm") || lower.ends_with(".xhtml")
            };
            let mut name = info
                .filename
                .clone()
                .or_else(|| item.filename.clone())
                .or_else(|| dm_engine::util::filename_from_url(&info.url))
                .unwrap_or_else(|| display_name(&item.url));
            if html && !named_html(&name) {
                update_pending(&app, &id, |pending| {
                    pending.state = "error".to_string();
                    pending.error = Some(
                        "The server returned a web page (HTML), not a downloadable file".into(),
                    );
                });
                return;
            }
            if Path::new(&name).extension().is_none() {
                if let Some(ext) =
                    dm_engine::util::extension_for_content_type(info.content_type.as_deref())
                {
                    name = format!("{name}.{ext}");
                }
            }
            let category = category_for_url(&item.url, Some(&name));
            let size = info.total;
            let has_target = item.dest_dir.join(&name).exists();
            update_pending(&app, &id, |pending| {
                pending.filename = Some(name);
                pending.category = category;
                pending.size = size;
                pending.error = None;
                pending.state = if has_target && !pending.allow_duplicate {
                    "duplicate".to_string()
                } else {
                    "ready".to_string()
                };
            });
            if let Some(current) = pending_by_id(&app, &id) {
                if current.state == "ready" {
                    start_pending_job(&app, &id, None, false).await;
                }
            }
        }
        Ok(Err(_)) | Err(_) => {
            // A failed probe is not fatal: many servers reject ranged requests
            // or need a normal GET. Start the real transfer with the best name
            // we have and let the engine report any real error.
            let name = item
                .filename
                .clone()
                .or_else(|| {
                    tauri::Url::parse(&item.url)
                        .ok()
                        .and_then(|parsed| dm_engine::util::filename_from_url(&parsed))
                })
                .unwrap_or_else(|| display_name(&item.url));
            let category = category_for_url(&item.url, Some(&name));
            let has_target = item.dest_dir.join(&name).exists();
            update_pending(&app, &id, |pending| {
                pending.filename = Some(name);
                pending.category = category;
                pending.error = None;
                pending.state = if has_target && !pending.allow_duplicate {
                    "duplicate".to_string()
                } else {
                    "ready".to_string()
                };
            });
            if let Some(current) = pending_by_id(&app, &id) {
                if current.state == "ready" {
                    start_pending_job(&app, &id, None, false).await;
                }
            }
        }
    }
}

async fn start_pending_job(app: &AppHandle, id: &str, format: Option<String>, audio_only: bool) {
    let Some(mut item) = pending_by_id(app, id) else {
        return;
    };
    if item.job_id.is_some() {
        return;
    }

    // A duplicate name is resolved to `name (1).ext` before the transfer
    // starts, so both the engine and the dialog agree on the final file.
    if let Some(name) = item.filename.clone() {
        if item.dest_dir.join(&name).exists() {
            let unique = dm_engine::util::unique_path(&item.dest_dir, &name);
            if let Some(unique_name) = unique.file_name().and_then(|value| value.to_str()) {
                let unique_name = unique_name.to_string();
                if unique_name != name {
                    update_pending(app, id, |pending| {
                        pending.filename = Some(unique_name.clone());
                    });
                    item.filename = Some(unique_name);
                }
            }
        }
    }

    update_pending(app, id, |pending| {
        pending.state = "downloading".to_string();
        pending.error = None;
    });
    let expected_size = format
        .as_deref()
        .and_then(|selected| item.formats.iter().find(|entry| entry.id == selected))
        .and_then(|entry| entry.size)
        .filter(|_| item.video);
    let result = start_download(
        app,
        DownloadSpec {
            url: item.url.clone(),
            connections: item.connections,
            filename: item.filename.clone(),
            source: item.source.clone(),
            dest_dir: Some(item.dest_dir.clone()),
            category: Some(item.category.clone()),
            yt_format: format,
            audio_only,
            expected_size,
        },
    )
    .await;
    match result {
        Ok(view) => {
            let job_id = view.id.clone();
            // If the dialog was dismissed while the job was being created,
            // undo it instead of leaving an orphan transfer running.
            if pending_by_id(app, id).is_none() {
                let app = app.clone();
                let job_id = job_id.clone();
                tauri::async_runtime::spawn(async move {
                    let _ = remove_job(app, job_id, Some(true)).await;
                });
                return;
            }
            update_pending(app, id, |pending| {
                pending.job_id = Some(job_id.clone());
                pending.state = "downloading".to_string();
            });
            watch_pending_job(app.clone(), id.to_string(), job_id);
        }
        Err(err) => update_pending(app, id, |pending| {
            pending.state = "error".to_string();
            pending.error = Some(err);
        }),
    }
}

/// Mirror a running job's state into its pending row so the dialog can show
/// live progress and finish on its own.
fn watch_pending_job(app: AppHandle, pending_id: String, job_id: String) {
    tauri::async_runtime::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_millis(450)).await;
            let state = {
                let st = app.state::<AppState>();
                let jobs = st.jobs.lock().unwrap_or_else(|e| e.into_inner());
                jobs.get(&job_id).map(|record| {
                    (
                        record.view.state.clone(),
                        record.view.error.clone(),
                        record.view.name.clone(),
                        record.view.total,
                        record.view.downloaded,
                        record.view.speed_bps,
                        record.view.eta_secs,
                        record.view.path.clone(),
                    )
                })
            };
            let Some((state, error, name, total, downloaded, speed, eta, path)) = state else {
                break;
            };
            update_pending(&app, &pending_id, |pending| {
                pending.state = state.clone();
                pending.error = error.clone();
                pending.downloaded = downloaded;
                pending.speed_bps = speed;
                pending.eta_secs = eta;
                if path.is_some() {
                    pending.path = path.clone();
                }
                // Only adopt the worker's name once it has finished; mid-flight
                // it may be a bare title without the chosen format/extension.
                if state == "completed" && !name.is_empty() && !name.starts_with("watch") {
                    pending.filename = Some(name);
                }
                if total > 0 {
                    pending.size = Some(total);
                } else if downloaded > 0 {
                    pending.size = Some(downloaded);
                }
            });
            if matches!(state.as_str(), "completed" | "error" | "paused") {
                break;
            }
            if pending_by_id(&app, &pending_id).is_none() {
                break;
            }
        }
    });
}

fn show_prompt(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        if let Err(err) = ensure_prompt_window(&app) {
            eprintln!("prompt: {err}");
            return;
        }
        if let Some(window) = app.get_webview_window("download-prompt") {
            let _ = window.show();
            let _ = window.unminimize();
            let _ = window.set_focus();
        }
        if let Some(view) = pending_view(&app) {
            let _ = app.emit("pending-update", view);
        }
    });
}

fn ensure_prompt_window(app: &AppHandle) -> Result<(), String> {
    if app.get_webview_window("download-prompt").is_some() {
        return Ok(());
    }

    let window = WebviewWindowBuilder::new(
        app,
        "download-prompt",
        WebviewUrl::App("prompt.html".into()),
    )
    .title("Download")
    .inner_size(604.0, 648.0)
    .resizable(false)
    .minimizable(false)
    .maximizable(false)
    .always_on_top(true)
    .center()
    .focused(true)
    .build()
    .map_err(|e| e.to_string())?;

    let hide_window = window.clone();
    window.on_window_event(move |event| {
        if let WindowEvent::CloseRequested { api, .. } = event {
            // Closing the dialog only hides it. A transfer keeps running and
            // can be reopened from the main window; the Cancel button is the
            // only thing that stops a download.
            api.prevent_close();
            let _ = hide_window.hide();
        }
    });
    Ok(())
}

/// Show the next pending item and prepare it, or hide the dialog when the
/// queue is empty.
fn advance_pending(app: &AppHandle) -> Option<PendingView> {
    let view = pending_view(app);
    let _ = app.emit("pending-update", view.clone());
    if let Some(window) = app.get_webview_window("download-prompt") {
        match &view {
            Some(_) => {
                let _ = window.show();
                let _ = window.set_focus();
            }
            None => {
                let _ = window.hide();
            }
        }
    }
    maybe_prepare_front(app);
    view
}

fn cancel_pending_internal(app: &AppHandle, id: Option<&str>) -> Option<PendingView> {
    let removed = {
        let st = app.state::<AppState>();
        let mut queue = st.pending.lock().unwrap_or_else(|e| e.into_inner());
        match id {
            Some(id) => queue
                .iter()
                .position(|item| item.id == id)
                .and_then(|index| queue.remove(index)),
            None => queue.pop_front(),
        }
    };

    if let Some(item) = removed {
        if let Some(job_id) = item.job_id {
            // Stop the transfer but keep the row (and its partial file) in the
            // main window. Deleting is an explicit action there.
            let cancel = {
                let st = app.state::<AppState>();
                let jobs = st.jobs.lock().unwrap_or_else(|e| e.into_inner());
                jobs.get(&job_id).and_then(|rec| rec.cancel.clone())
            };
            if let Some(token) = cancel {
                token.cancel();
            }
            update_job(app, &job_id, |rec| {
                if rec.view.state != "completed" {
                    rec.view.state = "paused".into();
                    rec.view.speed_bps = 0.0;
                    rec.view.eta_secs = None;
                    rec.view.error = None;
                }
            });
        }
    }

    advance_pending(app)
}

#[tauri::command]
fn get_pending(app: AppHandle) -> Option<PendingView> {
    pending_view(&app)
}

#[tauri::command]
fn hide_download_prompt(app: AppHandle) {
    if let Some(window) = app.get_webview_window("download-prompt") {
        let _ = window.hide();
    }
}

#[tauri::command]
fn show_download_prompt(app: AppHandle) -> Option<PendingView> {
    show_prompt(&app);
    pending_view(&app)
}

#[tauri::command]
async fn get_video_formats(app: AppHandle, url: String) -> Result<VideoInfoView, String> {
    resolve_video_info(&app, &url).await
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ConfirmPendingRequest {
    id: String,
    #[serde(default)]
    dest_dir: Option<String>,
    #[serde(default)]
    filename: Option<String>,
    #[serde(default)]
    category: Option<String>,
    #[serde(default)]
    format: Option<String>,
    #[serde(default)]
    audio_only: Option<bool>,
    #[serde(default)]
    allow_duplicate: Option<bool>,
}

#[tauri::command]
async fn confirm_pending(
    app: AppHandle,
    request: ConfirmPendingRequest,
) -> Result<Option<PendingView>, String> {
    let ConfirmPendingRequest {
        id,
        dest_dir,
        filename,
        category,
        format,
        audio_only,
        allow_duplicate,
    } = request;
    let pending =
        pending_by_id(&app, &id).ok_or_else(|| "This download is no longer waiting".to_string())?;

    let dir = dest_dir
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| pending.dest_dir.clone());
    std::fs::create_dir_all(&dir).map_err(|e| format!("Cannot create that folder: {e}"))?;
    let probe = dir.join(format!(".dm-write-test-{}", std::process::id()));
    std::fs::write(&probe, b"").map_err(|e| format!("That folder is not writable: {e}"))?;
    let _ = std::fs::remove_file(&probe);

    let edited = filename
        .as_deref()
        .map(dm_engine::util::sanitize_filename)
        .filter(|name| !name.is_empty() && name != "download");
    let final_name = edited.or_else(|| pending.filename.clone());
    let category = category
        .and_then(|value| normalize_category(&value))
        .or_else(|| Some(pending.category.clone()));
    let target_exists = final_name
        .as_deref()
        .map(|name| dir.join(name).exists())
        .unwrap_or(false);
    let allow = allow_duplicate.unwrap_or(false) || pending.allow_duplicate;

    if target_exists && !allow {
        update_pending(&app, &id, |item| {
            item.dest_dir = dir;
            item.filename = final_name;
            if let Some(category) = category {
                item.category = category;
            }
            item.state = "duplicate".to_string();
            item.error = None;
            item.allow_duplicate = false;
        });
        return Ok(pending_view(&app));
    }

    update_pending(&app, &id, |item| {
        item.dest_dir = dir;
        item.filename = final_name;
        if let Some(category) = category {
            item.category = category;
        }
        item.allow_duplicate = true;
        item.state = "downloading".to_string();
        item.error = None;
    });
    start_pending_job(&app, &id, format, audio_only.unwrap_or(false)).await;
    Ok(pending_view(&app))
}

/// Dismiss a finished prompt and move on to the next queued download.
#[tauri::command]
fn complete_pending(app: AppHandle, id: String) -> Option<PendingView> {
    {
        let st = app.state::<AppState>();
        let mut queue = st.pending.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(index) = queue.iter().position(|item| item.id == id) {
            queue.remove(index);
        }
    }
    advance_pending(&app)
}

#[tauri::command]
fn cancel_pending(app: AppHandle, id: Option<String>) -> Option<PendingView> {
    let target = id.or_else(|| pending_view(&app).map(|view| view.id));
    cancel_pending_internal(&app, target.as_deref())
}

async fn bridge_health() -> &'static str {
    "ok"
}

/// Only browser extensions, `null` (sandboxed pages), and local tools may call
/// the mutating bridge endpoints. A missing Origin means a direct local caller.
fn origin_allowed(headers: &HeaderMap) -> bool {
    match headers.get("origin").and_then(|v| v.to_str().ok()) {
        None => true,
        Some(origin) => {
            origin == "null"
                || origin.contains("extension://")
                || origin.starts_with("http://localhost")
                || origin.starts_with("http://127.0.0.1")
        }
    }
}

fn forbidden() -> AxumResponse {
    (
        StatusCode::FORBIDDEN,
        Json(serde_json::json!({ "error": "forbidden origin" })),
    )
        .into_response()
}

/// The built-in browser's injected overlay cannot use an extension origin.
/// It authenticates with a per-launch token instead.
fn token_allowed(headers: &HeaderMap, app: &AppHandle) -> bool {
    let Some(token) = headers
        .get("x-dm-token")
        .and_then(|value| value.to_str().ok())
    else {
        return false;
    };
    let st = app.state::<AppState>();
    token == st.bridge_token
}

async fn bridge_add(
    AxumState(app): AxumState<AppHandle>,
    headers: HeaderMap,
    Json(req): Json<AddRequest>,
) -> AxumResponse {
    if !origin_allowed(&headers) && !token_allowed(&headers, &app) {
        return forbidden();
    }

    if is_telegram_link(&req.url) || is_mega_link(&req.url) {
        let download_dir = current_download_dir(&app).to_string_lossy().into_owned();
        let picker = if is_telegram_link(&req.url) {
            open_telegram_picker(app.clone(), req.url, Some(download_dir))
                .await
                .map(|_| "telegram")
        } else {
            open_mega_picker(app.clone(), req.url, Some(download_dir))
                .await
                .map(|_| "mega")
        };
        return match picker {
            Ok(name) => (
                StatusCode::OK,
                Json(serde_json::json!({ "queued": false, "picker": name })),
            )
                .into_response(),
            Err(err) => (
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!({ "error": err })),
            )
                .into_response(),
        };
    }

    match enqueue_pending(&app, req.url, req.filename, req.connections, "extension").await {
        Ok(view) => (StatusCode::OK, Json(view)).into_response(),
        Err(err) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": err })),
        )
            .into_response(),
    }
}

/// Development-only hook so the embedded browser can be smoke-tested without
/// driving the UI by hand. Compiled out of release builds.
#[cfg(debug_assertions)]
#[derive(Deserialize)]
struct BrowserOpenRequest {
    url: Option<String>,
}

#[cfg(debug_assertions)]
async fn bridge_open_browser(
    AxumState(app): AxumState<AppHandle>,
    headers: HeaderMap,
    Json(req): Json<BrowserOpenRequest>,
) -> AxumResponse {
    if !origin_allowed(&headers) {
        return forbidden();
    }

    let result = match req.url {
        Some(url) => browser_new_tab_inner(&app, Some(url)).await.map(|_| ()),
        None => ensure_browser(&app),
    };
    if let Err(err) = result {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "error": err.to_string() })),
        )
            .into_response();
    }
    (StatusCode::OK, Json(serde_json::json!({ "ok": true }))).into_response()
}

/// Development-only inspection of the pending-download queue.
#[cfg(debug_assertions)]
async fn bridge_pending(AxumState(app): AxumState<AppHandle>, headers: HeaderMap) -> AxumResponse {
    if !origin_allowed(&headers) {
        return forbidden();
    }
    (StatusCode::OK, Json(pending_view(&app))).into_response()
}

/// Development-only inspection of browser tabs.
#[cfg(debug_assertions)]
async fn bridge_tabs(AxumState(app): AxumState<AppHandle>, headers: HeaderMap) -> AxumResponse {
    if !origin_allowed(&headers) {
        return forbidden();
    }
    (StatusCode::OK, Json(tabs_view(&app))).into_response()
}

/// Read-only snapshot of the queue, handy for debugging and future UI work.
async fn bridge_jobs(AxumState(app): AxumState<AppHandle>, headers: HeaderMap) -> AxumResponse {
    if !origin_allowed(&headers) {
        return forbidden();
    }
    (StatusCode::OK, Json(jobs_snapshot(&app))).into_response()
}

fn spawn_bridge(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        let cors = CorsLayer::new()
            .allow_origin(Any)
            .allow_methods(Any)
            .allow_headers(Any);
        let router = Router::new()
            .route("/health", get(bridge_health))
            .route("/jobs", get(bridge_jobs))
            .route("/add", post(bridge_add));
        #[cfg(debug_assertions)]
        let router = router
            .route("/browser", post(bridge_open_browser))
            .route("/pending", get(bridge_pending))
            .route("/tabs", get(bridge_tabs));
        let router = router.layer(cors).with_state(app);

        // Try to bind with SO_REUSEADDR to handle TIME_WAIT from previous runs
        let listener = match tokio::net::TcpListener::bind(("127.0.0.1", BRIDGE_PORT)).await {
            Ok(listener) => listener,
            Err(err) => {
                eprintln!("bridge: cannot bind 127.0.0.1:{BRIDGE_PORT}: {err}");
                // Wait briefly and retry once in case it's a stale socket
                tokio::time::sleep(std::time::Duration::from_millis(500)).await;
                match tokio::net::TcpListener::bind(("127.0.0.1", BRIDGE_PORT)).await {
                    Ok(listener) => listener,
                    Err(err) => {
                        eprintln!("bridge: retry failed: {err}");
                        return;
                    }
                }
            }
        };
        if let Err(err) = axum::serve(listener, router).await {
            eprintln!("bridge stopped: {err}");
        }
    });
}

/// Get Telegram media files from a URL
#[tauri::command]
async fn get_telegram_media(app: AppHandle, url: String) -> Result<Vec<TelegramMediaFile>, String> {
    let st = app.state::<AppState>();
    let downloader = st
        .telegram_downloader
        .get_or_try_init(|| async {
            TelegramDownloader::new_with_namespace(current_telegram_namespace(&app))
                .map_err(|e| e.to_string())
        })
        .await?;
    downloader
        .extract_media_from_url(&url)
        .await
        .map_err(|e| e.to_string())
}

/// Start selected Telegram files and return immediately. The picker window can
/// close while the main window keeps tracking the batch as a normal job.
#[tauri::command]
async fn download_telegram_files(
    app: AppHandle,
    files: Vec<TelegramMediaFile>,
    dest_dir: String,
    url: Option<String>,
) -> Result<Vec<String>, String> {
    let selected: Vec<TelegramMediaFile> = files.into_iter().filter(|file| file.selected).collect();
    if selected.is_empty() {
        return Err("Select at least one file to download.".into());
    }

    let dest = PathBuf::from(&dest_dir);
    std::fs::create_dir_all(&dest)
        .map_err(|e| format!("Failed to create {}: {e}", dest.display()))?;

    let origin = url.unwrap_or_else(|| "telegram".into());
    let namespace = current_telegram_namespace(&app);
    let total: u64 = selected
        .iter()
        .map(|file| file.file_size.max(0) as u64)
        .sum();
    let first_name = selected
        .first()
        .map(|file| file.file_name.clone())
        .unwrap_or_else(|| "Telegram download".into());
    let name = if selected.len() > 1 {
        format!("{first_name} +{} more", selected.len() - 1)
    } else {
        first_name
    };

    let job_id = register_service_job(
        &app,
        origin.clone(),
        name,
        "telegram",
        "telegram",
        &dest,
        total,
    );

    let expected: Vec<String> = selected.iter().map(|file| file.file_name.clone()).collect();
    let pid_handle = Arc::new(AtomicU32::new(0));
    start_service_progress(
        app.clone(),
        job_id.clone(),
        dest.clone(),
        expected,
        true,
        Some(pid_handle.clone()),
    );

    // Clear the request so a picker opened later does not replay this batch.
    {
        let st = app.state::<AppState>();
        *st.pending_telegram_picker
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = None;
    }

    let downloader_cell = {
        let st = app.state::<AppState>();
        st.telegram_downloader.clone()
    };
    let bg_app = app.clone();
    let bg_id = job_id.clone();
    tauri::async_runtime::spawn(async move {
        let on_spawn: PidCallback = Arc::new(move |pid| {
            pid_handle.store(pid, Ordering::Relaxed);
        });
        let result = async {
            let downloader = downloader_cell
                .get_or_try_init(|| async {
                    TelegramDownloader::new_with_namespace(namespace.clone())
                        .map_err(|e| e.to_string())
                })
                .await?;
            let options = TelegramDownloadOptions {
                output_dir: dest.clone(),
                selected_files: selected.iter().map(|file| file.id).collect(),
                max_concurrent: 4,
            };
            downloader
                .download_files(selected, options, Some(on_spawn))
                .await
                .map_err(|e| e.to_string())
        }
        .await;

        match result {
            Ok(downloaded) => {
                let mut paths = Vec::new();
                for file in &downloaded {
                    if let Some(local) = &file.local_path {
                        record_direct_download(&bg_app, local, &origin, "telegram");
                        paths.push(local.clone());
                    }
                }
                if paths.is_empty() {
                    fail_service_job(
                        &bg_app,
                        &bg_id,
                        "Telegram did not report a downloaded file.",
                    );
                } else {
                    complete_service_job(&bg_app, &bg_id, &paths);
                }
            }
            Err(error) => fail_service_job(&bg_app, &bg_id, &error),
        }
    });

    Ok(vec![job_id])
}

/// Open the Telegram file picker dialog
#[tauri::command]
async fn open_telegram_picker(
    app: AppHandle,
    url: String,
    download_dir: Option<String>,
) -> Result<(), String> {
    let request = PickerRequest {
        url,
        download_dir: download_dir.unwrap_or_default(),
    };
    {
        let st = app.state::<AppState>();
        *st.pending_telegram_picker
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(request.clone());
    }

    if let Some(window) = app.get_webview_window("telegram-picker") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
        let _ = window.emit("telegram-picker-open", request);
        return Ok(());
    }

    let window = WebviewWindowBuilder::new(
        &app,
        "telegram-picker",
        WebviewUrl::App("telegram-picker.html".into()),
    )
    .title("Telegram Media")
    .inner_size(720.0, 600.0)
    .resizable(true)
    .center()
    .build()
    .map_err(|e| e.to_string())?;

    let _ = window.show();
    let _ = window.set_focus();
    Ok(())
}

/// Get Telegram authentication status by asking tdln for its account list.
#[tauri::command]
async fn get_telegram_auth_status(app: AppHandle) -> Result<TelegramAuthState, String> {
    let st = app.state::<AppState>();
    let downloader = st
        .telegram_downloader
        .get_or_try_init(|| async {
            TelegramDownloader::new_with_namespace(current_telegram_namespace(&app))
                .map_err(|e| e.to_string())
        })
        .await?;
    let namespace = current_telegram_namespace(&app);

    let accounts = match downloader.account_list().await {
        Ok(accounts) => accounts,
        Err(error) => {
            return Ok(TelegramAuthState {
                is_logged_in: false,
                phone_number: None,
                namespace,
                username: None,
                first_name: None,
                user_id: None,
                error: Some(error.to_string()),
            });
        }
    };

    let items = accounts.as_array().cloned().unwrap_or_default();
    // Only report the selected namespace. Falling back to another account
    // would claim the current namespace is signed in when it is not.
    let account = items
        .iter()
        .find(|item| item.get("namespace").and_then(|v| v.as_str()) == Some(namespace.as_str()));
    let text = |key: &str| {
        account
            .and_then(|item| item.get(key))
            .and_then(|value| value.as_str())
            .map(str::to_string)
    };

    Ok(TelegramAuthState {
        is_logged_in: account.is_some(),
        phone_number: None,
        namespace,
        username: text("username"),
        first_name: text("first_name"),
        user_id: account
            .and_then(|item| item.get("user_id"))
            .and_then(|value| value.as_i64()),
        error: None,
    })
}

/// Start `tdln login` and stream its prompts/QR code to the web UI.
#[tauri::command]
async fn telegram_login_start(
    app: AppHandle,
    method: String,
    phone: Option<String>,
    desktop: Option<String>,
    passcode: Option<String>,
    namespace: Option<String>,
) -> Result<u64, String> {
    let method = method.trim().to_ascii_lowercase();
    if !matches!(method.as_str(), "qr" | "code" | "desktop") {
        return Err("Choose QR, code, or Telegram Desktop login".into());
    }

    let state = app.state::<AppState>();
    let downloader = state
        .telegram_downloader
        .get_or_try_init(|| async {
            TelegramDownloader::new_with_namespace(current_telegram_namespace(&app))
                .map_err(|e| e.to_string())
        })
        .await?;
    let tdln = downloader.tdln_path().to_path_buf();

    let namespace = namespace
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| current_telegram_namespace(&app));

    // `tdln login` refuses to start when the namespace already holds a
    // session. Tell the user how to proceed instead of showing a raw tdln error.
    if let Ok(accounts) = downloader.account_list().await {
        let signed_in = accounts
            .as_array()
            .map(|items| {
                items.iter().any(|item| {
                    item.get("namespace").and_then(|value| value.as_str())
                        == Some(namespace.as_str())
                })
            })
            .unwrap_or(false);
        if signed_in {
            return Err(format!(
                "Namespace `{namespace}` is already signed in. Log out first, or choose a different namespace (for example `work`)."
            ));
        }
    }

    let mut cmd = TokioCommand::new(&tdln);
    cmd.arg("-n").arg(&namespace);
    cmd.args(["login", "-T", &method, "--no-color"]);

    match method.as_str() {
        "code" => {
            let number = phone.as_deref().unwrap_or_default();
            if number.trim().is_empty() {
                return Err("Enter your phone number in international format".into());
            }
        }
        "desktop" => {
            let path = desktop.unwrap_or_default();
            if path.trim().is_empty() {
                return Err("Choose your Telegram Desktop / tdata folder".into());
            }
            cmd.arg("-d").arg(path);
            if let Some(passcode) = passcode.filter(|value| !value.is_empty()) {
                cmd.arg("-p").arg(passcode);
            }
        }
        _ => {}
    }

    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("Failed to start tdln login: {e}"))?;
    let pid = child.id().unwrap_or(0);
    let mut stdin = child.stdin.take();
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();

    if method == "code" {
        if let (Some(stdin), Some(phone)) = (stdin.as_mut(), phone) {
            let line = format!("{}\n", phone.trim());
            stdin
                .write_all(line.as_bytes())
                .await
                .map_err(|e| format!("Could not send the phone number: {e}"))?;
            stdin
                .flush()
                .await
                .map_err(|e| format!("Could not send the phone number: {e}"))?;
        }
    }

    let id = state.telegram_login_seq.fetch_add(1, Ordering::SeqCst) + 1;
    *state.telegram_login.lock().await = Some(TelegramLoginSession { id, pid, stdin });

    if let Some(stdout) = stdout {
        spawn_telegram_login_reader(stdout, app.clone(), id, "stdout");
    }
    if let Some(stderr) = stderr {
        spawn_telegram_login_reader(stderr, app.clone(), id, "stderr");
    }

    let wait_app = app.clone();
    let wait_namespace = namespace.clone();
    tauri::async_runtime::spawn(async move {
        let status = child.wait().await;
        let success = status.map(|status| status.success()).unwrap_or(false);

        let state = wait_app.state::<AppState>();
        {
            let mut guard = state.telegram_login.lock().await;
            if guard.as_ref().map(|session| session.id) == Some(id) {
                *guard = None;
            }
        }

        if success {
            if let Some(downloader) = state.telegram_downloader.get() {
                downloader.set_namespace(wait_namespace.clone()).await;
            }
            *state
                .telegram_namespace
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = wait_namespace.clone();
            persist_settings(&wait_app);
        }

        let _ = wait_app.emit(
            "telegram-login-exit",
            serde_json::json!({
                "session": id,
                "success": success,
                "namespace": wait_namespace,
            }),
        );
    });

    Ok(id)
}

fn spawn_telegram_login_reader<R>(mut reader: R, app: AppHandle, session: u64, stream: &'static str)
where
    R: tokio::io::AsyncRead + Unpin + Send + 'static,
{
    tauri::async_runtime::spawn(async move {
        let mut buffer = vec![0u8; 8192];
        loop {
            match reader.read(&mut buffer).await {
                Ok(0) => break,
                Ok(read) => {
                    let text = String::from_utf8_lossy(&buffer[..read]).into_owned();
                    let _ = app.emit(
                        "telegram-login-output",
                        serde_json::json!({
                            "session": session,
                            "stream": stream,
                            "text": text,
                        }),
                    );
                }
                Err(_) => break,
            }
        }
    });
}

/// Send a line (phone code, 2FA password, or an empty line to refresh a QR).
#[tauri::command]
async fn telegram_login_input(app: AppHandle, session: u64, value: String) -> Result<(), String> {
    let state = app.state::<AppState>();
    let mut guard = state.telegram_login.lock().await;
    let session_state = guard.as_mut().ok_or("No Telegram login is in progress")?;
    if session_state.id != session {
        return Err("That Telegram login is no longer active".into());
    }
    let stdin = session_state
        .stdin
        .as_mut()
        .ok_or("The login process is not accepting input")?;
    stdin
        .write_all(format!("{value}\n").as_bytes())
        .await
        .map_err(|e| format!("Could not send input to tdln: {e}"))?;
    stdin
        .flush()
        .await
        .map_err(|e| format!("Could not send input to tdln: {e}"))?;
    Ok(())
}

#[tauri::command]
async fn telegram_login_cancel(app: AppHandle, session: u64) -> Result<(), String> {
    let state = app.state::<AppState>();
    let login = {
        let mut guard = state.telegram_login.lock().await;
        if guard.as_ref().map(|item| item.id) != Some(session) {
            return Ok(());
        }
        guard.take()
    };
    if let Some(login) = login {
        kill_process_tree(login.pid).await;
    }
    Ok(())
}

async fn kill_process_tree(pid: u32) {
    if pid == 0 {
        return;
    }
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let mut cmd = TokioCommand::new("taskkill");
        cmd.args(["/PID", &pid.to_string(), "/T", "/F"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        cmd.creation_flags(CREATE_NO_WINDOW);
        let _ = cmd.status().await;
    }
    #[cfg(not(windows))]
    {
        let _ = TokioCommand::new("kill")
            .args(["-9", &pid.to_string()])
            .status()
            .await;
    }
}

/// Logout from Telegram (current namespace, or the one supplied by the UI).
#[tauri::command]
async fn telegram_logout(app: AppHandle, namespace: Option<String>) -> Result<(), String> {
    let state = app.state::<AppState>();
    let downloader = state
        .telegram_downloader
        .get_or_try_init(|| async {
            TelegramDownloader::new_with_namespace(current_telegram_namespace(&app))
                .map_err(|e| e.to_string())
        })
        .await?;

    let mut namespace_changed = false;
    if let Some(namespace) = namespace.filter(|value| !value.trim().is_empty()) {
        let namespace = namespace.trim().to_string();
        downloader.set_namespace(namespace.clone()).await;
        *state
            .telegram_namespace
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = namespace;
        namespace_changed = true;
    }

    downloader.tdln_logout().await.map_err(|e| e.to_string())?;
    if namespace_changed {
        persist_settings(&app);
    }
    Ok(())
}

/// Persist which tdln namespace future Telegram downloads should use.
#[tauri::command]
async fn set_telegram_namespace(app: AppHandle, namespace: String) -> Result<Settings, String> {
    let namespace = namespace.trim();
    let namespace = if namespace.is_empty() {
        "default".to_string()
    } else {
        namespace.to_string()
    };

    let state = app.state::<AppState>();
    *state
        .telegram_namespace
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = namespace.clone();
    if let Some(downloader) = state.telegram_downloader.get() {
        downloader.set_namespace(namespace).await;
    }
    persist_settings(&app);
    Ok(settings_payload(&app))
}

/// Set Telegram temporary directory
#[tauri::command]
async fn set_telegram_temp_dir(app: AppHandle, path: String) -> Result<(), String> {
    let path = PathBuf::from(path);
    std::fs::create_dir_all(&path).map_err(|e| format!("Failed to create directory: {}", e))?;

    let state = app.state::<AppState>();
    {
        let mut temp_dir = state.telegram_temp_dir.lock().unwrap();
        *temp_dir = Some(path.clone());
    }

    // Set TDLN_TEMP environment variable for tdln
    std::env::set_var("TDLN_TEMP", &path);

    Ok(())
}

/// Get current Telegram temporary directory
#[tauri::command]
async fn get_telegram_temp_dir(app: AppHandle) -> Result<Option<String>, String> {
    let state = app.state::<AppState>();
    let temp_dir_opt = {
        let temp_dir_guard = state.telegram_temp_dir.lock().unwrap();
        temp_dir_guard
            .as_ref()
            .map(|p| p.to_string_lossy().to_string())
    };
    Ok(temp_dir_opt)
}

/// Get Mega content (files and folders) from a URL
#[tauri::command]
async fn get_mega_content(app: AppHandle, url: String) -> Result<MegaContentResponse, String> {
    let st = app.state::<AppState>();
    let downloader = st
        .mega_downloader
        .get_or_init(|| async { MegaDownloader::new() })
        .await;

    let files = downloader
        .get_public_link_info(&url)
        .await
        .map_err(|e| e.to_string())?;

    // Separate files and folders
    let folders: Vec<MegaFile> = files.iter().filter(|f| f.is_folder).cloned().collect();
    let file_list: Vec<MegaFile> = files.iter().filter(|f| !f.is_folder).cloned().collect();

    Ok(MegaContentResponse {
        files: file_list,
        folders,
    })
}

/// Start selected Mega files and return immediately.
#[tauri::command]
async fn download_mega_files(
    app: AppHandle,
    files: Vec<MegaFile>,
    dest_dir: String,
    url: Option<String>,
) -> Result<Vec<String>, String> {
    let selected: Vec<MegaFile> = files
        .into_iter()
        .filter(|file| file.selected && !file.is_folder)
        .collect();
    if selected.is_empty() {
        return Err("Select at least one file to download.".into());
    }

    let dest = PathBuf::from(&dest_dir);
    std::fs::create_dir_all(&dest)
        .map_err(|e| format!("Failed to create {}: {e}", dest.display()))?;

    let origin = url.unwrap_or_else(|| "mega".into());
    let total: u64 = selected.iter().map(|file| file.size).sum();
    let first_name = selected
        .first()
        .map(|file| file.name.clone())
        .unwrap_or_else(|| "Mega download".into());
    let name = if selected.len() > 1 {
        format!("{first_name} +{} more", selected.len() - 1)
    } else {
        first_name
    };

    let job_id = register_service_job(&app, origin.clone(), name, "mega", "mega", &dest, total);

    let expected: Vec<String> = selected.iter().map(|file| file.name.clone()).collect();
    start_service_progress(
        app.clone(),
        job_id.clone(),
        dest.clone(),
        expected,
        false,
        None,
    );

    {
        let st = app.state::<AppState>();
        *st.pending_mega_picker
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = None;
    }

    let downloader_cell = {
        let st = app.state::<AppState>();
        st.mega_downloader.clone()
    };
    let bg_app = app.clone();
    let bg_id = job_id.clone();
    tauri::async_runtime::spawn(async move {
        let downloader = downloader_cell
            .get_or_init(|| async { MegaDownloader::new() })
            .await;

        let selected_handles: Vec<String> =
            selected.iter().map(|file| file.handle.clone()).collect();
        let options = MegaDownloadOptions {
            output_dir: dest.clone(),
            selected_handles,
            max_concurrent: 4,
        };

        match downloader.download_files(selected, options).await {
            Ok(downloaded) => {
                for path in &downloaded {
                    record_direct_download(&bg_app, path, &origin, "mega");
                }
                if downloaded.is_empty() {
                    fail_service_job(&bg_app, &bg_id, "Mega did not report a downloaded file.");
                } else {
                    complete_service_job(&bg_app, &bg_id, &downloaded);
                }
            }
            Err(error) => fail_service_job(&bg_app, &bg_id, &error.to_string()),
        }
    });

    Ok(vec![job_id])
}

/// Open the Mega file picker dialog
#[tauri::command]
async fn open_mega_picker(
    app: AppHandle,
    url: String,
    download_dir: Option<String>,
) -> Result<(), String> {
    let request = PickerRequest {
        url,
        download_dir: download_dir.unwrap_or_default(),
    };
    {
        let st = app.state::<AppState>();
        *st.pending_mega_picker
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(request.clone());
    }

    if let Some(window) = app.get_webview_window("mega-picker") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
        let _ = window.emit("mega-picker-open", request);
        return Ok(());
    }

    let window = WebviewWindowBuilder::new(
        &app,
        "mega-picker",
        WebviewUrl::App("mega-picker.html".into()),
    )
    .title("Mega Download")
    .inner_size(720.0, 600.0)
    .resizable(true)
    .center()
    .build()
    .map_err(|e| e.to_string())?;

    let _ = window.show();
    let _ = window.set_focus();
    Ok(())
}

#[tauri::command]
fn get_pending_telegram_picker(app: AppHandle) -> Option<PickerRequest> {
    let st = app.state::<AppState>();
    let pending = st
        .pending_telegram_picker
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    pending
}

#[tauri::command]
fn get_pending_mega_picker(app: AppHandle) -> Option<PickerRequest> {
    let st = app.state::<AppState>();
    let pending = st
        .pending_mega_picker
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    pending
}

/// Let a picker close itself once the download has been accepted.
#[tauri::command]
fn close_picker(window: tauri::WebviewWindow) -> Result<(), String> {
    window.close().map_err(|e| e.to_string())
}

/// Response for Mega content
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct MegaContentResponse {
    files: Vec<MegaFile>,
    folders: Vec<MegaFile>,
}

/// Release builds use the Windows GUI subsystem, so a startup failure has no
/// console to print to: the process just flashes and vanishes. Keep a log and
/// surface fatal errors in a dialog instead.
fn crash_log_path() -> Option<PathBuf> {
    std::env::var_os("APPDATA").map(|dir| {
        PathBuf::from(dir)
            .join("com.downloadmanager.desktop")
            .join("crash.log")
    })
}

fn write_crash_log(message: &str) {
    eprintln!("{message}");
    let Some(path) = crash_log_path() else {
        return;
    };
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs())
        .unwrap_or_default();
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
    {
        use std::io::Write as _;
        let _ = writeln!(file, "[unix {stamp}] {message}");
    }
}

fn report_startup_failure(message: &str) {
    write_crash_log(message);
    #[cfg(windows)]
    unsafe {
        use windows::core::HSTRING;
        use windows::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR, MB_OK};
        let text = HSTRING::from(message);
        let caption = HSTRING::from("Download Manager");
        MessageBoxW(None, &text, &caption, MB_ICONERROR | MB_OK);
    }
}

/// A second launch (for example double-clicking the exe while it is already
/// open) should focus the existing window instead of starting a duplicate.
fn focus_main_window(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
    }
}

/// True when Windows (or the user) started the app with a tray-only flag.
fn launched_hidden() -> bool {
    std::env::args().any(|arg| {
        matches!(
            arg.trim().to_ascii_lowercase().as_str(),
            "--tray" | "--minimized" | "--hidden"
        )
    })
}

fn setup_tray(app: &AppHandle) -> tauri::Result<()> {
    let show = MenuItem::with_id(app, "show", "Show Download Manager", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&show, &quit])?;

    let icon = app
        .default_window_icon()
        .cloned()
        .or_else(|| Image::from_bytes(include_bytes!("../icons/32x32.png")).ok());

    let mut builder = TrayIconBuilder::with_id("main-tray")
        .tooltip("Download Manager")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id.as_ref() {
            "show" => focus_main_window(app),
            "quit" => app.exit(0),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                focus_main_window(tray.app_handle());
            }
        });
    if let Some(icon) = icon {
        builder = builder.icon(icon);
    }
    builder.build(app)?;
    Ok(())
}

fn main() {
    let previous_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        write_crash_log(&format!("panic: {info}"));
        previous_hook(info);
    }));

    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _argv, _cwd| {
            focus_main_window(app);
        }))
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            let default_dir = app
                .path()
                .download_dir()
                .unwrap_or_else(|_| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")))
                .join("Download Manager");

            let config_dir = app.path().app_config_dir()?;
            std::fs::create_dir_all(&config_dir)?;
            let settings_path = config_dir.join("settings.json");
            let history_path = config_dir.join("history.json");
            let history = history::load(&history_path);
            let stored = std::fs::read_to_string(&settings_path)
                .ok()
                .and_then(|text| {
                    // Tolerate a UTF-8 BOM from hand-edited settings files.
                    serde_json::from_str::<StoredSettings>(text.trim_start_matches('\u{feff}')).ok()
                })
                .unwrap_or_default();

            let mut download_dir = stored
                .download_dir
                .map(PathBuf::from)
                .filter(|path| !path.as_os_str().is_empty())
                .unwrap_or_else(|| default_dir.clone());
            if std::fs::create_dir_all(&download_dir).is_err() {
                download_dir = default_dir;
                std::fs::create_dir_all(&download_dir)?;
            }
            let browser_home = stored
                .browser_home
                .and_then(|home| normalize_home_input(&home).ok())
                .filter(|home| !home.is_empty());
            let telegram_namespace = stored
                .telegram_namespace
                .map(|namespace| namespace.trim().to_string())
                .filter(|namespace| !namespace.is_empty())
                .unwrap_or_else(|| "default".to_string());
            let theme = normalize_theme(stored.theme.as_deref().unwrap_or("blue"));
            let start_with_windows = stored.start_with_windows.unwrap_or(false);

            let engine = Downloader::with_user_agent(USER_AGENT)?;
            app.manage(AppState {
                engine,
                jobs: Mutex::new(HashMap::new()),
                next_id: AtomicU64::new(1),
                download_dir: Mutex::new(download_dir),
                settings_path,
                history: Mutex::new(history),
                history_path,
                torrent_engine: Arc::new(tokio::sync::OnceCell::new()),
                browser_home: Mutex::new(browser_home),
                browser: Mutex::new(BrowserState::default()),
                pending: Mutex::new(VecDeque::new()),
                pending_seq: AtomicU64::new(1),
                telegram_downloader: Arc::new(tokio::sync::OnceCell::new()),
                mega_downloader: Arc::new(tokio::sync::OnceCell::new()),
                telegram_namespace: Mutex::new(telegram_namespace),
                telegram_login: Arc::new(tokio::sync::Mutex::new(None)),
                telegram_login_seq: AtomicU64::new(1),
                telegram_temp_dir: Arc::new(Mutex::new(None)),
                pending_telegram_picker: Mutex::new(None),
                pending_mega_picker: Mutex::new(None),
                bridge_token: make_bridge_token(),
                theme: Mutex::new(theme),
                start_with_windows: Mutex::new(start_with_windows),
            });

            // Initialize Telegram downloader
            let app_handle = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                // Single-file builds unpack tdln from the executable first.
                #[cfg(all(feature = "embed-tools", windows))]
                {
                    let _ = extract_embedded_tool(&app_handle, "tdln.exe");
                }
                let namespace = current_telegram_namespace(&app_handle);
                if let Ok(downloader) = TelegramDownloader::new_with_namespace(namespace) {
                    let _ = app_handle
                        .state::<AppState>()
                        .telegram_downloader
                        .set(downloader);
                } else {
                    eprintln!("telegram: tdln binary not found; Telegram downloads are disabled");
                }
            });

            // Initialize Mega downloader
            let app_handle = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                let downloader = MegaDownloader::new();
                let _ = app_handle
                    .state::<AppState>()
                    .mega_downloader
                    .set(downloader);
            });

            spawn_bridge(app.handle().clone());

            // Re-point the startup entry at the current exe when the portable
            // folder has been moved. Failures are harmless; the toggle still
            // reports them when the user changes it.
            if start_with_windows {
                if let Err(error) = apply_autostart(true) {
                    eprintln!("autostart: {error}");
                }
            }

            let tray_ready = match setup_tray(app.handle()) {
                Ok(()) => true,
                Err(error) => {
                    eprintln!("tray: {error}");
                    false
                }
            };

            if let Some(window) = app.get_webview_window("main") {
                if tray_ready {
                    let hide_window = window.clone();
                    window.on_window_event(move |event| {
                        if let WindowEvent::CloseRequested { api, .. } = event {
                            // Keep downloads and the bridge alive in the tray.
                            api.prevent_close();
                            let _ = hide_window.hide();
                        }
                    });
                }
                if !launched_hidden() || !tray_ready {
                    let _ = window.show();
                    let _ = window.set_focus();
                }
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            add_download,
            list_jobs,
            pause_job,
            resume_job,
            remove_job,
            get_settings,
            disk_space,
            set_download_dir,
            set_theme,
            set_start_with_windows,
            open_folder,
            open_file,
            reveal_path,
            get_history,
            check_for_update,
            download_and_install_update,
            open_external_url,
            remove_history,
            clear_history,
            open_browser,
            browser_tabs,
            browser_new_tab,
            browser_close_tab,
            browser_switch_tab,
            browser_navigate,
            browser_back,
            browser_forward,
            browser_reload,
            browser_go_home,
            set_browser_home,
            get_pending,
            hide_download_prompt,
            show_download_prompt,
            get_video_formats,
            confirm_pending,
            complete_pending,
            cancel_pending,
            get_telegram_media,
            download_telegram_files,
            open_telegram_picker,
            get_pending_telegram_picker,
            get_mega_content,
            download_mega_files,
            open_mega_picker,
            get_pending_mega_picker,
            get_telegram_auth_status,
            telegram_login_start,
            telegram_login_input,
            telegram_login_cancel,
            telegram_logout,
            set_telegram_namespace,
            set_telegram_temp_dir,
            get_telegram_temp_dir,
            close_picker
        ])
        .run(tauri::generate_context!())
        .unwrap_or_else(|err| {
            report_startup_failure(&format!(
                "Download Manager could not start:\n{err}\n\nDetails were written to:\n{}",
                crash_log_path()
                    .map(|path| path.display().to_string())
                    .unwrap_or_else(|| "the console".into())
            ));
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_release_versions() {
        assert!(version_is_newer("v0.2.0", "0.1.0"));
        assert!(version_is_newer("1.0.0", "v0.9.9"));
        assert!(version_is_newer("v0.1.10", "0.1.9"));
        assert!(!version_is_newer("v0.1.0", "0.1.0"));
        assert!(!version_is_newer("0.1.0-beta.1", "0.1.0"));
        assert!(!version_is_newer("v0.0.9", "0.1.0"));
    }

    #[test]
    fn picks_the_raw_exe_asset_for_in_app_updates() {
        fn asset(name: &str, url: &str) -> GithubAsset {
            GithubAsset {
                name: name.to_string(),
                browser_download_url: url.to_string(),
                size: 86_000_000,
            }
        }
        let assets = vec![
            asset(
                "download-manager-windows-x64.zip",
                "https://github.com/soleki/download-manager/releases/download/v9/download-manager-windows-x64.zip",
            ),
            asset(
                "download-manager.exe",
                "https://github.com/soleki/download-manager/releases/download/v9/download-manager.exe",
            ),
        ];
        let picked = pick_update_asset(&assets).expect("raw exe asset");
        assert_eq!(picked.name, "download-manager.exe");
        // Zips alone cannot be swapped in place.
        assert!(pick_update_asset(&assets[..1]).is_none());
        assert!(pick_update_asset(&[]).is_none());
    }

    #[test]
    fn apply_update_script_waits_replaces_and_relaunches() {
        let target = Path::new(r"C:\Apps\download-manager.exe");
        let source = Path::new(r"C:\Data\updates\download-manager.exe.new");
        let log = Path::new(r"C:\Data\updates\update.log");

        let script = build_apply_update_script(target, source, 4242, true, log);
        assert!(script.contains("Get-Process -Id 4242"));
        assert!(script.contains(r"'C:\Apps\download-manager.exe'"));
        assert!(script.contains(r"'C:\Data\updates\download-manager.exe.new'"));
        assert!(script.contains("Copy-Item -LiteralPath $source -Destination $target -Force"));
        assert!(script.contains("'--tray'"));
        assert!(script.contains("Start-Process -FilePath $target"));

        let script = build_apply_update_script(target, source, 4242, false, log);
        assert!(!script.contains("'--tray'"));
    }

    /// Exercises the generated helper end to end: it must wait for the old
    /// process, replace the target exe, relaunch it, and delete itself.
    #[cfg(windows)]
    #[test]
    fn apply_update_script_swaps_the_exe() {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;

        let dir = std::env::temp_dir().join(format!("dm-update-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        let target = dir.join("download-manager.exe");
        let source = dir.join("download-manager.exe.new");
        let log = dir.join("update.log");
        let script_path = dir.join("apply-update.ps1");
        let system32 = Path::new(r"C:\Windows\System32");
        std::fs::copy(system32.join("hostname.exe"), &target).expect("target copy");
        std::fs::copy(system32.join("ping.exe"), &source).expect("source copy");
        let old_size = std::fs::metadata(&target).expect("target size").len();
        let new_size = std::fs::metadata(&source).expect("source size").len();
        assert_ne!(old_size, new_size);

        // A stand-in for the running app: exits after a few seconds.
        let mut sleeper_cmd = std::process::Command::new("ping");
        sleeper_cmd.creation_flags(CREATE_NO_WINDOW);
        sleeper_cmd.args(["-n", "4", "127.0.0.1"]);
        sleeper_cmd.stdout(std::process::Stdio::null());
        sleeper_cmd.stderr(std::process::Stdio::null());
        let mut sleeper = sleeper_cmd.spawn().expect("sleeper");
        let pid = sleeper.id();

        let script = build_apply_update_script(&target, &source, pid, false, &log);
        std::fs::write(&script_path, script).expect("write script");
        let mut helper = std::process::Command::new("powershell");
        helper.creation_flags(CREATE_NO_WINDOW);
        helper.args([
            "-NoProfile",
            "-ExecutionPolicy",
            "Bypass",
            "-WindowStyle",
            "Hidden",
            "-File",
        ]);
        helper.arg(&script_path);
        let helper_err = std::fs::File::create(dir.join("helper.err")).expect("helper err file");
        helper.stdout(std::process::Stdio::null());
        helper.stderr(std::process::Stdio::from(helper_err));
        let mut helper_child = helper.spawn().expect("helper");

        let _ = sleeper.wait();
        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        let swapped = loop {
            let size = std::fs::metadata(&target)
                .map(|meta| meta.len())
                .unwrap_or(0);
            if size == new_size && !script_path.exists() {
                break true;
            }
            if std::time::Instant::now() >= deadline {
                break false;
            }
            std::thread::sleep(Duration::from_millis(250));
        };
        let _ = helper_child.wait();
        drop(helper_child);
        // PowerShell's Out-File writes UTF-16LE (with BOM), which
        // read_to_string would reject as invalid UTF-8; decode manually.
        let raw_log = std::fs::read(&log).unwrap_or_default();
        let units: Vec<u16> = raw_log
            .chunks_exact(2)
            .map(|chunk| u16::from_le_bytes([chunk[0], chunk[1]]))
            .collect();
        let log_text = String::from_utf16_lossy(&units);
        let err_text = std::fs::read_to_string(dir.join("helper.err")).unwrap_or_default();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(
            swapped,
            "exe was not swapped or script not cleaned up; log: {log_text} stderr: {err_text}"
        );
        assert!(log_text.contains("OK"), "helper log missing OK: {log_text}");
    }

    #[test]
    fn parses_yt_dlp_progress_size() {
        assert_eq!(
            parse_yt_dlp_total_size("[download]  45.2% of  2.24MiB at  1.20MiB/s ETA 00:01"),
            Some(2_348_810)
        );
        assert_eq!(
            parse_yt_dlp_total_size("[download]   0.0% of ~ 2.24MiB at  Unknown B/s ETA Unknown"),
            Some(2_348_810)
        );
        assert_eq!(
            parse_yt_dlp_total_size("[download] 10.0% of 1.00GiB at 2.00MiB/s ETA 00:14"),
            Some(1_073_741_824)
        );
        assert_eq!(
            parse_yt_dlp_total_size("[download] Destination: clip.mp4"),
            None
        );
    }

    #[test]
    fn separate_streams_need_ffmpeg_for_video_options() {
        fn media(
            id: &str,
            ext: &str,
            height: Option<u32>,
            vcodec: &str,
            acodec: &str,
            filesize: u64,
        ) -> YtDlpMediaFormat {
            YtDlpMediaFormat {
                format_id: Some(id.to_string()),
                ext: Some(ext.to_string()),
                height,
                vcodec: Some(vcodec.to_string()),
                acodec: Some(acodec.to_string()),
                filesize: Some(filesize),
                filesize_approx: None,
                tbr: Some(1000.0),
                protocol: Some("https".to_string()),
            }
        }
        fn sample_info() -> YtDlpInfo {
            YtDlpInfo {
                id: Some("abc123".to_string()),
                title: Some("Sample".to_string()),
                duration: Some(20.0),
                thumbnail: None,
                filesize: None,
                filesize_approx: None,
                requested_formats: None,
                requested_downloads: None,
                formats: vec![
                    media("137", "mp4", Some(1080), "avc1.640028", "none", 5_000_000),
                    media("140", "m4a", None, "none", "mp4a.40.2", 300_000),
                ],
            }
        }

        // Without ffmpeg every YouTube video stream is a separate track, so
        // only the audio row remains — and the picker must say why.
        let info = sample_info();
        let formats = build_video_formats(&info, false);
        assert_eq!(formats.len(), 1);
        assert!(formats[0].audio_only);
        assert!(missing_video_warning(&info, &formats).is_some());

        // With ffmpeg the video and audio merge into one MP4 option.
        let info = sample_info();
        let formats = build_video_formats(&info, true);
        assert_eq!(formats.len(), 2);
        assert!(!formats[0].audio_only);
        assert_eq!(formats[0].id, "137+140");
        assert_eq!(formats[0].size, Some(5_300_000));
        assert!(formats[1].audio_only);
        assert!(missing_video_warning(&info, &formats).is_none());
    }

    #[test]
    fn detects_telegram_post_links() {
        assert!(is_telegram_link("https://t.me/channel/123"));
        assert!(is_telegram_link("https://telegram.me/c/123456/99"));
        assert!(!is_telegram_link("https://t.me/channel"));
        assert!(!is_telegram_link("https://example.com/channel/123"));
    }

    #[test]
    fn detects_mega_links() {
        assert!(is_mega_link("https://mega.nz/file/ABC123#key"));
        assert!(is_mega_link("https://mega.nz/folder/ABC123#key"));
        assert!(is_mega_link("https://mega.nz/#!ABC123!key"));
        assert!(!is_mega_link("https://mega.nz/pricing"));
        assert!(!is_mega_link("https://example.com/file/ABC123#key"));
    }

    #[test]
    fn normalizes_categories() {
        assert_eq!(normalize_category("archive").as_deref(), Some("archive"));
        assert_eq!(normalize_category("nonsense"), None);
    }
}
