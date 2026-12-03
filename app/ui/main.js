const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;

const els = {
  url: document.getElementById("url"),
  connections: document.getElementById("connections"),
  add: document.getElementById("add"),
  jobs: document.getElementById("jobs"),
  history: document.getElementById("history"),
  empty: document.getElementById("empty"),
  emptyTitle: document.getElementById("empty-title"),
  emptyText: document.getElementById("empty-text"),
  folderPath: document.getElementById("folder-path"),
  changeFolder: document.getElementById("change-folder"),
  openFolder: document.getElementById("open-folder"),
  bridgeDot: document.getElementById("bridge-dot"),
  bridgeLabel: document.getElementById("bridge-label"),
  views: document.getElementById("views"),
  tabs: document.getElementById("tabs"),
  historyTabs: document.getElementById("history-tabs"),
  clearHistory: document.getElementById("clear-history"),
  downloadStats: document.getElementById("download-stats"),
  historySummary: document.getElementById("history-summary"),
  countActive: document.getElementById("count-active"),
  countDone: document.getElementById("count-done"),
  totalSpeed: document.getElementById("total-speed"),
  browse: document.getElementById("browse"),
  toast: document.getElementById("toast"),
};

const jobs = new Map();
const rows = new Map();
let filter = "all";
let view = "downloads";
let history = [];
let historyFilter = "all";
let downloadDir = "";
let bridgePort = 6801;
let toastTimer = null;

const UNITS = ["B", "KB", "MB", "GB", "TB"];
const STATE_LABELS = {
  starting: "Queued",
  initializing: "Preparing",
  downloading: "Downloading",
  paused: "Paused",
  completed: "Completed",
  error: "Failed",
};
const CATEGORY_LABELS = {
  video: "Video",
  audio: "Audio",
  image: "Image",
  document: "Document",
  archive: "Archive",
  program: "Program",
  torrent: "Torrent",
  other: "Other",
};
const SOURCE_LABELS = {
  app: "App",
  extension: "Extension",
  browser: "Browser",
};

function svg(inner) {
  return (
    `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" ` +
    `stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">${inner}</svg>`
  );
}

const ICONS = {
  download: svg(
    '<path d="M12 3v12"/><path d="m7 10 5 5 5-5"/><path d="M4 21h16"/>',
  ),
  torrent: svg(
    '<path d="M6 4v7a6 6 0 0 0 12 0V4"/><path d="M6 4v4"/><path d="M18 4v4"/>',
  ),
  pause: svg('<path d="M9 5v14"/><path d="M15 5v14"/>'),
  play: svg('<path d="m8 5 11 7-11 7V5Z"/>'),
  folder: svg(
    '<path d="M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V7Z"/>',
  ),
  trash: svg(
    '<path d="M4 7h16"/><path d="M9 7V5a1 1 0 0 1 1-1h4a1 1 0 0 1 1 1v2"/>' +
      '<path d="m6 7 1 13h10l1-13"/>',
  ),
  open: svg('<path d="M14 3h7v7"/><path d="M21 3 10 14"/><path d="M19 14v5a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V7a2 2 0 0 1 2-2h5"/>'),
  category: {
    video: svg('<rect x="3" y="5" width="18" height="14" rx="2"/><path d="m10 9 5 3-5 3V9Z"/>'),
    audio: svg('<path d="M9 18V6l10-2v12"/><circle cx="6" cy="18" r="3"/><circle cx="16" cy="16" r="3"/>'),
    image: svg('<rect x="3" y="4" width="18" height="16" rx="2"/><circle cx="9" cy="9" r="2"/><path d="m5 18 5-5 4 4 3-3 3 3"/>'),
    document: svg('<path d="M6 2h8l4 4v16H6V2Z"/><path d="M14 2v4h4"/><path d="M9 12h6"/><path d="M9 16h6"/>'),
    archive: svg('<path d="M3 7h18v13H3V7Z"/><path d="M3 7 5 3h14l2 4"/><path d="M10 11h4"/>'),
    program: svg('<rect x="3" y="4" width="18" height="16" rx="2"/><path d="m8 9 3 3-3 3"/><path d="M13 15h3"/>'),
    torrent: svg('<path d="M6 4v7a6 6 0 0 0 12 0V4"/><path d="M6 4v4"/><path d="M18 4v4"/>'),
    other: svg('<path d="M6 2h8l4 4v16H6V2Z"/><path d="M14 2v4h4"/>'),
  },
};

