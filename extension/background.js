// Shared by the Chromium and Firefox builds.
const api = globalThis.browser ?? globalThis.chrome;
const isFirefox = typeof globalThis.browser !== "undefined";

/**
 * Promise wrapper that works with both callback and promise based APIs.
 * `call(api.downloads, "cancel", id)` binds the method to its namespace before
 * invoking it; passing a bare namespace object to the API is a TypeError.
 */
function call(target, method, ...args) {
  const fn = typeof method === "string" ? target && target[method] : method;
  if (typeof fn !== "function") {
    return Promise.reject(new TypeError(`Unknown API method: ${method}`));
  }
  const bound = fn.bind(target);
  if (isFirefox) return Promise.resolve(bound(...args));
  return new Promise((resolve, reject) => {
    bound(...args, (result) => {
      const err = api.runtime.lastError;
      if (err) reject(new Error(err.message));
      else resolve(result);
    });
  });
}

const MEDIA_RE =
  /\.(mp4|m4v|webm|mkv|mov|avi|flv|ts|m3u8|mpd|mp3|m4a|aac|flac|wav|ogg|opus|jpg|jpeg|png|gif|webp|avif|bmp|svg)(\?|#|$)/i;

const mediaByTab = new Map();

async function getSettings() {
  // Taking over downloads is the point of the extension, so it is on by
  // default. The popup still lets the user turn it off.
  const defaults = { bridgePort: 6801, interceptDownloads: true };
  try {
    const stored = await call(api.storage.local, "get", defaults);
    const merged = { ...defaults, ...(stored || {}) };
    return { ...merged, intercept: merged.interceptDownloads !== false };
  } catch {
    return { ...defaults, intercept: true };
  }
}

/** Extract a usable server-provided name from a downloads API item. */
function suggestedName(item, url) {
  const raw = item && item.filename;
  if (!raw) return undefined;
  // The API may expose an absolute path; keep only the final segment.
  const base = String(raw).split(/[\\/]/).pop() || "";
  if (!base || /^unconfirmed/i.test(base)) return undefined;
  if (/\.(crdownload|part|tmp|download)$/i.test(base)) return undefined;
  // Require a real extension so the app engine can still probe for a better name.
  if (!/\.[a-z0-9]{1,12}$/i.test(base)) return undefined;

  // If the browser only echoed the URL slug, let the app probe the server's
  // Content-Disposition (which may be a much nicer name) and infer extensions.
  let fromUrl = "";
  try {
    const path = new URL(url).pathname;
    fromUrl = decodeURIComponent(path.split("/").pop() || "");
  } catch {
    /* relative or unusual URL */
  }
  if (fromUrl && fromUrl.toLowerCase() === base.toLowerCase()) return undefined;
  return base;
}

async function sendToApp(url, filename) {
  const { bridgePort } = await getSettings();
  const body = { url };
  // Chromium derives this from Content-Disposition, so prefer the server's name.
  if (filename && typeof filename === "string") body.filename = filename;
  const response = await fetch(`http://127.0.0.1:${bridgePort}/add`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(body),
  });
  if (!response.ok) {
    const text = await response.text().catch(() => "");
    throw new Error(`Download Manager returned ${response.status}${text ? `: ${text}` : ""}`);
  }
  return response.json().catch(() => ({}));
}

function flashBadge(ok) {
  try {
    api.action.setBadgeBackgroundColor({ color: ok ? "#10b981" : "#ef4444" });
    api.action.setBadgeText({ text: ok ? "✓" : "!" });
    setTimeout(() => api.action.setBadgeText({ text: "" }), 2500);
  } catch {
    /* badge is best-effort */
  }
}

function rememberMedia(tabId, url) {
  let set = mediaByTab.get(tabId);
  if (!set) {
    set = new Set();
    mediaByTab.set(tabId, set);
  }
  if (set.size < 100) set.add(url);
}

