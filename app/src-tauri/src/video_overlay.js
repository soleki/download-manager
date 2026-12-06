// Injected into every tab of the built-in browser. Keep this file
// self-contained: it is evaluated in the page's JavaScript world.
(function () {
  if (window.__dmVideoOverlayInstalled) return;
  window.__dmVideoOverlayInstalled = true;

  var DIRECT_MEDIA =
    /\.(mp4|m4v|webm|mkv|mov|avi|flv|ts|m3u8|mpd|mp3|m4a|aac|flac|wav|ogg|opus)(\?|#|$)/i;
  var HOST_ID = "__dm_video_overlay_host";

  var host = null;
  var button = null;
  var activeVideo = null;
  var hoverVideo = null;
  var buttonHover = false;
  var bound = new WeakSet();
  var videos = [];
  var resetTimer = null;

  var ICON_DOWNLOAD =
    '<svg viewBox="0 0 24 24" width="20" height="20" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M12 3v11"/><path d="m7 10 5 5 5-5"/><path d="M5 21h14"/></svg>';
  var ICON_CHECK =
    '<svg viewBox="0 0 24 24" width="20" height="20" fill="none" stroke="currentColor" stroke-width="2.5" stroke-linecap="round" stroke-linejoin="round"><path d="m5 13 4 4L19 7"/></svg>';

  function buildUi() {
    if (host && host.isConnected) return;
    host = document.createElement("div");
    host.id = HOST_ID;
    host.style.cssText =
      "position:fixed;inset:0;pointer-events:none;z-index:2147483647;";
    var parent = document.documentElement || document.body;
    if (!parent) return;
    parent.appendChild(host);

    var shadow = host.attachShadow({ mode: "open" });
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
    button.addEventListener("pointerenter", function () {
      buttonHover = true;
      updatePosition();
    });
    button.addEventListener("pointerleave", function () {
      buttonHover = false;
      updatePosition();
    });
  }

  function sendToApp(url) {
    var payload = { type: "dm-download", url: url, pageUrl: location.href };
    try {
      if (
        window.chrome &&
        window.chrome.webview &&
        typeof window.chrome.webview.postMessage === "function"
      ) {
        window.chrome.webview.postMessage(JSON.stringify(payload));
        return Promise.resolve(true);
      }
    } catch (error) {
      /* fall through to the local bridge */
    }

    return fetch("http://127.0.0.1:__DM_BRIDGE_PORT__/add", {
      method: "POST",
      headers: {
        "Content-Type": "application/json",
        "X-DM-Token": "__DM_BRIDGE_TOKEN__",
      },
      body: JSON.stringify({ url: url }),
    })
      .then(function (response) {
        return response.ok;
      })
      .catch(function () {
        return false;
      });
  }

  function directUrl(video) {
    var candidates = [video.currentSrc, video.src];
    var sources = video.querySelectorAll("source");
    for (var i = 0; i < sources.length; i += 1) {
      candidates.push(sources[i].src);
    }
    candidates.push(video.getAttribute("data-src"));

    for (var j = 0; j < candidates.length; j += 1) {
      var value = candidates[j];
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

    // These hosts need the page URL so the desktop app can resolve a proper
    // video stream instead of a short-lived media fragment.
    var url = (isVideoSite() ? "" : directUrl(activeVideo)) || location.href;
    button.disabled = true;
    if (resetTimer) clearTimeout(resetTimer);

    sendToApp(url).then(function (ok) {
      button.innerHTML = ok ? ICON_CHECK : ICON_DOWNLOAD;
      button.title = ok
        ? "Sent to Download Manager"
        : "Could not reach Download Manager";
      resetTimer = setTimeout(function () {
        button.innerHTML = ICON_DOWNLOAD;
        button.title = "Download with Download Manager";
        button.disabled = false;
      }, 1400);
    });
  }

  function updatePosition() {
    buildUi();
    if (!button) return;

    var video = activeVideo;
    if (!video || !video.isConnected) {
      button.style.display = "none";
      return;
    }

    var rect = video.getBoundingClientRect();
    var onScreen =
      rect.width > 80 &&
      rect.height > 50 &&
      rect.bottom > 0 &&
      rect.right > 0 &&
      rect.top < window.innerHeight &&
      rect.left < window.innerWidth;
    var hovered = hoverVideo === video;
    var fullscreen = document.fullscreenElement === video;

    // The button stays hidden until the pointer is actually over the video, so
    // it never covers the picture while watching. Keep it visible while the
    // pointer is on the button itself (moving to it must not hide it).
    if (!onScreen || (!hovered && !buttonHover && !fullscreen)) {
      button.style.display = "none";
      return;
    }

    var size = 38;
    var left = Math.min(
      Math.max(8, rect.right - size - 10),
      window.innerWidth - size - 8,
    );
    var top = Math.min(
      Math.max(8, rect.top + 10),
      window.innerHeight - size - 8,
    );
    button.style.display = "flex";
    button.style.left = left + "px";
    button.style.top = top + "px";
  }

  function activate(video) {
    if (!video || video.tagName !== "VIDEO") return;
    activeVideo = video;
    updatePosition();
  }

  function bind(video) {
    if (!video || video.tagName !== "VIDEO" || bound.has(video)) return;
    bound.add(video);
    videos.push(video);

    ["play", "playing", "loadedmetadata"].forEach(function (name) {
      video.addEventListener(
        name,
        function () {
          activate(video);
        },
        true,
      );
    });
    ["pause", "ended", "timeupdate", "emptied", "seeking", "seeked"].forEach(
      function (name) {
        video.addEventListener(name, updatePosition, { passive: true });
      },
    );
  }

  function scan(node) {
    if (!node || node.nodeType !== 1) return;
    if (node.tagName === "VIDEO") bind(node);
    if (node.querySelectorAll) {
      var videos = node.querySelectorAll("video");
      for (var i = 0; i < videos.length; i += 1) bind(videos[i]);
    }
  }

  // YouTube shows a full-screen cookie-consent dialog on first visit. It grabs
  // keyboard focus, so the search box looks clickable but never receives typed
  // characters. Rejecting it also cuts tracking cookies.
  function dismissConsent() {
    if (!/(^|\.)youtube\.com$/i.test(location.hostname)) return;
    var buttons = document.querySelectorAll(
      "ytd-consent-bump-v2-lightbox button, ytd-consent-bump-v2-lightbox a[role='button']",
    );
    for (var i = 0; i < buttons.length; i += 1) {
      var button = buttons[i];
      var label = (button.getAttribute("aria-label") || "").toLowerCase();
      var text = (button.innerText || "").trim().toLowerCase();
      if (
        (label.indexOf("reject") >= 0 || text === "reject all") &&
        button.getClientRects().length > 0
      ) {
        button.click();
        return;
      }
    }
  }

  // YouTube's "Skip navigation" button runs a handler that moves keyboard
  // focus to the page container about 200 ms after any click. That quietly
  // breaks typing in the search box (and every other field), so drop the
  // button before YouTube can handle the click. It is re-added by SPA
  // navigation, hence the repeat.
  function fixYouTubeFocus() {
    if (!/(^|\.)youtube\.com$/i.test(location.hostname)) return;
    var buttons = document.querySelectorAll("button");
    for (var i = 0; i < buttons.length; i += 1) {
      var label = (buttons[i].innerText || "").trim();
      if (/^skip (navigation|to (main )?content)$/i.test(label)) {
        buttons[i].remove();
      }
    }
  }

  // Run independently of the overlay setup so a page with no <video> (the
  // YouTube home/search page) still fixes the consent wall and focus.
  dismissConsent();
  fixYouTubeFocus();
  setInterval(function () {
    dismissConsent();
    fixYouTubeFocus();
  }, 500);

  function start() {
    buildUi();
    scan(document.documentElement || document.body);
    document.addEventListener("pointerdown", fixYouTubeFocus, true);

    if (window.MutationObserver) {
      new MutationObserver(function (records) {
        for (var i = 0; i < records.length; i += 1) {
          var added = records[i].addedNodes;
          for (var j = 0; j < added.length; j += 1) scan(added[j]);
        }
      }).observe(document.documentElement || document.body, {
        childList: true,
        subtree: true,
      });
    }

    // Player sites (notably YouTube) cover the <video> with control layers, so
    // "is the pointer on a video element?" is usually false. Hit-test the
    // pointer against every known video's rectangle instead.
    function trackPointer(event) {
      var x = event.clientX;
      var y = event.clientY;
      var best = null;
      var bestArea = 0;
      var live = [];
      for (var i = 0; i < videos.length; i += 1) {
        var video = videos[i];
        if (!video.isConnected) continue;
        live.push(video);
        var rect = video.getBoundingClientRect();
        if (
          rect.width < 80 ||
          rect.height < 50 ||
          x < rect.left ||
          x > rect.right ||
          y < rect.top ||
          y > rect.bottom
        ) {
          continue;
        }
        var area = rect.width * rect.height;
        if (area > bestArea) {
          bestArea = area;
          best = video;
        }
      }
      videos = live;
      if (best !== hoverVideo) {
        hoverVideo = best;
        if (best) {
          bind(best);
          activate(best);
        }
      }
      updatePosition();
    }

    document.addEventListener("pointermove", trackPointer, {
      passive: true,
      capture: true,
    });
    document.addEventListener("pointerleave", function () {
      if (hoverVideo) {
        hoverVideo = null;
        updatePosition();
      }
    });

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