function formatBytes(value) {
  let n = Number(value) || 0;
  let unit = 0;
  while (n >= 1024 && unit < UNITS.length - 1) {
    n /= 1024;
    unit += 1;
  }
  const digits = unit === 0 ? 0 : n >= 100 ? 0 : n >= 10 ? 1 : 2;
  return `${n.toFixed(digits)} ${UNITS[unit]}`;
}

function formatSpeed(bps) {
  const value = Number(bps) || 0;
  return value > 0 ? `${formatBytes(value)}/s` : "";
}

function formatEta(seconds) {
  if (seconds == null || !Number.isFinite(seconds) || seconds <= 0) return "";
  const s = Math.round(seconds);
  if (s < 60) return `${s}s`;
  const m = Math.floor(s / 60);
  if (m < 60) return `${m}m ${String(s % 60).padStart(2, "0")}s`;
  const h = Math.floor(m / 60);
  return `${h}h ${String(m % 60).padStart(2, "0")}m`;
}

function formatDate(seconds) {
  if (!seconds) return "";
  const date = new Date(Number(seconds) * 1000);
  if (Number.isNaN(date.getTime())) return "";
  const sameYear = date.getFullYear() === new Date().getFullYear();
  return date.toLocaleString(undefined, {
    month: "short",
    day: "numeric",
    year: sameYear ? undefined : "numeric",
    hour: "numeric",
    minute: "2-digit",
  });
}

function errorText(err) {
  if (typeof err === "string") return err;
  if (err && typeof err === "object") {
    return err.message || JSON.stringify(err);
  }
  return String(err);
}

function isActive(job) {
  return ["starting", "initializing", "downloading"].includes(job.state);
}

function matches(job) {
  if (filter === "all") return true;
  if (filter === "torrent") return job.kind === "torrent";
  if (filter === "downloading") return isActive(job);
  return job.state === filter;
}

function progressPercent(job) {
  if (job.state === "completed") return 100;
  if (job.total > 0) return Math.min(100, (job.downloaded / job.total) * 100);
  return 0;
}

function setText(node, text) {
  if (node.textContent !== text) node.textContent = text;
}

function setHidden(node, hidden) {
  if (node.hidden !== hidden) node.hidden = hidden;
}

function makeAction(action, title, icon) {
  const button = document.createElement("button");
  button.type = "button";
  button.dataset.action = action;
  button.title = title;
  button.setAttribute("aria-label", title);
  button.className = "icon-btn";
  button.innerHTML = icon;
  return button;
}

function createRow(job) {
  const root = document.createElement("article");
  root.className = "job";
  root.dataset.id = job.id;

  const icon = document.createElement("div");
  icon.className = "job-icon";
  icon.innerHTML = ICONS.download;

  const main = document.createElement("div");
  main.className = "job-main";

  const head = document.createElement("div");
  head.className = "job-head";
  const name = document.createElement("span");
  name.className = "job-name";
  const badge = document.createElement("span");
  badge.className = "badge";
  head.append(name, badge);

  const url = document.createElement("div");
  url.className = "job-url";

  const progress = document.createElement("div");
  progress.className = "progress";
  const fill = document.createElement("div");
  fill.className = "progress-fill";
  progress.append(fill);

  const meta = document.createElement("div");
  meta.className = "job-meta";
  const bytes = document.createElement("span");
  const speed = document.createElement("span");
  const eta = document.createElement("span");
  const error = document.createElement("span");
  error.className = "meta-error";
  meta.append(bytes, speed, eta, error);

  main.append(head, url, progress, meta);

  const actions = document.createElement("div");
  actions.className = "job-actions";
  const pause = makeAction("pause", "Pause", ICONS.pause);
  const resume = makeAction("resume", "Resume", ICONS.play);
  const folder = makeAction("folder", "Show in folder", ICONS.folder);
  const remove = makeAction("remove", "Remove from list", ICONS.trash);
  actions.append(pause, resume, folder, remove);

  root.append(icon, main, actions);

  return { root, icon, name, badge, url, fill, bytes, speed, eta, error, pause, resume, folder };
}

