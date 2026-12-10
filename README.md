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

**Milestone 5 — browser-grade downloads: done.** Tabbed embedded browser,
engine-level ad/popup blocking on Windows, an editable IDM-style confirmation
dialog for every download, Telegram and MEGA link pickers, and native reveal
in the file manager.

**Milestone 6 — accounts, albums, and bookmarks: done.** Telegram album
resolution (photo + video siblings), in-app Telegram login (QR, phone code,
or Telegram Desktop import), hidden `tdln` console windows, a bookmark bar in
the embedded browser, substantially expanded Brave-style cosmetic and network
ad blocking, and rebuilt Chromium/Firefox extension packages.

**Milestone 7 — IDM-style download flow: done.** One-click downloads that start
immediately with live progress, an IDM-style quality picker for video pages
(every resolution plus MP3, with file sizes), duplicate-name warnings that save
as `name (1).ext`, cancel-and-delete for partial files, YouTube search-box focus
fixes in the embedded browser, and an in-app GitHub release update check.

## Install

Download the newest files from
[**github.com/soleki/download-manager/releases**](https://github.com/soleki/download-manager/releases):

- **Windows (portable):** `download-manager-windows-x64.zip` — unzip anywhere
  and run `download-manager.exe`. It is a single self-contained executable:
  the Telegram (`tdln`), video (`yt-dlp`), and stream-merging (`ffmpeg`)
  helpers are embedded inside it and unpacked to the app-data folder on
  first use. Nothing else needs to sit next to the exe or on `PATH`.
- **Chromium extension (Chrome, Edge, Brave, Opera, Vivaldi, Arc):**
  1. Unzip `download-manager-chromium.zip`.
  2. Open `chrome://extensions`, `edge://extensions`, or `brave://extensions`.
  3. Turn on **Developer mode** (top-right).
  4. Click **Load unpacked** and select the unzipped folder (the one containing
     `manifest.json`).
  5. Pin **Download Manager Bridge** from the puzzle-piece menu.
- **Firefox extension:** unzip `download-manager-firefox.zip`, open
  `about:debugging#/runtime/this-firefox`, click **Load Temporary Add-on**, and
  pick `manifest.json` inside the folder. Normal Firefox cannot permanently
  install unsigned add-ons; use the temporary add-on, sign it with the free AMO
  keys via [`extension/sign-firefox.ps1`](extension/sign-firefox.ps1), or use
  Developer Edition/Nightly. Full steps:
  [`extension/README.md`](extension/README.md#firefox--librewolf--waterfox).

The desktop app must be running for the extension to send downloads; the popup
shows whether the local bridge on port `6801` is reachable.

## Updates

Once installed, the app checks the latest GitHub release on launch and every six
hours. **Nothing is shown when you are up to date.** When a newer tag exists, an
**Update vX.Y.Z** button appears in the top bar next to **Browse**; clicking it
opens **Settings → Updates**, where **Download & install update** fetches the
new exe from the release, swaps it in place, and restarts the app — no browser
trip needed. (A **Release page** button remains as a fallback.) You can also
open **Settings → Updates** at any time to see your current version and run
**Check for updates** manually.

Update checks are read-only; nothing is downloaded until you click
**Download & install update**.

## Settings

Open **Settings** (the gear next to **Browse**) to change:

- **Appearance** — six accent colors. The choice applies immediately to the main
  window, download prompts, the built-in browser, and the Telegram/MEGA pickers.
- **Start with Windows** — adds or removes the per-user startup entry. When it is
  on, Windows launches the app minimized in the notification area instead of
  showing the window.
- **Updates** — current version, **Check for updates**, in-app
  **Download & install update** when a newer version exists, and a
  release-page fallback button.

The app now keeps a tray icon while it is running. Closing the main window hides
it to the tray; use the tray icon to reopen it, or choose **Quit** from the tray
menu to exit completely. Double-clicking the exe while the app is hidden focuses
the existing window.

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
| `dm-telegram` | Telegram post/album resolver and downloader. Uses the `tdln` (TDL Next) binary for Telegram API access and supports multiple selected files. **Built.** |
| `dm-mega` | MEGA public-link resolver + MEGA API client with client-side crypto, folder listing, and multi-file download. **Built.** |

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

The app opens on a unified **History** list. Active downloads and completed
files share one IDM-style table sorted oldest → newest, so new downloads appear
at the bottom. Every row shows size, status, progress, time left, and a category
(video, audio, image, document, compressed, program, torrent, other). Each row
can open the file, reveal it in its folder, or remove it from history. History
is stored as `history.json` beside `settings.json`, capped at 2000 entries, and
updated as downloads finish.

Reveal uses the platform's native selection command: `explorer /select,` on
Windows, `open -R` on macOS, and the first available of
`nautilus --select`, `dolphin --select`, `thunar`, `nemo`, or `caja` on Linux.

### Confirmation dialog

Browser downloads, extension downloads, typed URLs, and Telegram/MEGA files
open an IDM-style dialog with the real server filename, size, category, and an
editable **Save to** folder. Direct files start automatically as soon as the
probe resolves, and the dialog turns into a live progress view (bytes, percent,
speed, and time left) without a second interaction.

- **Video pages** wait for a quality choice: every resolution yt-dlp found plus
  an MP3 row, each with its size (estimated sizes are marked `~`). The picker
  prefers direct DASH streams, so the row shows the video stream size YouTube
  reports as well as the combined total after the audio track is added. The
  filename extension follows the selected format.
- **Duplicate names** show a warning and the exact name that will be used
  (`name (1).ext`). **Download anyway** proceeds; the original file is kept.
- **Cancel** stops the transfer but keeps the job row and its partial or
  finished format files. Nothing is deleted until you remove the job from the
  main window and confirm the file deletion.
- Closing the dialog with **X** or **Escape** only hides it; the transfer keeps
  running and can be reopened from the main window.
- When the transfer finishes the dialog shows the saved path and closes itself.

Queued downloads are shown one at a time with a counter. If the server rejects a
ranged probe (many do), the app starts a normal download anyway instead of
reporting a dead end.

### Built-in browser

Click **Browse** to open the embedded browser. It supports multiple tabs: the
tabs sit on the left, the **+** button follows the last tab (Brave-style), and
the settings gear sits at the far right. **+** appends a new tab at the end of
the strip. New tabs open on a blank page by default; set a home page (for
example `https://google.com`) from the gear menu. Plain-text address-bar input
searches Google.

Downloads started in the browser are cancelled in the webview and routed into
the app engine (history source `browser`), so progress, resume, and the chosen
folder behave like any other job. The external page webviews have no Tauri IPC
capability; only the trusted browser chrome (`browser-chrome`) can call the app.
Pages that require the browser's login cookies may still fail for authenticated
downloads, because the engine fetches with its own HTTP client.

#### Ad and popup blocking

On Windows, each browser tab installs a WebView2 `WebResourceRequested` filter
that answers blocked requests with an empty `204`, plus a
`NewWindowRequested` handler that only promotes user-initiated http(s) popups to
an app tab and silently drops scripted popups. A cosmetic CSS/JS filter runs on
every platform. Top-level navigations are only blocked when the host itself is
on the blocklist, so tracking parameters such as `utm_source` never take down a
normal page.

macOS and Linux currently get cosmetic filtering and host-level navigation
blocking only; WKWebView/WebKitGTK do not expose the same request interception
through Tauri. This is a platform limitation, not a missing URL list.

### Telegram and MEGA links

Pasting a `t.me/...` or `mega.nz/...` link into the app, the address bar, or a
browser download diverts to a picker instead of starting a download. The picker
lists the files found in the link, lets you select which ones to fetch, and
chooses one destination folder. Completed files are added to History with source
`telegram` or `mega`.

Telegram support uses the `tdln` (TDL Next) binary, which implements the
Telegram MTProto protocol (login, chat export, media download). The release
build embeds it inside the executable and unpacks it to the app-data `bin`
folder at startup; source builds look for it next to the app, in
`telegram download/`, in the app-data `bin`, or on `PATH`. Use the Telegram
login commands for private content; public posts work anonymously. Transient
Telegram disconnects are retried automatically. Public MEGA file and folder
links work without an account.

MEGA support is implemented natively in Rust (`dm-mega`): it talks to the MEGA
API and performs the same client-side AES key/attribute/content decryption used
by MegaBasterd, so no Java runtime or `.jar` is needed at runtime.

Both pickers report live progress, speed, and time remaining while files are
being fetched. MEGA writes its `.part` file progressively, and Telegram's
preallocated files are measured through the `tdln` process write counters.

### YouTube, Facebook, Instagram, and video pages

Video links (and the download button the embedded browser/extension overlays on
media) run through `yt-dlp`, which handles site extractors, playlists, and
separate video/audio streams. The release exe embeds `yt-dlp.exe` and
`ffmpeg.exe` and unpacks them to the app data `bin` folder on first use; the
app also checks next to the executable and `PATH`, and (in source builds)
downloads `yt-dlp` (and a static `ffmpeg`) from the official sources on first
use when neither is present. With `ffmpeg` the separate video and audio
streams are merged to MP4; without it only the audio track can be offered,
and the picker says so. Downloads use ranged chunks, which avoids YouTube's
per-connection throttling and is several times faster than a single long
request. Video jobs show progress, speed, and ETA, support pause/resume, and
appear in History with source `video`. The extension's floating video button
is off by default and can be enabled from its popup.

Direct media URLs still use the segmented HTTP engine. Streams that return an
HTML page (expired links, file-viewer pages, ad redirects) are rejected instead
of being saved as a broken `.html` file.

The app also opens a loopback bridge on `127.0.0.1:6801` for the browser
extension:

| Endpoint | Purpose |
|---|---|
| `GET /health` | Liveness check, returns `ok`. |
| `GET /jobs` | Snapshot of the current queue (debugging/tooling). |
| `POST /add` | Queue a download for the confirmation dialog: `{ "url": "...", "connections": 8, "filename": "optional" }`. Telegram/MEGA links open their picker instead. |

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
7. **Telegram** — done: `t.me/...` links open a file picker and download through
   `tdln`.
8. **MEGA** — done: public file/folder links open a picker with multi-select.
9. **Polish** — scheduler, clipboard capture, notifications, Safari (requires
   Apple's extension converter).

## Notes

- Downloading DRM-protected content (Netflix, Prime, Spotify, …) is out of scope:
  it is encrypted by design and will not be bypassed.
- Telegram support requires the `tdln` binary; public MEGA links need no
  account. Telegram downloads use `tdln` rather than the HTTP engine, so they do
  not support segmented resume inside the app (the picker reports completion and
  adds the files to History). A dropped Telegram connection is retried up to
  three times before the picker shows an error.
- Telegram media extraction relies on `tdln` chat export. Files that expose no
  direct URL and no `tdln` login are skipped rather than guessed.
