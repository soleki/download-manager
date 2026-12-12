const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;

const els = {
  form: document.getElementById("form"),
  title: document.getElementById("title"),
  source: document.getElementById("source"),
  filename: document.getElementById("filename"),
  url: document.getElementById("url"),
  category: document.getElementById("category"),
  folder: document.getElementById("folder"),
  browse: document.getElementById("browse"),
  start: document.getElementById("start"),
  cancel: document.getElementById("cancel"),
  counter: document.getElementById("counter"),
  size: document.getElementById("size"),
  kind: document.getElementById("kind"),
  stateChip: document.getElementById("state-chip"),
  qualityField: document.getElementById("quality-field"),
  quality: document.getElementById("quality"),
  duplicate: document.getElementById("duplicate"),
  duplicateText: document.getElementById("duplicate-text"),
  warning: document.getElementById("warning"),
  warningText: document.getElementById("warning-text"),
  progress: document.getElementById("progress"),
  progressState: document.getElementById("progress-state"),
  progressPercent: document.getElementById("progress-percent"),
  progressFill: document.getElementById("progress-fill"),
  progressBytes: document.getElementById("progress-bytes"),
  progressSpeed: document.getElementById("progress-speed"),
  done: document.getElementById("done"),
  doneText: document.getElementById("done-text"),
  error: document.getElementById("error"),
};

let current = null;
let currentId = null;
let busy = false;
let filenameDirty = false;
let dismissTimer = null;

const SOURCE_LABELS = {
  app: "Started from the app",
  browser: "From the built-in browser",
  extension: "From your browser extension",
};

const STATE_LABELS = {
  queued: "Queued",
  preparing: "Preparing",
  ready: "Ready",
  duplicate: "Already exists",
  downloading: "Downloading",
  paused: "Paused",
  completed: "Completed",
  error: "Failed",
};

const HEADINGS = {
  queued: "Preparing download…",
  preparing: "Preparing download…",
  ready: "Start download?",
  duplicate: "File already exists",
  downloading: "Downloading…",
  paused: "Download paused",
  completed: "Download complete",
  error: "Download failed",
};

function errorText(err) {
  if (typeof err === "string") return err;
  if (err && typeof err === "object") return err.message || JSON.stringify(err);
  return String(err);
}

function showError(message) {
  els.error.textContent = message || "";
  els.error.hidden = !message;
}

function formatBytes(value) {
  const bytes = Number(value) || 0;
  if (bytes <= 0) return "0 B";
  const units = ["B", "KB", "MB", "GB", "TB"];
  let index = 0;
  let size = bytes;
  while (size >= 1024 && index < units.length - 1) {
    size /= 1024;
    index += 1;
  }
  const digits = size >= 100 || index === 0 ? 0 : size >= 10 ? 1 : 2;
  return `${size.toFixed(digits)} ${units[index]}`;
}

function formatSpeed(bps) {
  const value = Number(bps) || 0;
  if (value <= 0) return "";
  return `${formatBytes(value)}/s`;
}

function formatEta(seconds) {
  const value = Number(seconds);
  if (!Number.isFinite(value) || value <= 0) return "";
  if (value < 60) return `${Math.ceil(value)}s left`;
  if (value < 3600) return `${Math.round(value / 60)} min left`;
  const hours = Math.floor(value / 3600);
  const minutes = Math.round((value % 3600) / 60);
  return `${hours}h ${minutes}m left`;
}

function clearDismiss() {
  if (dismissTimer) {
    clearTimeout(dismissTimer);
    dismissTimer = null;
  }
}

function scheduleDismiss(id) {
  clearDismiss();
  dismissTimer = setTimeout(() => {
    dismissTimer = null;
    finish(id);
  }, 4000);
}

