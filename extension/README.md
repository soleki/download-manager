# Download Manager — Browser Extension

Bridges your browser to the Download Manager desktop app. It can hand off links
and page media (videos, audio, images) to the app's multi-connection downloader,
and optionally take over regular browser downloads.

There are two builds because Chromium and Firefox use different manifest
formats:

| Build      | Browsers                                               |
| ---------- | ------------------------------------------------------ |
| `chromium` | Chrome, Edge, Brave, Opera, Vivaldi, Arc               |
| `firefox`  | Firefox, LibreWolf, Waterfox                           |

Safari uses a different extension format and requires Apple's converter; it is
not included yet.

## Build

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File .\build.ps1
# or, to also produce zip files for distribution:
powershell -NoProfile -ExecutionPolicy Bypass -File .\build.ps1 -Zip
```

Output lands in `dist/chromium` and `dist/firefox`.

The build copies `background.js`, `popup.*`, the chosen manifest, and
`extension/icons/*.png` into each folder. `-Zip` also writes
`dist/download-manager-chromium.zip` and `dist/download-manager-firefox.zip`.

## Install (unpacked)

Start the Desktop app first — the extension talks to `http://127.0.0.1:6801`
(change the port in the popup if needed).

### Chrome / Edge / Brave / Opera / Vivaldi

1. Open the extensions page:
   - Chrome: `chrome://extensions`
   - Edge: `edge://extensions`
   - Brave: `brave://extensions`
   - Opera: `opera://extensions`
   - Vivaldi: `vivaldi://extensions`
2. Enable **Developer mode**.
3. Click **Load unpacked** and select `extension/dist/chromium`.

### Firefox / LibreWolf / Waterfox

The packaged file is `extension/dist/download-manager-firefox.zip`. The
unpacked build is `extension/dist/firefox`.

**Temporary install (works in release Firefox):**

1. Start the desktop app so the local bridge is listening.
2. In Firefox, open `about:debugging#/runtime/this-firefox`.
3. Click **Load Temporary Add-on…**.
4. Select `D:\Download manager\extension\dist\firefox\manifest.json`
   (or any file inside that folder).
5. When Firefox asks for permissions, click **Allow**. The toolbar icon appears.
6. Optional: pin it via the extensions puzzle-piece menu.

Temporary add-ons are removed when Firefox closes. Repeat the steps after a
restart, or use a permanent install below.

**Permanent install:**

- Mozilla signs extensions. Submit `download-manager-firefox.zip` to
  [addons.mozilla.org](https://addons.mozilla.org/developers/) (AMO), or sign it
  locally with
  `npx web-ext sign --source-dir extension/dist/firefox --api-key ... --api-secret ...`.
  Then open the signed `.xpi` in Firefox.
- For local use without signing, install
  [Firefox Developer Edition](https://www.mozilla.org/firefox/developer/) or
  Nightly, open `about:config`, set
  `xpinstall.signatures.required` to `false`, then drag the zip/XPI into a
  Firefox window. Release Firefox ignores that setting.

Firefox requires `browser_specific_settings.gecko.id`; this build uses
`download-manager@local`, so keep it unchanged when re-signing.

## Using it

- **Toolbar popup** — lists media sniffed from the current tab and lets you
  send the page or any item to the app.
- **Right-click menu** — *Download with Download Manager* on a link, video,
  audio, or image.
- **Take over browser downloads** — toggle in the popup. When enabled, browser
  downloads are cancelled and re-sent to the app. Every takeover opens the
  app's IDM-style confirmation dialog (link, filename, category, save folder)
  before the engine starts; nothing is written until you press **Start
  Download**.
- **Telegram and MEGA links** — forwarding a `t.me/...` or `mega.nz/...` link
  opens the app's file picker instead of a plain download.
- **Bridge port** — must match the app's bridge port (default `6801`).

Magnet links and `.torrent` URLs can be pasted straight into the desktop app;
the extension can forward them from a page or link too.

## How the bridge works

The extension's permission set includes `http://127.0.0.1/*` so it can `POST` JSON to
`/add`:

```json
{ "url": "https://example.com/file.iso", "filename": "file.iso" }
```

`filename` is optional. When the browser reports a name derived from the
server's `Content-Disposition` (or a page's `download` attribute), the extension
forwards it so the saved file keeps that name. If the name is only the URL slug,
it is omitted and the app probes the server itself.

The desktop app serves this on a loopback-only HTTP server with permissive CORS,
so the same code path works in Chromium and Firefox without native messaging.
Requests from non-extension web origins are rejected with `403`. A successful
`POST /add` now queues the download and returns nothing until the user confirms
it in the app dialog.

## Troubleshooting

- **"Could not reach the app"** — make sure the desktop app is running and the
  port matches.
- **Media list empty** — some players load segments dynamically; play the video
  briefly, then reopen the popup. DRM streams (Netflix, Prime Video, Spotify)
  cannot be captured.
- **Firefox doesn't respond** — reload the temporary add-on after rebuilding.
