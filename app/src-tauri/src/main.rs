#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod history;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use axum::extract::State as AxumState;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response as AxumResponse};
use axum::routing::{get, post};
use axum::{Json, Router};
use dm_engine::{DownloadOptions, DownloadOutcome, Downloader, Progress as HttpProgress};
use dm_torrent::{TorrentEngine, TorrentJob};
use history::HistoryEntry;
use serde::{Deserialize, Serialize};
use tauri::webview::{DownloadEvent, NewWindowResponse, PageLoadEvent, WebviewBuilder};
use tauri::window::WindowBuilder;
use tauri::{
    AppHandle, Emitter, Manager, PhysicalPosition, PhysicalSize, WebviewUrl, Window, WindowEvent,
};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use tower_http::cors::{Any, CorsLayer};

/// Local port the browser extension talks to.
const BRIDGE_PORT: u16 = 6801;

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
}

struct JobRecord {
    view: JobView,
    connections: usize,
    filename: Option<String>,
    source: String,
    cancel: Option<CancellationToken>,
    torrent: Option<TorrentJob>,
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
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Settings {
    download_dir: String,
    bridge_port: u16,
    version: String,
}

#[derive(Default, Serialize, Deserialize)]
struct StoredSettings {
    #[serde(default)]
    download_dir: Option<String>,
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

fn settings_payload(app: &AppHandle) -> Settings {
    Settings {
        download_dir: current_download_dir(app).to_string_lossy().into_owned(),
        bridge_port: BRIDGE_PORT,
        version: env!("CARGO_PKG_VERSION").to_string(),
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

/// Persist a completed job in the history file and notify the UI.
fn record_completion(app: &AppHandle, id: &str, bytes: u64, sha256: Option<String>) {
    let (view, source) = {
        let st = app.state::<AppState>();
        let jobs = st.jobs.lock().unwrap_or_else(|e| e.into_inner());
        match jobs.get(id) {
            Some(record) => (record.view.clone(), record.source.clone()),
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
        category: history::category_for(&view.name, &view.kind),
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

fn is_torrent(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    lower.starts_with("magnet:")
        || lower.ends_with(".torrent")
        || lower.contains(".torrent?")
        || lower.contains(".torrent#")
}

async fn start_download(
    app: &AppHandle,
    url: String,
    connections: Option<usize>,
    filename: Option<String>,
    source: &str,
) -> Result<JobView, String> {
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

    let filename = filename
        .as_deref()
        .map(dm_engine::util::sanitize_filename)
        .filter(|name| !name.is_empty() && name != "download");

    let id = {
        let st = app.state::<AppState>();
        st.next_id.fetch_add(1, Ordering::SeqCst).to_string()
    };
    let torrent = is_torrent(&url);
    let record = JobRecord {
        view: JobView {
            id: id.clone(),
            url: url.clone(),
            name: filename.clone().unwrap_or_else(|| display_name(&url)),
            kind: if torrent { "torrent" } else { "http" }.to_string(),
            state: "starting".to_string(),
            downloaded: 0,
            total: 0,
            speed_bps: 0.0,
            eta_secs: None,
            error: None,
            path: None,
        },
        connections: connections.unwrap_or(8).clamp(1, 32),
        filename,
        source: source.to_string(),
        cancel: None,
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
        // Torrent setup (DHT, metadata, trackers) can take a moment; keep the
        // add request responsive and report failures through the job itself.
        let bg_app = app.clone();
        let bg_id = id.clone();
        tauri::async_runtime::spawn(async move {
            if let Err(err) = spawn_torrent(bg_app.clone(), bg_id.clone(), url).await {
                update_job(&bg_app, &bg_id, |rec| {
                    rec.view.state = "error".into();
                    rec.view.error = Some(err);
                });
            }
        });
    } else {
        spawn_http(app.clone(), id, url);
    }

    Ok(view)
}

fn spawn_http(app: AppHandle, id: String, url: String) {
    let (engine, connections, filename) = {
        let st = app.state::<AppState>();
        let jobs = st.jobs.lock().unwrap_or_else(|e| e.into_inner());
        let (connections, filename) = jobs
            .get(&id)
            .map(|r| (r.connections, r.filename.clone()))
            .unwrap_or((8, None));
        drop(jobs);
        (st.engine.clone(), connections, filename)
    };
    let dir = current_download_dir(&app);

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
    let dir = current_download_dir(&app);
    let cell = {
        let st = app.state::<AppState>();
        Arc::clone(&st.torrent_engine)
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

#[tauri::command]
async fn add_download(
    app: AppHandle,
    url: String,
    connections: Option<usize>,
    filename: Option<String>,
) -> Result<JobView, String> {
    start_download(&app, url, connections, filename, "app").await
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
    let (url, torrent, kind) = {
        let st = app.state::<AppState>();
        let jobs = st.jobs.lock().unwrap_or_else(|e| e.into_inner());
        let rec = jobs.get(&id).ok_or("no such job")?;
        (
            rec.view.url.clone(),
            rec.torrent.clone(),
            rec.view.kind.clone(),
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
    }
    Ok(())
}

#[tauri::command]
async fn remove_job(app: AppHandle, id: String, delete_files: Option<bool>) -> Result<(), String> {
    let record = {
        let st = app.state::<AppState>();
        let mut jobs = st.jobs.lock().unwrap_or_else(|e| e.into_inner());
        jobs.remove(&id)
    };

    if let Some(record) = record {
        if let Some(cancel) = record.cancel {
            cancel.cancel();
        }
        if let Some(torrent) = record.torrent {
            let _ = torrent.remove(delete_files.unwrap_or(false)).await;
        }
        let _ = app.emit("job-removed", id);
    }
    Ok(())
}

#[tauri::command]
fn get_settings(app: AppHandle) -> Settings {
    settings_payload(&app)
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
        let stored = StoredSettings {
            download_dir: Some(dir.to_string_lossy().into_owned()),
        };
        if let Ok(json) = serde_json::to_string_pretty(&stored) {
            let _ = std::fs::write(&st.settings_path, json);
        }
    }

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
        let mut cmd = std::process::Command::new("explorer");
        if path.exists() {
            cmd.arg(format!("/select,{}", path.display()));
        } else if let Some(parent) = path.parent() {
            cmd.arg(parent);
        } else {
            cmd.arg(path);
        }
        cmd.spawn().map(|_| ()).map_err(|e| e.to_string())
    }

    #[cfg(target_os = "macos")]
    {
        let target = if path.is_file() {
            path.parent().unwrap_or(path)
        } else {
            path
        };
        std::process::Command::new("open")
            .arg(target)
            .spawn()
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let target = if path.is_file() {
            path.parent().unwrap_or(path)
        } else {
            path
        };
        std::process::Command::new("xdg-open")
            .arg(target)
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

const BROWSER_HOME: &str = "https://duckduckgo.com/";
const BROWSER_CHROME_HEIGHT: f64 = 56.0;

/// Injected into every page: keep `target="_blank"` links in the same webview
/// and turn `window.open` into a normal navigation.
const BROWSER_PAGE_SCRIPT: &str = r#"
(function () {
  const rewrite = () => {
    document.querySelectorAll('a[target="_blank"]').forEach((a) => { a.target = "_self"; });
  };
  rewrite();
  try {
    new MutationObserver(rewrite).observe(document.documentElement, { childList: true, subtree: true });
  } catch (_) {}
  try {
    window.open = function (url) {
      if (url) window.location.href = String(url);
      return null;
    };
  } catch (_) {}
})();
"#;

fn browser_home() -> tauri::Url {
    BROWSER_HOME.parse().expect("valid browser home URL")
}

fn is_browser_url(url: &tauri::Url) -> bool {
    matches!(url.scheme(), "http" | "https") || url.as_str() == "about:blank"
}

/// Turn address-bar input into a URL, searching DuckDuckGo for plain text.
fn normalize_browser_url(input: &str) -> Result<tauri::Url, String> {
    let input = input.trim();
    if input.is_empty() {
        return Ok(browser_home());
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

    let mut search = browser_home();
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

/// Route downloads started in the built-in browser into the app engine.
fn handle_browser_download(app: &AppHandle, event: DownloadEvent<'_>) -> bool {
    match event {
        DownloadEvent::Requested { url, destination } => {
            if !matches!(url.scheme(), "http" | "https") {
                return true;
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
            let url = url.to_string();
            tauri::async_runtime::spawn(async move {
                let _ = start_download(&app, url, None, suggested, "browser").await;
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
    if let Some(page) = app.get_webview("browser-page") {
        let _ = page.set_position(PhysicalPosition::new(0, bar as i32));
        let _ = page.set_size(PhysicalSize::new(
            size.width.max(1),
            size.height.saturating_sub(bar).max(1),
        ));
    }
}

fn create_browser(app: &AppHandle) -> tauri::Result<()> {
    let window = WindowBuilder::new(app, "browser")
        .title("Download Manager Browser")
        .inner_size(1120.0, 780.0)
        .min_inner_size(720.0, 480.0)
        .center()
        .build()?;

    let size = window.inner_size()?;
    let scale = window.scale_factor()?;
    let bar = (BROWSER_CHROME_HEIGHT * scale).round() as u32;

    window.add_child(
        WebviewBuilder::new("browser-chrome", WebviewUrl::App("browser.html".into())),
        PhysicalPosition::new(0, 0),
        PhysicalSize::new(size.width.max(1), bar.max(1)),
    )?;

    let download_app = app.clone();
    let new_window_app = app.clone();
    let page_app = app.clone();
    let title_app = app.clone();

    window.add_child(
        WebviewBuilder::new("browser-page", WebviewUrl::External(browser_home()))
            .on_navigation(is_browser_url)
            .on_new_window(move |url, _features| {
                if is_browser_url(&url) {
                    if let Some(page) = new_window_app.get_webview("browser-page") {
                        let _ = page.navigate(url);
                    }
                }
                NewWindowResponse::Deny
            })
            .on_download(move |_webview, event| handle_browser_download(&download_app, event))
            .on_page_load(move |webview, payload| {
                if matches!(payload.event(), PageLoadEvent::Finished) {
                    let _ = webview.eval(BROWSER_PAGE_SCRIPT);
                    let _ = page_app.emit("browser-url", payload.url().to_string());
                }
            })
            .on_document_title_changed(move |_webview, title| {
                if let Some(window) = title_app.get_window("browser") {
                    let _ = window.set_title(&format!("{title} — Download Manager"));
                }
            })
            .focused(true),
        PhysicalPosition::new(0, bar as i32),
        PhysicalSize::new(size.width.max(1), size.height.saturating_sub(bar).max(1)),
    )?;

    let resize_app = app.clone();
    window.on_window_event(move |event| {
        if matches!(
            event,
            WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. }
        ) {
            if let Some(window) = resize_app.get_window("browser") {
                layout_browser(&window);
            }
        }
    });

    Ok(())
}

#[tauri::command]
async fn open_browser(app: AppHandle) -> Result<(), String> {
    ensure_browser(&app).map_err(|e| e.to_string())
}

fn ensure_browser(app: &AppHandle) -> tauri::Result<()> {
    if let Some(window) = app.get_window("browser") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
        return Ok(());
    }
    create_browser(app)
}

#[tauri::command]
async fn browser_navigate(app: AppHandle, url: String) -> Result<(), String> {
    let target = normalize_browser_url(&url)?;
    page_webview(&app)?
        .navigate(target)
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn browser_back(app: AppHandle) -> Result<(), String> {
    page_webview(&app)?
        .eval("history.back()")
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn browser_forward(app: AppHandle) -> Result<(), String> {
    page_webview(&app)?
        .eval("history.forward()")
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn browser_reload(app: AppHandle) -> Result<(), String> {
    page_webview(&app)?.reload().map_err(|e| e.to_string())
}

#[tauri::command]
fn browser_go_home(app: AppHandle) -> Result<(), String> {
    page_webview(&app)?
        .navigate(browser_home())
        .map_err(|e| e.to_string())
}

fn page_webview(app: &AppHandle) -> Result<tauri::Webview, String> {
    app.get_webview("browser-page")
        .ok_or_else(|| "The browser is not open".to_string())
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

async fn bridge_add(
    AxumState(app): AxumState<AppHandle>,
    headers: HeaderMap,
    Json(req): Json<AddRequest>,
) -> AxumResponse {
    if !origin_allowed(&headers) {
        return forbidden();
    }

    match start_download(&app, req.url, req.connections, req.filename, "extension").await {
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
    if let Err(err) = ensure_browser(&app) {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "error": err.to_string() })),
        )
            .into_response();
    }
    if let Some(url) = req.url {
        if let Ok(target) = normalize_browser_url(&url) {
            if let Some(page) = app.get_webview("browser-page") {
                let _ = page.navigate(target);
            }
        }
    }
    (StatusCode::OK, Json(serde_json::json!({ "ok": true }))).into_response()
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
        let router = router.route("/browser", post(bridge_open_browser));
        let router = router.layer(cors).with_state(app);

        let listener = match tokio::net::TcpListener::bind(("127.0.0.1", BRIDGE_PORT)).await {
            Ok(listener) => listener,
            Err(err) => {
                eprintln!("bridge: cannot bind 127.0.0.1:{BRIDGE_PORT}: {err}");
                return;
            }
        };
        if let Err(err) = axum::serve(listener, router).await {
            eprintln!("bridge stopped: {err}");
        }
    });
}

fn main() {
    tauri::Builder::default()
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
            });

            spawn_bridge(app.handle().clone());
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            add_download,
            list_jobs,
            pause_job,
            resume_job,
            remove_job,
            get_settings,
            set_download_dir,
            open_folder,
            open_file,
            reveal_path,
            get_history,
            remove_history,
            clear_history,
            open_browser,
            browser_navigate,
            browser_back,
            browser_forward,
            browser_reload,
            browser_go_home
        ])
        .run(tauri::generate_context!())
        .expect("error while running the download manager");
}