function clear() {
  clearDismiss();
  current = null;
  currentId = null;
  filenameDirty = false;
  els.form.reset();
  els.title.textContent = "Start download?";
  els.url.textContent = "";
  els.category.value = "other";
  els.category.dataset.category = "other";
  els.counter.hidden = true;
  els.quality.innerHTML = "";
  els.qualityField.hidden = true;
  els.duplicate.hidden = true;
  els.warning.hidden = true;
  els.warningText.textContent = "";
  els.progress.hidden = true;
  els.done.hidden = true;
  els.size.hidden = true;
  els.kind.hidden = true;
  els.stateChip.hidden = true;
  els.stateChip.textContent = "";
  els.stateChip.dataset.state = "";
  els.progressFill.style.width = "";
  els.progressPercent.textContent = "";
  els.progressBytes.textContent = "";
  els.progressSpeed.textContent = "";
  showError("");
  document.title = "Download";
}

function selectedFormat() {
  if (!current || !Array.isArray(current.formats)) return null;
  const index = Number(els.quality.value);
  return current.formats[index] || null;
}

function formatSizeLabel(format) {
  if (!format || !format.size) return "";
  return `${format.sizeApprox ? "~ " : ""}${formatBytes(format.size)}`;
}

function formatVideoSize(value) {
  const bytes = Number(value) || 0;
  if (bytes <= 0) return "";
  const mib = bytes / (1024 * 1024);
  if (mib >= 0.01) return `${mib.toFixed(2)} MB`;
  return `${(bytes / 1024).toFixed(0)} KB`;
}

function formatBreakdown(format) {
  if (!format || !format.videoSize || !format.size) return "";
  if (Number(format.videoSize) >= Number(format.size)) return "";
  return ` (${formatVideoSize(format.videoSize)} video)`;
}

function renderQuality(item) {
  const formats = Array.isArray(item.formats) ? item.formats : [];
  if (!item.video || formats.length === 0) {
    els.qualityField.hidden = true;
    els.quality.innerHTML = "";
    els.quality.dataset.ids = "";
    return;
  }

  const ids = formats.map((format) => format.id).join("|");
  if (els.quality.dataset.ids !== ids) {
    els.quality.innerHTML = "";
    formats.forEach((format, index) => {
      const option = document.createElement("option");
      option.value = String(index);
      const size = formatSizeLabel(format);
      option.textContent = size
        ? `${format.label} — ${size}${formatBreakdown(format)}`
        : format.label;
      option.dataset.audio = format.audioOnly ? "1" : "";
      els.quality.appendChild(option);
    });
    els.quality.dataset.ids = ids;
    els.quality.value = "0";
  }
  els.qualityField.hidden = false;
}

function syncFilenameExt() {
  const format = selectedFormat();
  if (!format || !current || filenameDirty) return;
  const value = els.filename.value.trim();
  if (!value) return;
  const dot = value.lastIndexOf(".");
  const base = dot > 0 ? value.slice(0, dot) : value;
  els.filename.value = `${base}.${format.ext}`;
  current.filename = els.filename.value;
}

function updateSizeChip(item) {
  const format = selectedFormat();
  const value = format && format.size ? format.size : item.size;
  if (format && format.audioOnly) {
    els.kind.textContent = "MP3";
    els.kind.hidden = false;
  } else if (format && format.height) {
    els.kind.textContent = `${format.height}p`;
    els.kind.hidden = false;
  } else {
    els.kind.hidden = true;
  }
  if (value) {
    const prefix = format && format.sizeApprox ? "~ " : "";
    els.size.textContent = `${prefix}${formatBytes(value)}`;
    els.size.hidden = false;
  } else {
    els.size.hidden = true;
  }
}