function updateRow(row, job) {
  row.root.dataset.id = job.id;

  if (row.kind !== job.kind) {
    row.kind = job.kind;
    row.icon.innerHTML = job.kind === "torrent" ? ICONS.torrent : ICONS.download;
  }

  setText(row.name, job.name || "");
  row.name.title = job.name || "";

  const label = STATE_LABELS[job.state] || job.state;
  setText(row.badge, label);
  row.badge.className = `badge ${job.state}`;

  setText(row.url, job.url || "");
  row.url.title = job.url || "";

  row.fill.style.width = `${progressPercent(job).toFixed(1)}%`;
  row.fill.className = `progress-fill ${job.state}`;

  const total = job.total > 0 ? ` / ${formatBytes(job.total)}` : "";
  setText(row.bytes, `${formatBytes(job.downloaded)}${total}`);

  const speed = isActive(job) ? formatSpeed(job.speedBps) : "";
  setText(row.speed, speed);

  const eta = isActive(job) ? formatEta(job.etaSecs) : "";
  setText(row.eta, eta ? `ETA ${eta}` : "");

  const error = job.error || "";
  setText(row.error, error);
  row.error.title = error;

  setHidden(row.pause, !isActive(job));
  setHidden(row.resume, !(job.state === "paused" || job.state === "error"));
  setHidden(row.folder, !job.path);
}

function updateStats() {
  const all = [...jobs.values()];
  const active = all.filter(isActive);
  els.countActive.textContent = String(active.length);
  els.countDone.textContent = String(all.filter((job) => job.state === "completed").length);

  const speed = active.reduce((sum, job) => sum + (Number(job.speedBps) || 0), 0);
  els.totalSpeed.textContent = formatSpeed(speed) || "0 B/s";
}

function updateEmptyMessage() {
  if (view === "history") {
    if (history.length === 0) {
      els.emptyTitle.textContent = "No downloads in history";
      els.emptyText.textContent = "Completed downloads will be listed here.";
    } else {
      els.emptyTitle.textContent = "Nothing in this category";
      els.emptyText.textContent = "Try a different category filter.";
    }
    return;
  }

  const messages = {
    all: ["Nothing here yet", "Paste a link or magnet above to get started."],
    downloading: ["No active downloads", "Add a URL or magnet link to start."],
    paused: ["Nothing paused", "Paused downloads can be resumed from here."],
    completed: ["No completed downloads yet", "Finished files will show up here."],
    torrent: ["No torrents yet", "Paste a magnet link or a .torrent URL above."],
    error: ["No failed downloads", "Downloads that fail land here."],
  };
  const [title, text] = messages[filter] || messages.all;
  els.emptyTitle.textContent = title;
  els.emptyText.textContent = text;
}

function syncJobs() {
  const list = [...jobs.values()]
    .filter(matches)
    .sort((a, b) => Number(a.id) - Number(b.id));

  for (const [id, row] of rows) {
    if (!jobs.has(id)) {
      row.root.remove();
      rows.delete(id);
    }
  }

  const visible = new Set();
  let cursor = els.jobs.firstChild;

  for (const job of list) {
    let row = rows.get(job.id);
    if (!row) {
      row = createRow(job);
      rows.set(job.id, row);
    }
    updateRow(row, job);
    visible.add(row.root);

    if (row.root !== cursor) {
      els.jobs.insertBefore(row.root, cursor);
    }
    cursor = row.root.nextSibling;
  }

  for (const child of [...els.jobs.children]) {
    if (!visible.has(child)) child.remove();
  }

  if (view === "downloads") {
    setHidden(els.empty, list.length > 0);
    updateEmptyMessage();
  }
  updateStats();
}

function createHistoryRow(entry) {
  const root = document.createElement("article");
  root.className = "job history-row";
  root.dataset.id = entry.id;

  const icon = document.createElement("div");
  icon.className = `job-icon cat-${entry.category || "other"}`;
  icon.innerHTML = ICONS.category[entry.category] || ICONS.category.other;

  const main = document.createElement("div");
  main.className = "job-main";

  const head = document.createElement("div");
  head.className = "job-head";
  const name = document.createElement("span");
  name.className = "job-name";
  name.textContent = entry.name || "";
  name.title = entry.path || entry.name || "";
  const badge = document.createElement("span");
  badge.className = "badge category-badge";
  badge.textContent = CATEGORY_LABELS[entry.category] || "Other";
  head.append(name, badge);

  const meta = document.createElement("div");
  meta.className = "job-meta history-meta";
  const source = SOURCE_LABELS[entry.source] || "App";
  const parts = [formatBytes(entry.size), formatDate(entry.completedAt), source].filter(Boolean);
  meta.textContent = parts.join(" · ");

  const path = document.createElement("div");
  path.className = "job-url history-path";
  path.textContent = entry.path || "";
  path.title = entry.path || "";

  main.append(head, meta, path);

  const actions = document.createElement("div");
  actions.className = "job-actions";
  const open = makeAction("open", "Open file", ICONS.open);
  open.dataset.haction = "open";
  const folder = makeAction("folder", "Show in folder", ICONS.folder);
  folder.dataset.haction = "folder";
  const remove = makeAction("remove", "Remove from history", ICONS.trash);
  remove.dataset.haction = "remove";
  actions.append(open, folder, remove);

  root.append(icon, main, actions);
  return root;
}