function createMenus() {
  const create = () => {
    try {
      api.contextMenus.create({
        id: "dm-download",
        title: "Download with Download Manager",
        contexts: ["link", "video", "audio", "image"],
      });
    } catch (err) {
      console.warn("contextMenus.create failed", err);
    }
  };

  if (isFirefox) {
    api.contextMenus.removeAll().then(create).catch(create);
  } else {
    api.contextMenus.removeAll(() => {
      void api.runtime.lastError;
      create();
    });
  }
}

api.runtime.onInstalled.addListener(createMenus);
api.runtime.onStartup.addListener(createMenus);

api.contextMenus.onClicked.addListener((info) => {
  const url = info.linkUrl || info.srcUrl || info.pageUrl;
  if (!url) return;
  sendToApp(url)
    .then(() => flashBadge(true))
    .catch((err) => {
      console.warn("send failed", err);
      flashBadge(false);
    });
});

// Optionally take over regular browser downloads.
api.downloads.onCreated.addListener(async (item) => {
  const { intercept } = await getSettings();
  if (!intercept || !item || item.id == null) return;
  const url = item.finalUrl || item.url;
  if (!/^https?:\/\//i.test(url)) return;

  try {
    await call(api.downloads, "cancel", item.id);
  } catch {
    /* already finished */
  }
  try {
    await call(api.downloads, "erase", { id: item.id });
  } catch {
    /* ignore */
  }

  sendToApp(url, suggestedName(item, url))
    .then(() => flashBadge(true))
    .catch(() => flashBadge(false));
});

// Observe media requests so the popup can offer them.
api.webRequest.onBeforeRequest.addListener(
  (details) => {
    if (details.tabId < 0) return;
    if (!/^https?:\/\//i.test(details.url)) return;
    if (details.type !== "media" && !MEDIA_RE.test(details.url)) return;
    rememberMedia(details.tabId, details.url);
  },
  {
    urls: ["<all_urls>"],
    types: ["media", "object", "xmlhttprequest", "other"],
  },
);

api.tabs.onRemoved.addListener((tabId) => mediaByTab.delete(tabId));

/** Injected into the page; must be self-contained. */
function collectMedia() {
  const re =
    /\.(mp4|m4v|webm|mkv|mov|avi|flv|ts|m3u8|mpd|mp3|m4a|aac|flac|wav|ogg|opus|jpg|jpeg|png|gif|webp|avif|bmp|svg)(\?|#|$)/i;
  const urls = new Set();

  const add = (value) => {
    if (!value || typeof value !== "string") return;
    try {
      const parsed = new URL(value, document.baseURI);
      if (/^https?:$/i.test(parsed.protocol)) urls.add(parsed.href);
    } catch {
      /* ignore malformed URLs */
    }
  };

  document.querySelectorAll("video, audio, source, img").forEach((element) => {
    const candidates = [
      element.currentSrc,
      element.src,
      element.getAttribute("data-src"),
      element.getAttribute("data-original"),
      element.getAttribute("data-lazy-src"),
      element.getAttribute("srcset"),
    ];
    for (const value of candidates) {
      if (!value) continue;
      // srcset is a comma separated list of "url size" pairs.
      for (const part of String(value).split(",")) {
        const candidate = part.trim().split(/\s+/)[0];
        if (candidate && re.test(candidate)) add(candidate);
      }
    }
  });

  // Image and video viewers expose the real media only through metadata. This
  // is what turns "file page -> HTML" downloads into the actual image.
  document
    .querySelectorAll(
      'meta[property="og:image"],meta[property="og:image:url"],' +
        'meta[property="og:image:secure_url"],meta[name="twitter:image"],' +
        'meta[name="twitter:image:src"],meta[property="og:video"],' +
        'meta[property="og:video:url"],meta[property="og:video:secure_url"],' +
        'meta[name="twitter:player:stream"],link[rel="image_src"]',
    )
    .forEach((element) => {
      const value = element.getAttribute("content") || element.getAttribute("href");
      if (value) add(value);
    });

  try {
    for (const entry of performance.getEntriesByType("resource")) {
      if (re.test(entry.name)) urls.add(entry.name);
    }
  } catch {
    /* performance API unavailable */
  }

  return Array.from(urls).slice(0, 80);
}

async function scanTab(tabId) {
  try {
    const results = await call(api.scripting, "executeScript", {
      target: { tabId },
      func: collectMedia,
    });
    if (!Array.isArray(results)) return [];
    return results.flatMap((entry) =>
      Array.isArray(entry && entry.result) ? entry.result : [],
    );
  } catch {
    return [];
  }
}

async function mediaForActiveTab() {
  const tabs = await call(api.tabs, "query", {
    active: true,
    currentWindow: true,
  });
  const tab = tabs && tabs[0];
  if (!tab || tab.id == null) return { urls: [], tabUrl: "" };

  const sniffed = Array.from(mediaByTab.get(tab.id) ?? []);
  const scanned = await scanTab(tab.id);
  const urls = Array.from(new Set([...sniffed, ...scanned])).slice(0, 60);
  return { urls, tabUrl: tab.url || "" };
}

api.runtime.onMessage.addListener((message, sender, sendResponse) => {
  if (!message || typeof message.type !== "string") return false;

  if (message.type === "send") {
    const reply = sendToApp(message.url, message.filename)
      .then((view) => ({ ok: true, view }))
      .catch((err) => ({ ok: false, error: String(err) }));
    // Firefox resolves the listener through the returned Promise; Chromium
    // needs `true` plus an explicit sendResponse call.
    if (isFirefox) return reply;
    reply.then(sendResponse);
    return true;
  }

  if (message.type === "send-media") {
    const tabId = sender && sender.tab ? sender.tab.id : undefined;
    let url = "";
    const pageUrl =
      typeof message.pageUrl === "string" && /^https?:\/\//i.test(message.pageUrl)
        ? message.pageUrl
        : "";
    // These sites need yt-dlp's extractor. Their network URLs are often
    // video-only streams or blob fragments, so always hand the page over.
    const videoPage =
      /(^|\.)(youtube\.com|youtu\.be|facebook\.com|fb\.watch|instagram\.com)$/i.test(
        (() => {
          try {
            return new URL(pageUrl).hostname;
          } catch {
            return "";
          }
        })(),
      );
    if (!videoPage && typeof message.mediaUrl === "string" && /^https?:\/\//i.test(message.mediaUrl)) {
      url = message.mediaUrl;
    }
    if (!url && !videoPage && tabId != null) {
      const sniffed = Array.from(mediaByTab.get(tabId) ?? []);
      // Prefer real video containers over thumbnails or tracker beacons.
      url =
        sniffed.find((item) => /\.(mp4|m4v|webm|mkv|mov|ts|m3u8|mpd)(\?|#|$)/i.test(item)) ||
        sniffed.find((item) => MEDIA_RE.test(item)) ||
        "";
    }
    if (!url && pageUrl) {
      url = pageUrl;
    }

    const reply = (!url
      ? Promise.resolve({ ok: false, error: "No downloadable media URL found" })
      : sendToApp(url)
          .then((view) => ({ ok: true, view }))
          .catch((err) => ({ ok: false, error: String(err) }))
    ).then((result) => {
      flashBadge(Boolean(result && result.ok));
      return result;
    });

    if (isFirefox) return reply;
    reply.then(sendResponse);
    return true;
  }

  if (message.type === "media") {
    const reply = mediaForActiveTab()
      .then((data) => ({ ok: true, ...data }))
      .catch((err) => ({ ok: false, error: String(err) }));
    if (isFirefox) return reply;
    reply.then(sendResponse);
    return true;
  }

  return false;
});
