# Download Manager

An all-in-one download manager written in Rust: multi-connection downloads with
pause/resume, browser integration, and site-specific importers.

## Status

**Milestone 1 — download engine: done.** A standalone, UI-agnostic crate
(`crates/dm-engine`) that does segmented HTTP(S) downloads with resumable state.

## Architecture

| Crate | Responsibility |
|---|---|
| `dm-engine` | Segmented HTTP(S) engine: parallel connections, Range requests, retry/backoff, pause/resume, rate limiting, SHA-256 verification. **Built.** |
| `dm-store` *(planned)* | SQLite persistence for the queue, jobs and history. |
| `dm-server` *(planned)* | Local axum HTTP + WebSocket API used by the UI and browser extension. |
| `dm-native-host` *(planned)* | Browser native-messaging bridge (stdio, length-prefixed JSON). |
| `dm-media` *(planned)* | Media sniffing helpers, HLS/DASH (`m3u8`/`mpd`) parsing, yt-dlp bridge. |
| `dm-telegram` *(planned)* | Telegram link resolver (public `t.me` links, no API key) and optional MTProto via `grammers`. |
| `dm-mega` *(planned)* | MEGA public-link resolver + MEGA API client with client-side crypto. |
| `app` *(planned)* | Tauri v2 desktop UI (React). |
| `extension` *(planned)* | MV3 extension for Chrome/Edge/Brave + Firefox variant. |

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
```

## Roadmap

1. **Engine** — done.
2. **Store + server + minimal UI** — queue, history, live progress.
3. **Browser extension + native host** — intercept downloads, context menu,
   media sniffing (`.mp4`, `.m3u8`, `.mpd`, images).
4. **HLS/DASH** — segment reassembly for streams.
5. **Telegram** — paste a `t.me/...` link, resolve public media over plain HTTPS
   (no API key); optional MTProto for private content.
6. **MEGA** — public folder/file links, then full account login.
7. **Polish** — scheduler, categories, clipboard capture, notifications.

## Notes

- Downloading DRM-protected content (Netflix, Prime, Spotify, …) is out of scope:
  it is encrypted by design and will not be bypassed.
- Telegram link resolution needs no API credentials for public channels. The
  MTProto client (private chats, saved messages) is optional and needs an
  `api_id`/`api_hash` from <https://my.telegram.org>.