function visibleHistory() {
  return history
    .filter((entry) => historyFilter === "all" || entry.category === historyFilter)
    .sort((a, b) => Number(b.completedAt) - Number(a.completedAt));
}

function renderHistory() {
  const list = visibleHistory();
  const fragment = document.createDocumentFragment();
  for (const entry of list) fragment.append(createHistoryRow(entry));
  els.history.replaceChildren(fragment);

  const total = history.reduce((sum, entry) => sum + (Number(entry.size) || 0), 0);
  const count = history.length;
  els.historySummary.textContent =
    count === 0 ? "0 files" : `${count} file${count === 1 ? "" : "s"} · ${formatBytes(total)}`;

  if (view === "history") {
    setHidden(els.empty, list.length > 0);
    updateEmptyMessage();
  }
}

function applyView() {
  const isHistory = view === "history";
  setHidden(els.jobs, isHistory);
  setHidden(els.history, !isHistory);
  setHidden(els.tabs, isHistory);
  setHidden(els.historyTabs, !isHistory);
  setHidden(els.downloadStats, isHistory);
  setHidden(els.historySummary, !isHistory);
  setHidden(els.clearHistory, !isHistory);

  for (const button of els.views.children) {
    button.classList.toggle("active", button.dataset.view === view);
  }

  if (isHistory) renderHistory();
  else syncJobs();

  setHidden(els.empty, isHistory ? visibleHistory().length > 0 : [...jobs.values()].filter(matches).length > 0);
  updateEmptyMessage();
}

function toast(message, kind = "bad") {
  els.toast.textContent = message;
  els.toast.className = `toast show ${kind}`;
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => {
    els.toast.className = "toast";
  }, 4600);
}

function applySettings(settings) {
  if (settings.downloadDir) {
    downloadDir = settings.downloadDir;
    els.folderPath.textContent = downloadDir;
    els.folderPath.title = downloadDir;
  }
  if (settings.bridgePort) {
    bridgePort = Number(settings.bridgePort) || 6801;
    els.bridgeLabel.textContent = `Bridge :${bridgePort}`;
  }
}

async function loadHistory() {
  try {
    history = await invoke("get_history");
    renderHistory();
    if (view === "history") {
      setHidden(els.empty, visibleHistory().length > 0);
      updateEmptyMessage();
    }
  } catch (err) {
    toast(errorText(err), "bad");
  }
}

async function addDownload() {
  const url = els.url.value.trim();
  if (!url) {
    els.url.focus();
    return;
  }

  els.add.disabled = true;
  try {
    await invoke("add_download", {
      url,
      connections: Number(els.connections.value),
    });
    els.url.value = "";
    els.url.focus();
  } catch (err) {
    toast(errorText(err), "bad");
  } finally {
    els.add.disabled = false;
  }
}

async function changeFolder() {
  if (els.changeFolder.disabled) return;
  els.changeFolder.disabled = true;

  try {
    const selected = await invoke("plugin:dialog|open", {
      options: {
        directory: true,
        multiple: false,
        title: "Choose download folder",
        defaultPath: downloadDir || undefined,
      },
    });
    const path =
      typeof selected === "string"
        ? selected
        : selected?.path ?? selected?.url ?? null;

    if (!path) return;

    const settings = await invoke("set_download_dir", { path });
    applySettings(settings);
    toast(`New downloads will be saved to ${settings.downloadDir}`, "ok");
  } catch (err) {
    toast(errorText(err), "bad");
  } finally {
    els.changeFolder.disabled = false;
  }
}

els.add.addEventListener("click", addDownload);
els.url.addEventListener("keydown", (event) => {
  if (event.key === "Enter") addDownload();
});

els.changeFolder.addEventListener("click", changeFolder);
els.openFolder.addEventListener("click", async () => {
  try {
    await invoke("open_folder");
  } catch (err) {
    toast(errorText(err), "bad");
  }
});

