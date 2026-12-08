// Adds an IDM-style download button to videos that are playing on any page.
(() => {
  if (window.__dmVideoOverlayInstalled) return;
  window.__dmVideoOverlayInstalled = true;

  const api = globalThis.browser ?? globalThis.chrome;
  const isFirefox = typeof globalThis.browser !== "undefined";
  const DIRECT_MEDIA =
    /\.(mp4|m4v|webm|mkv|mov|avi|flv|ts|m3u8|mpd|mp3|m4a|aac|flac|wav|ogg|opus)(\?|#|$)/i;
  const HOST_ID = "__dm_video_overlay_host";

  let host = null;
  let button = null;
  let activeVideo = null;
  let hoverVideo = null;
  const bound = new WeakSet();
  let resetTimer = null;
  // Hidden by default: most people use the toolbar popup or the right-click
  // menu. The popup can turn the floating button back on.
  let overlayEnabled = false;

  const ICON_DOWNLOAD =
    '<svg viewBox="0 0 24 24" width="20" height="20" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M12 3v11"/><path d="m7 10 5 5 5-5"/><path d="M5 21h14"/></svg>';
  const ICON_CHECK =
    '<svg viewBox="0 0 24 24" width="20" height="20" fill="none" stroke="currentColor" stroke-width="2.5" stroke-linecap="round" stroke-linejoin="round"><path d="m5 13 4 4L19 7"/></svg>';

  function buildUi() {
    if (!overlayEnabled) return;
    if (host && host.isConnected) return;
    host = document.createElement("div");
    host.id = HOST_ID;
    host.style.cssText =
      "position:fixed;inset:0;pointer-events:none;z-index:2147483647;";
    const parent = document.documentElement || document.body;
    if (!parent) return;
    parent.appendChild(host);

    const shadow = host.attachShadow({ mode: "open" });
    shadow.innerHTML =
      "<style>" +
      "button{position:fixed;display:none;align-items:center;justify-content:center;" +
      "width:38px;height:38px;padding:0;border-radius:10px;border:1px solid rgba(255,255,255,.28);" +
      "background:rgba(15,23,42,.82);color:#fff;cursor:pointer;pointer-events:auto;" +
      "box-shadow:0 8px 24px rgba(0,0,0,.38);backdrop-filter:blur(8px);" +
      "transition:background .15s,transform .15s;font:600 12px/1 system-ui,sans-serif;}" +
      "button:hover{background:#2563eb;transform:translateY(-1px);}" +
      "button:disabled{cursor:default;opacity:.9;}" +
      "</style><button type=\"button\" title=\"Download with Download Manager\" aria-label=\"Download with Download Manager\">" +
      ICON_DOWNLOAD +
      "</button>";
    button = shadow.querySelector("button");
    button.addEventListener("click", onClick, true);
  }

  function sendToApp(mediaUrl, pageUrl) {
    const message = {
      type: "send-media",
      mediaUrl: mediaUrl || "",
      pageUrl: pageUrl || location.href,
    };

    try {
      if (isFirefox) {
        return api.runtime.sendMessage(message).then(
          (reply) => Boolean(reply && reply.ok),
          () => false,
        );
      }
      return new Promise((resolve) => {
        api.runtime.sendMessage(message, (reply) => {
          void api.runtime.lastError;
          resolve(Boolean(reply && reply.ok));
        });
      });
    } catch {
      return Promise.resolve(false);
    }
  }

  function directUrl(video) {
    const candidates = [video.currentSrc, video.src];
    for (const source of video.querySelectorAll("source")) {
      candidates.push(source.src);
    }
    candidates.push(video.getAttribute("data-src"));

    for (const value of candidates) {
      if (value && /^https?:\/\//i.test(value) && DIRECT_MEDIA.test(value)) {
        return value;
      }
    }
    return "";
  }

  function isVideoSite() {
    return /(^|\.)(youtube\.com|youtu\.be|facebook\.com|fb\.watch|instagram\.com)$/i.test(
      location.hostname,
    );
  }

  function onClick(event) {
    event.preventDefault();
    event.stopPropagation();
    if (!activeVideo || button.disabled) return;

    button.disabled = true;
    if (resetTimer) clearTimeout(resetTimer);
    // These hosts need the page URL so the desktop app can resolve a proper
    // video stream instead of a short-lived media fragment.
    const mediaUrl = isVideoSite() ? "" : directUrl(activeVideo);

    sendToApp(mediaUrl, location.href).then((ok) => {
      button.innerHTML = ok ? ICON_CHECK : ICON_DOWNLOAD;
      button.title = ok
        ? "Sent to Download Manager"
        : "Could not reach Download Manager";
      resetTimer = setTimeout(() => {
        button.innerHTML = ICON_DOWNLOAD;
        button.title = "Download with Download Manager";
        button.disabled = false;
      }, 1400);
    });
  }

  function updatePosition() {
    if (!overlayEnabled) {
      if (button) button.style.display = "none";
      return;
    }
    buildUi();
    if (!button) return;

    const video = activeVideo;
    if (!video || !video.isConnected) {
      button.style.display = "none";
      return;
    }

    const rect = video.getBoundingClientRect();
    const onScreen =
      rect.width > 80 &&
      rect.height > 50 &&
      rect.bottom > 0 &&
      rect.right > 0 &&
      rect.top < window.innerHeight &&
      rect.left < window.innerWidth;
    const playing = !video.paused && !video.ended;
    const hovered = hoverVideo === video;
    const fullscreen = document.fullscreenElement === video;

    if (!onScreen || (!playing && !hovered && !fullscreen)) {
      button.style.display = "none";
      return;
    }

    const size = 38;
    const left = Math.min(
      Math.max(8, rect.right - size - 10),
      window.innerWidth - size - 8,
    );
    const top = Math.min(
      Math.max(8, rect.top + 10),
      window.innerHeight - size - 8,
    );
    button.style.display = "flex";
    button.style.left = `${left}px`;
    button.style.top = `${top}px`;
  }

  function activate(video) {
    if (!video || video.tagName !== "VIDEO") return;
    activeVideo = video;
    updatePosition();
  }

  function bind(video) {
    if (!video || video.tagName !== "VIDEO" || bound.has(video)) return;
    bound.add(video);

    ["play", "playing", "loadedmetadata"].forEach((name) => {
      video.addEventListener(name, () => activate(video), true);
    });
    ["pause", "ended", "timeupdate", "emptied", "seeking", "seeked"].forEach(
      (name) => {
        video.addEventListener(name, updatePosition, { passive: true });
      },
    );
  }

  function scan(node) {
    if (!node || node.nodeType !== 1) return;
    if (node.tagName === "VIDEO") bind(node);
    if (node.querySelectorAll) {
      node.querySelectorAll("video").forEach(bind);
    }
  }

  function applyOverlaySetting(enabled) {
    overlayEnabled = enabled === true;
    if (!overlayEnabled) {
      if (button) button.style.display = "none";
      return;
    }
    buildUi();
    updatePosition();
  }

  function loadOverlaySetting() {
    const defaults = { showOverlay: false };
    try {
      if (isFirefox) {
        api.storage.local.get(defaults).then(
          (stored) => applyOverlaySetting(stored && stored.showOverlay),
          () => applyOverlaySetting(false),
        );
      } else {
        api.storage.local.get(defaults, (stored) => {
          void api.runtime.lastError;
          applyOverlaySetting(stored && stored.showOverlay);
        });
      }
    } catch {
      applyOverlaySetting(false);
    }
    try {
      api.storage.onChanged.addListener((changes, area) => {
        if (area === "local" && changes.showOverlay) {
          applyOverlaySetting(changes.showOverlay.newValue);
        }
      });
    } catch {
      /* storage events are best-effort */
    }
  }

  function start() {
    loadOverlaySetting();
    buildUi();
    scan(document.documentElement || document.body);

    if (window.MutationObserver) {
      new MutationObserver((records) => {
        for (const record of records) {
          for (const node of record.addedNodes) scan(node);
        }
      }).observe(document.documentElement || document.body, {
        childList: true,
        subtree: true,
      });
    }

    document.addEventListener(
      "pointerover",
      (event) => {
        const target = event.target;
        if (!target || !target.closest) return;
        const video =
          target.tagName === "VIDEO" ? target : target.closest("video");
        if (video) {
          hoverVideo = video;
          bind(video);
          activate(video);
        }
      },
      true,
    );
    document.addEventListener(
      "pointerout",
      (event) => {
        const target = event.target;
        if (!target || !target.closest) return;
        const video =
          target.tagName === "VIDEO" ? target : target.closest("video");
        if (video && hoverVideo === video) {
          hoverVideo = null;
          updatePosition();
        }
      },
      true,
    );

    window.addEventListener("scroll", updatePosition, {
      passive: true,
      capture: true,
    });
    window.addEventListener("resize", updatePosition);
    document.addEventListener("fullscreenchange", updatePosition);
    setInterval(updatePosition, 600);
  }

  if (document.readyState === "loading") {
    document.addEventListener("DOMContentLoaded", start, { once: true });
  } else {
    start();
  }
})();