function renderProgress(item) {
  const state = item.state || "preparing";
  const running = state === "downloading" || state === "preparing" || state === "queued";
  if (!running) {
    els.progress.hidden = true;
    return;
  }

  els.progress.hidden = false;
  const reportedTotal = Number(item.size) || 0;
  const downloaded = Number(item.downloaded) || 0;
  // On completion the backend's byte count is authoritative; the running
  // estimate can be a little off, so avoid finishing at 93%.
  const total =
    state === "completed" && downloaded > 0 ? downloaded : reportedTotal;
  const known = total > 0;
  els.progress.classList.toggle("indeterminate", !known || state !== "downloading");
  els.progressState.textContent =
    state === "downloading" ? "Downloading…" : "Getting file information…";

  let percent = 0;
  if (known && downloaded > 0) {
    percent = Math.max(0, Math.min(100, (downloaded / total) * 100));
  } else if (state === "completed") {
    percent = 100;
  }
  els.progressPercent.textContent = known ? `${Math.floor(percent)}%` : "";
  els.progressFill.style.width = known ? `${percent}%` : "";

  if (known) {
    els.progressBytes.textContent = `${formatBytes(downloaded)} of ${formatBytes(total)}`;
  } else {
    els.progressBytes.textContent = downloaded > 0 ? formatBytes(downloaded) : "";
  }
  const speed = formatSpeed(item.speedBps);
  const eta = formatEta(item.etaSecs);
  els.progressSpeed.textContent = [speed, eta].filter(Boolean).join(" · ");
}

function render(item, force = false) {
  if (!item) {
    clear();
    return;
  }

  const isNew = currentId !== item.id;
  if (isNew) {
    currentId = item.id;
    filenameDirty = false;
    clearDismiss();
    els.filename.value = item.filename || "";
  }
  current = item;

  const state = item.state || "preparing";
  els.title.textContent = HEADINGS[state] || "Download";
  document.title = item.filename ? `Download ${item.filename}` : "Download";

  els.source.textContent = SOURCE_LABELS[item.source] || "Download Manager";
  const multiple = Number(item.total) > 1;
  els.counter.hidden = !multiple;
  els.counter.textContent = multiple ? `${item.index} of ${item.total}` : "";

  els.stateChip.hidden = false;
  els.stateChip.textContent = STATE_LABELS[state] || state;
  els.stateChip.dataset.state = state;

  // Refresh the name as metadata resolves, unless the user is editing it.
  if (item.filename && (force || (!filenameDirty && document.activeElement !== els.filename))) {
    els.filename.value = item.filename;
  }
  els.filename.placeholder = item.video
    ? "Automatic (video title)"
    : "Automatic (server filename)";

  if (isNew || document.activeElement !== els.folder) {
    els.folder.value = item.destDir || "";
  }
  if (isNew) {
    els.category.value = item.category || "other";
    els.category.dataset.category = item.category || "other";
  }

  els.url.textContent = item.url || "";
  els.url.title = item.url || "";

  renderQuality(item);
  updateSizeChip(item);
  renderProgress(item);

  const editable = state === "ready" || state === "duplicate" || state === "error";
  els.filename.disabled = !editable;
  els.folder.disabled = !editable;
  els.browse.disabled = !editable;
  els.category.disabled = !editable;
  els.quality.disabled = state === "downloading" || state === "completed";

  const showStart =
    state === "duplicate" || (state === "ready" && item.video === true);
  els.start.hidden = !showStart;
  els.start.disabled = busy || !editable;
  els.start.innerHTML =
    '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M12 3v12" /><path d="m7 10 5 5 5-5" /><path d="M4 19h16" /></svg><span>' +
    (state === "duplicate" ? "Download anyway" : "Start Download") +
    "</span>";

  els.cancel.hidden = false;
  els.cancel.disabled = busy;
  els.cancel.textContent = state === "completed" ? "Close" : "Cancel";

  const exists = Boolean(item.targetExists);
  if (state === "duplicate" && exists) {
    const target = item.filename || "this file";
    const unique = item.uniqueName || target;
    els.duplicate.hidden = false;
    els.duplicateText.textContent = `"${target}" is already in ${item.destDir}. Continuing saves it as "${unique}".`;
  } else {
    els.duplicate.hidden = true;
  }

  if (item.warning && state !== "error") {
    els.warning.hidden = false;
    els.warningText.textContent = item.warning;
  } else {
    els.warning.hidden = true;
    els.warningText.textContent = "";
  }

  if (state === "completed") {
    const savedPath = item.path || item.filename || "";
    els.done.hidden = false;
    els.doneText.textContent = savedPath ? `Saved to ${savedPath}` : "Download complete";
    scheduleDismiss(item.id);
  } else {
    els.done.hidden = true;
  }

  showError(state === "error" ? item.error || "The download failed." : "");

  if (isNew && state === "ready" && item.video) {
    setTimeout(() => {
      if (document.activeElement === document.body) els.start.focus();
    }, 0);
  }
}