els.browse.addEventListener("click", async () => {
  els.browse.disabled = true;
  try {
    await invoke("open_browser");
  } catch (err) {
    toast(errorText(err), "bad");
  } finally {
    els.browse.disabled = false;
  }
});

els.views.addEventListener("click", (event) => {
  const button = event.target.closest("button[data-view]");
  if (!button) return;
  view = button.dataset.view;
  applyView();
});

els.tabs.addEventListener("click", (event) => {
  const button = event.target.closest("button[data-filter]");
  if (!button) return;
  filter = button.dataset.filter;
  for (const child of els.tabs.children) {
    child.classList.toggle("active", child === button);
  }
  syncJobs();
});

els.historyTabs.addEventListener("click", (event) => {
  const button = event.target.closest("button[data-category]");
  if (!button) return;
  historyFilter = button.dataset.category;
  for (const child of els.historyTabs.children) {
    child.classList.toggle("active", child === button);
  }
  renderHistory();
  setHidden(els.empty, visibleHistory().length > 0);
  updateEmptyMessage();
});

els.clearHistory.addEventListener("click", async () => {
  if (history.length === 0) return;
  let ok = false;
  try {
    ok = await invoke("plugin:dialog|ask", {
      message: "Clear your download history? Files on disk are not deleted.",
      title: "Clear history",
      kind: "warning",
      okLabel: "Clear",
      cancelLabel: "Cancel",
    });
  } catch {
    ok = window.confirm("Clear your download history? Files on disk are not deleted.");
  }
  if (!ok) return;
  try {
    history = await invoke("clear_history");
    renderHistory();
    setHidden(els.empty, visibleHistory().length > 0);
    updateEmptyMessage();
    toast("History cleared", "ok");
  } catch (err) {
    toast(errorText(err), "bad");
  }
});

els.jobs.addEventListener("click", async (event) => {
  const button = event.target.closest("button[data-action]");
  if (!button || button.disabled) return;

  const row = button.closest(".job");
  const id = row?.dataset.id;
  if (!id) return;

  button.disabled = true;
  try {
    if (button.dataset.action === "pause") {
      await invoke("pause_job", { id });
    } else if (button.dataset.action === "resume") {
      await invoke("resume_job", { id });
    } else if (button.dataset.action === "folder") {
      await invoke("open_folder", { id });
    } else if (button.dataset.action === "remove") {
      await invoke("remove_job", { id, deleteFiles: false });
    }
  } catch (err) {
    toast(errorText(err), "bad");
  } finally {
    button.disabled = false;
  }
});

els.history.addEventListener("click", async (event) => {
  const button = event.target.closest("button[data-haction]");
  if (!button || button.disabled) return;

  const row = button.closest(".job");
  const id = row?.dataset.id;
  const entry = history.find((item) => item.id === id);
  if (!entry) return;

  button.disabled = true;
  try {
    if (button.dataset.haction === "open") {
      await invoke("open_file", { path: entry.path });
    } else if (button.dataset.haction === "folder") {
      await invoke("reveal_path", { path: entry.path });
    } else if (button.dataset.haction === "remove") {
      history = await invoke("remove_history", { id });
      renderHistory();
      setHidden(els.empty, visibleHistory().length > 0);
      updateEmptyMessage();
    }
  } catch (err) {
    toast(errorText(err), "bad");
  } finally {
    button.disabled = false;
  }
});

els.history.addEventListener("dblclick", async (event) => {
  if (event.target.closest("button")) return;
  const row = event.target.closest(".job");
  const entry = row && history.find((item) => item.id === row.dataset.id);
  if (!entry) return;
  try {
    await invoke("open_file", { path: entry.path });
  } catch (err) {
    toast(errorText(err), "bad");
  }
});

(async function init() {
  try {
    const settings = await invoke("get_settings");
    applySettings(settings);
    els.bridgeDot.className = "dot ok";

    const initial = await invoke("list_jobs");
    for (const job of initial) jobs.set(job.id, job);
    syncJobs();

    await loadHistory();
    applyView();

    await listen("job-update", (event) => {
      const job = event.payload;
      if (!job || !job.id) return;
      jobs.set(job.id, job);
      syncJobs();
    });

    await listen("job-removed", (event) => {
      jobs.delete(event.payload);
      syncJobs();
    });

    await listen("history-updated", () => {
      loadHistory();
    });
  } catch (err) {
    els.bridgeDot.className = "dot bad";
    toast(errorText(err), "bad");
  }
})();
