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

Release Firefox only installs add-ons signed by Mozilla. Loading the folder
directly therefore shows **“This add-on could not be installed because it
appears to be corrupt”** or **“…cannot be verified”**. Pick one of the three
options below.

#### Option A — Temporary install (no accounts, works in normal Firefox)

This is the quickest path. Firefox keeps the add-on until it is closed.

1. Start the desktop app so the local bridge is listening.
2. In Firefox, open `about:debugging#/runtime/this-firefox`.
3. Click **Load Temporary Add-on…**.
4. Select `extension/dist/firefox/manifest.json` (or any file inside that
   folder).
5. When Firefox asks for permissions, click **Allow**. The toolbar icon appears.
6. Optional: pin it via the extensions puzzle-piece menu.

After restarting Firefox, repeat steps 2–4. The extension keeps its settings,
so this takes only a few seconds.

#### Option B — Sign it yourself (permanent, free)

Mozilla signs add-ons for free, including *unlisted* ones that never appear in
the public gallery.

1. Create the build: `powershell -File .\build.ps1` (from `extension/`).
2. Get API keys at
   [addons.mozilla.org/developers/addon/api/key](https://addons.mozilla.org/developers/addon/api/key/).
3. Run the helper in this folder:

   ```powershell
   $env:AMO_JWT_ISSUER = "user:123456:789"
   $env:AMO_JWT_SECRET = "0123456789abcdef..."
   powershell -NoProfile -ExecutionPolicy Bypass -File .\sign-firefox.ps1
   ```

   Or call web-ext directly:

   ```powershell
   npx --yes web-ext sign --source-dir dist/firefox --artifacts-dir dist/signed `
     --api-key $env:AMO_JWT_ISSUER --api-secret $env:AMO_JWT_SECRET --channel unlisted
   ```

4. Open the resulting `dist/signed/*.xpi` in Firefox and confirm the install.
   It now survives restarts and updates.

#### Option C — Developer Edition / Nightly (no signing)

Release Firefox ignores `xpinstall.signatures.required`. Developer Edition and
Nightly honour it:

1. Install [Firefox Developer Edition](https://www.mozilla.org/firefox/developer/)
   or Nightly.
2. Open `about:config` and set `xpinstall.signatures.required` to `false`.
3. Go to `about:addons` → gear icon → **Install Add-on From File…** and choose
   `extension/dist/download-manager-firefox.zip`.

Firefox requires `browser_specific_settings.gecko.id`; this build uses
`download-manager@local`, so keep it unchanged when re-signing.

## Using it

- **Toolbar popup** — lists media sniffed from the current tab and lets you
  send the page or any item to the app.
- **Right-click menu** — *Download with Download Manager* on a link, video,
  audio, or image.
- **Take over browser downloads** — enabled by default; toggle it in the popup
  if you want Firefox/Chrome to handle downloads itself. When enabled, browser
  downloads are cancelled and re-sent to the app. Every takeover opens the
  app's IDM-style confirmation dialog (link, filename, category, save folder)
  before the engine starts; nothing is written until you press **Start
  Download**.
- **Video download button** — off by default. Turn on **Show download button
  on videos** in the popup if you want the small dark button in the top-right
  corner of a playing (or hovered) video. Click it to send the direct media URL
  to the app. If the page hides the real stream URL, the page URL is sent
  instead and the app probes it. The right-click menu and the popup's media list
  work whether or not this button is shown.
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
- **Firefox still downloads files itself** — open the extension popup and check
  **Take over browser downloads**. It is on for new installs, but an older stored
  setting may keep it off. Also confirm the add-on's permission prompt included
  *Download files and read or modify the browser's download history*; if not,
  remove and reload the add-on, then allow it.
- **Firefox doesn't respond** — reload the temporary add-on after rebuilding.
- **No video button** — it is hidden by default. Open the popup and enable
  **Show download button on videos**. When enabled, it appears only for
  `<video>` elements that are playing or hovered, and only in the top-level page
  or iframes the browser exposes. Refresh after installing or updating the
  extension.