async function browse() {
  try {
    const selected = await invoke("plugin:dialog|open", {
      options: {
        directory: true,
        multiple: false,
        title: "Choose download folder",
        defaultPath: els.folder.value || undefined,
      },
    });
    const path =
      typeof selected === "string"
        ? selected
        : selected?.path ?? selected?.url ?? null;
    if (path) els.folder.value = path;
  } catch (err) {
    showError(errorText(err));
  }
}

function startPayload() {
  const format = selectedFormat();
  return {
    id: current.id,
    destDir: els.folder.value.trim() || null,
    filename: els.filename.value.trim() || null,
    category: els.category.value,
    format: format ? format.id : null,
    audioOnly: format ? Boolean(format.audioOnly) : false,
    allowDuplicate: current.state === "duplicate",
  };
}

async function start() {
  if (!current || busy) return;
  const folder = els.folder.value.trim();
  if (!folder) {
    showError("Choose a download folder.");
    els.folder.focus();
    return;
  }

  busy = true;
  els.start.disabled = true;
  els.cancel.disabled = true;
  showError("");
  try {
    const next = await invoke("confirm_pending", { request: startPayload() });
    filenameDirty = false;
    if (next) render(next, true);
    else clear();
  } catch (err) {
    showError(errorText(err));
    els.start.disabled = false;
    els.cancel.disabled = false;
  } finally {
    busy = false;
    if (current) els.start.disabled = els.start.hidden;
  }
}

async function finish(id) {
  if (!id) return;
  try {
    const next = await invoke("complete_pending", { id });
    if (next) {
      if (!current || current.id !== next.id) render(next, true);
      else render(next, true);
    } else {
      clear();
    }
  } catch (err) {
    showError(errorText(err));
  }
}

async function cancel() {
  if (!current || busy) return;
  if (current.state === "completed") {
    finish(current.id);
    return;
  }
  busy = true;
  els.start.disabled = true;
  els.cancel.disabled = true;
  try {
    const next = await invoke("cancel_pending", { id: current.id });
    if (next) {
      render(next, true);
    } else {
      clear();
      await hidePrompt();
    }
  } catch (err) {
    showError(errorText(err));
    els.cancel.disabled = false;
  } finally {
    busy = false;
  }
}

async function hidePrompt() {
  try {
    await invoke("hide_download_prompt");
  } catch {
    /* the X button does the same thing natively */
  }
}

els.browse.addEventListener("click", browse);
els.start.addEventListener("click", start);
els.cancel.addEventListener("click", cancel);
els.filename.addEventListener("input", () => {
  filenameDirty = true;
});
els.quality.addEventListener("change", () => {
  if (current) {
    syncFilenameExt();
    updateSizeChip(current);
  }
});
els.category.addEventListener("change", () => {
  els.category.dataset.category = els.category.value;
});
els.form.addEventListener("submit", (event) => {
  event.preventDefault();
  if (!els.start.hidden) start();
});

document.addEventListener("keydown", (event) => {
  if (event.key === "Escape") {
    event.preventDefault();
    hidePrompt();
    return;
  }
  if (event.key === "Enter" && !event.shiftKey) {
    if (event.target === els.browse) return;
    if (!els.start.hidden && current && current.state !== "downloading") {
      event.preventDefault();
      start();
    }
  }
});

(async function init() {
  try {
    await listen("pending-update", (event) => {
      const item = event.payload;
      if (!item) {
        // A completed row may be finished on its own before the backend hides
        // the window; keep it on screen until the dismiss timer fires.
        if (current && current.state === "completed") return;
        clear();
        return;
      }
      if (currentId !== item.id) {
        render(item, true);
      } else {
        render(item);
      }
    });
    const item = await invoke("get_pending");
    render(item, true);
  } catch (err) {
    showError(errorText(err));
  }
})();
