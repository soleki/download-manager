// Popup for both the Chromium and Firefox builds.
const api = globalThis.browser ?? globalThis.chrome;
const isFirefox = typeof globalThis.browser !== "undefined";

/**
 * Promise wrapper that works with both callback and promise based APIs.
 * `call(api.storage.local, "get", defaults)` binds the method first, which is
 * required because passing a bare namespace object is not callable.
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

/** Send a message to the background worker and await its reply. */
function sendMessage(message) {
  if (isFirefox) return api.runtime.sendMessage(message);
  return new Promise((resolve, reject) => {
    api.runtime.sendMessage(message, (response) => {
      const err = api.runtime.lastError;
      if (err) reject(new Error(err.message));
      else resolve(response);
    });
  });
}

const els = {
  tabUrl: document.getElementById("tab-url"),
  sendPage: document.getElementById("send-page"),
  status: document.getElementById("status"),
  media: document.getElementById("media"),
  port: document.getElementById("port"),
  intercept: document.getElementById("intercept"),
  overlay: document.getElementById("overlay"),
};

let tabUrl = "";

function setStatus(text, kind) {
  els.status.textContent = text || "";
  els.status.className = "status" + (kind ? ` ${kind}` : "");
}

function fileName(url) {
  try {
    const parsed = new URL(url);
    const last = parsed.pathname.split("/").filter(Boolean).pop();
    return decodeURIComponent(last || parsed.hostname);
  } catch {
    return url;
  }
}

function extensionOf(url) {
  try {
    const path = new URL(url).pathname;
    const match = /\.([a-z0-9]+)$/i.exec(path);
    return match ? match[1].toUpperCase() : "FILE";
  } catch {
    return "FILE";
  }
}

function renderMedia(urls) {
  els.media.textContent = "";

  if (!urls.length) {
    const empty = document.createElement("li");
    empty.className = "none";
    empty.textContent = "No media found on this page.";
    els.media.appendChild(empty);
    return;
  }

  for (const url of urls) {
    const item = document.createElement("li");

    const kind = document.createElement("span");
    kind.className = "kind";
    kind.textContent = extensionOf(url);

    const name = document.createElement("span");
    name.className = "name";
    name.textContent = fileName(url);
    name.title = url;

    const button = document.createElement("button");
    button.type = "button";
    button.textContent = "Download";
    button.addEventListener("click", () => sendUrl(url, button));

    item.append(kind, name, button);
    els.media.appendChild(item);
  }
}

async function sendUrl(url, button) {
  if (!/^(https?|magnet):/i.test(url)) {
    setStatus("Only http(s) and magnet links are supported.", "bad");
    return;
  }

  const label = button ? button.textContent : "";
  if (button) {
    button.disabled = true;
    button.textContent = "Sending…";
  }
  setStatus("Sending to the desktop app…");

  try {
    const reply = await sendMessage({ type: "send", url });
    if (!reply || !reply.ok) {
      throw new Error((reply && reply.error) || "no response");
    }
    setStatus("Sent to Download Manager.", "ok");
  } catch (err) {
    setStatus(`Could not reach the app. Is it running? (${err})`, "bad");
  } finally {
    if (button) {
      button.disabled = false;
      button.textContent = label;
    }
  }
}

async function sendThisPage() {
  if (!tabUrl) {
    setStatus("No active tab.", "bad");
    return;
  }
  await sendUrl(tabUrl, els.sendPage);
}

async function loadMedia() {
  try {
    const reply = await sendMessage({ type: "media" });
    if (!reply || !reply.ok) {
      renderMedia([]);
      return;
    }
    if (reply.tabUrl) {
      tabUrl = reply.tabUrl;
      els.tabUrl.textContent = tabUrl;
      els.tabUrl.title = tabUrl;
    }
    renderMedia(reply.urls || []);
  } catch {
    renderMedia([]);
  }
}

async function loadSettings() {
  const defaults = {
    bridgePort: 6801,
    interceptDownloads: true,
    showOverlay: false,
  };
  try {
    const stored = await call(api.storage.local, "get", defaults);
    const settings = { ...defaults, ...(stored || {}) };
    els.port.value = settings.bridgePort;
    els.intercept.checked = settings.interceptDownloads !== false;
    els.overlay.checked = settings.showOverlay === true;
  } catch {
    els.port.value = defaults.bridgePort;
    els.intercept.checked = true;
    els.overlay.checked = false;
  }
}

async function savePort() {
  const parsed = Number.parseInt(els.port.value, 10);
  const port = Number.isFinite(parsed) ? Math.min(65535, Math.max(1, parsed)) : 6801;
  els.port.value = port;
  await call(api.storage.local, "set", { bridgePort: port });
  setStatus(`Bridge port set to ${port}.`, "ok");
}

async function saveIntercept() {
  await call(api.storage.local, "set", { interceptDownloads: els.intercept.checked });
}

async function saveOverlay() {
  await call(api.storage.local, "set", { showOverlay: els.overlay.checked });
}

els.sendPage.addEventListener("click", sendThisPage);
els.port.addEventListener("change", () => {
  savePort().catch(() => setStatus("Could not save the port.", "bad"));
});
els.intercept.addEventListener("change", () => {
  saveIntercept().catch(() => setStatus("Could not save the setting.", "bad"));
});
els.overlay.addEventListener("change", () => {
  saveOverlay().catch(() => setStatus("Could not save the setting.", "bad"));
});

(async function init() {
  await loadSettings();

  try {
    const tabs = await call(api.tabs, "query", { active: true, currentWindow: true });
    const tab = tabs && tabs[0];
    if (tab && tab.url) {
      tabUrl = tab.url;
      els.tabUrl.textContent = tabUrl;
      els.tabUrl.title = tabUrl;
    }
  } catch {
    els.tabUrl.textContent = "Unknown tab";
  }

  loadMedia();
})();
