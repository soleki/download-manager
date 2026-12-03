# Download Manager

An all-in-one download manager written in Rust: multi-connection downloads with
pause/resume, browser integration, and site-specific importers.

## Status

**Milestone 1 — download engine: done.** A standalone, UI-agnostic crate
(`crates/dm-engine`) that does segmented HTTP(S) downloads with resumable state.

**Milestone 2 — desktop app + torrents: done.** A Tauri v2 app with a clean
light/dark UI, pause/resume/remove, a changeable download folder, and
torrent/magnet support via `dm-torrent`.

**Milestone 3 — browser extension: done.** One Chromium build (Chrome, Edge,
Brave, Opera, Vivaldi, Arc) and one Firefox build, sharing a loopback HTTP
bridge with the app.

**Milestone 4 — history + built-in browser: done.** A persistent history view
with IDM-style categories, plus a secured browser embedded in the app whose
downloads are handed straight to the download engine.

## Architecture

| Crate | Responsibility |
|---|---|
| `dm-engine` | Segmented HTTP(S) engine: parallel connections, Range requests, retry/backoff, pause/resume, rate limiting, SHA-256 verification. **Built.** |
| `dm-torrent` | Torrent and magnet-link downloads via `librqbit` (DHT, trackers, pause/resume). **Built.** |
| `app` | Tauri v2 desktop app: job manager, commands, UI, and local bridge. **Built.** |
| `extension` | MV3 browser extension for Chromium + Firefox. **Built.** |
| `dm-store` *(planned)* | SQLite persistence for the queue, jobs and history. |
| `dm-server` *(planned)* | Standalone axum API, if the bridge outgrows the app. |
| `dm-native-host` *(planned)* | Native-messaging bridge for environments where the HTTP bridge is blocked. |
| `dm-media` *(planned)* | Media sniffing helpers, HLS/DASH (`m3u8`/`mpd`) parsing, yt-dlp bridge. |
| `dm-telegram` *(planned)* | Telegram link resolver (public `t.me` links, no API key) and optional MTProto via `grammers`. |
| `dm-mega` *(planned)* | MEGA public-link resolver + MEGA API client with client-side crypto. |

## Engine usage

```rust
use dm_engine::{DownloadOptions, DownloadOutcome, Downloader};
use tokio_util::sync::CancellationToken;

# async fn run() -> dm_engine::Result<()> {
let engine = Downloader::new()?;
let cancel = CancellationToken::new();

let outcome = engine
    .download(
        "https://example.com/ubuntu.iso",
        DownloadOptions {
            output_dir: "./downloads".into(),
            connections: 8,
            speed_limit: Some(10 * 1024 * 1024), // 10 MiB/s
            ..Default::default()
        },
        Some(cancel.clone()),
        None,
    )
    .await?;

match outcome {
    DownloadOutcome::Completed { path, bytes, .. } => println!("saved {path:?} ({bytes} bytes)"),
    DownloadOutcome::Paused { path, downloaded } => {
        println!("paused {path:?} at {downloaded} bytes — call download() again to resume")
    }
}
# Ok(())
# }
```

How resume works:

1. The server is probed with `Range: bytes=0-0` to learn size, range support, ETag.
2. The file is split into `connections` contiguous segments and pre-allocated.
3. Each segment is fetched with its own `Range` request and written at its offset.
4. A `<file>.dmstate` sidecar records per-segment progress every ~2 seconds.
5. Cancelling the token stops the workers and persists the sidecar; the next
   call revalidates `total`/`ETag`/`Last-Modified` and continues from the saved
   offsets. A mismatch restarts safely instead of corrupting the file.

## Build & test

```sh
cargo build
cargo test -p dm-engine
cargo clippy --workspace --all-targets -- -D warnings
```

### Run the desktop app

```sh
cargo run -p download-manager
```

The debug binary is at `target/debug/download-manager.exe`. Downloads are saved
to `%USERPROFILE%\Downloads\Download Manager` on Windows (the platform download
folder on macOS/Linux). Use **Save to → Change** in the app to pick any folder;
the choice is stored in `settings.json` under the app config directory
(`%APPDATA%\com.downloadmanager.desktop` on Windows) and applies to new
downloads. HTTP(S), `.torrent` URLs, and magnet links all work.

If the server or URL does not provide a filename extension, the engine infers
one from the `Content-Type`, then the final URL, and finally sniffs the file
signature after completion (so a RAR served as `application/octet-stream` is
still saved as `name.rar`). Names are chosen in this order: an explicit name
from the caller (app, extension, or browser), then the server's
`Content-Disposition` filename (including RFC 5987 `filename*=charset'lang'value`),
then the final URL. Server-provided names therefore win over random URL slugs.

The **History** tab lists completed downloads with categories (video, audio,
images, documents, archives, programs, torrents, other). Each row can open the
file, reveal it in its folder, or remove it from history. History is stored as
`history.json` beside `settings.json`, capped at 2000 entries, and updated as
downloads finish.

Click **Browse** to open the built-in browser. It is a normal Tauri webview
restricted to `http(s)`, with popups denied and `target="_blank"` links kept in
the same view. Downloads started there are cancelled in the webview and routed
into the app engine (history source `browser`), so progress, resume, and the
download folder all behave like any other job. The external page webview has no
Tauri IPC capability; only the trusted browser chrome (`browser-chrome`) can
call the app. Pages that require the browser's login cookies may still fail for
authenticated downloads, because the engine fetches with its own HTTP client.

The app also opens a loopback bridge on `127.0.0.1:6801` for the browser
extension:

| Endpoint | Purpose |
|---|---|
| `GET /health` | Liveness check, returns `ok`. |
| `GET /jobs` | Snapshot of the current queue (debugging/tooling). |
| `POST /add` | Add a download: `{ "url": "...", "connections": 8, "filename": "optional" }`. |

The optional `filename` is only used for a name the browser derived from the
server; the engine still fills in a missing extension and falls back to
`Content-Disposition` when it is absent.

Mutating calls are restricted to browser-extension origins, `null`, and
localhost; other web origins receive `403`.

### Build the browser extension

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File .\extension\build.ps1 -Zip
```

This writes `extension/dist/chromium` and `extension/dist/firefox`, plus zip
files. Load `dist/chromium` via *Load unpacked* in a Chromium browser, or
`dist/firefox/manifest.json` via *Load Temporary Add-on* in Firefox. See
[`extension/README.md`](extension/README.md) for details.

## Roadmap

1. **Engine** — done.
2. **Desktop app** — queue, live progress, pause/resume, torrents — done.
3. **Browser extension** — context menu, download takeover, media sniffing
   (`.mp4`, `.m3u8`, `.mpd`, images) — done for Chromium + Firefox.
4. **History + built-in browser** — category filters, open/reveal/remove,
   embedded browser with download takeover — done.
5. **Persistence** — SQLite queue/history (`dm-store`) for very large
   histories; the current JSON store is capped and survives restarts.
6. **HLS/DASH** — segment reassembly for streams (`dm-media`).
7. **Telegram** — paste a `t.me/...` link, resolve public media over plain HTTPS
   (no API key); optional MTProto for private content.
8. **MEGA** — public folder/file links, then full account login.
9. **Polish** — scheduler, clipboard capture, notifications, Safari (requires
   Apple's extension converter).

## Notes

- Downloading DRM-protected content (Netflix, Prime, Spotify, …) is out of scope:
  it is encrypted by design and will not be bypassed.
- Telegram link resolution needs no API credentials for public channels. The
  MTProto client (private chats, saved messages) is optional and needs an
  `api_id`/`api_hash` from <https://my.telegram.org>.
