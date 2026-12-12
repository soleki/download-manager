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
  updateBtn: document.getElementById("update-btn"),
  updateLabel: document.getElementById("update-label"),
  views: document.getElementById("views"),
  tabs: document.getElementById("tabs"),
  categoryTabs: document.getElementById("category-tabs"),
  clearHistory: document.getElementById("clear-history"),
  downloadStats: document.getElementById("download-stats"),
  historySummary: document.getElementById("history-summary"),
  countActive: document.getElementById("count-active"),
  countDone: document.getElementById("count-done"),
  totalSpeed: document.getElementById("total-speed"),
  sideItems: [...document.querySelectorAll("[data-side-view]")],
  sideActiveCount: document.getElementById("side-active-count"),
  sideCompletedCount: document.getElementById("side-completed-count"),
  sidebarTorrents: document.getElementById("sidebar-torrents"),
  sidebarBandwidth: document.getElementById("sidebar-bandwidth"),
  sidebarSettings: document.getElementById("sidebar-settings"),
  storageLabel: document.getElementById("storage-label"),
  storageRingFill: document.getElementById("storage-ring-fill"),
  storageHealth: document.getElementById("storage-health"),
  metrics: document.getElementById("metrics"),
  speedSpark: document.getElementById("speed-spark"),
  browse: document.getElementById("browse"),
  settingsBtn: document.getElementById("settings"),
  settingsModal: document.getElementById("settings-modal"),
  settingsClose: document.getElementById("settings-close"),
  themeSwatches: [...document.querySelectorAll(".theme-swatch")],
  startWithWindows: document.getElementById("start-with-windows"),
  settingsVersion: document.getElementById("settings-version"),
  settingsCheckUpdate: document.getElementById("settings-check-update"),
  settingsInstallUpdate: document.getElementById("settings-install-update"),
  settingsOpenUpdate: document.getElementById("settings-open-update"),
  settingsUpdateStatus: document.getElementById("settings-update-status"),
  telegramAccount: document.getElementById("telegram-account"),
  telegramAccountLabel: document.getElementById("telegram-account-label"),
  tgModal: document.getElementById("tg-modal"),
  tgClose: document.getElementById("tg-close"),
  tgStatus: document.getElementById("tg-status"),
  tgSignedIn: document.getElementById("tg-signed-in"),
  tgAvatar: document.getElementById("tg-avatar"),
  tgName: document.getElementById("tg-name"),
  tgUsername: document.getElementById("tg-username"),
  tgLogout: document.getElementById("tg-logout"),
  tgLogin: document.getElementById("tg-login"),
  tgNamespace: document.getElementById("tg-namespace"),
  tgMethods: [...document.querySelectorAll(".tg-method")],
  tgCodeFields: document.getElementById("tg-code-fields"),
  tgPhone: document.getElementById("tg-phone"),
  tgCodeStart: document.getElementById("tg-code-start"),
  tgDesktopFields: document.getElementById("tg-desktop-fields"),
  tgDesktopPath: document.getElementById("tg-desktop-path"),
  tgDesktopBrowse: document.getElementById("tg-desktop-browse"),
  tgDesktopPasscode: document.getElementById("tg-desktop-passcode"),
  tgDesktopStart: document.getElementById("tg-desktop-start"),
  tgRunning: document.getElementById("tg-running"),
  tgRunningLabel: document.getElementById("tg-running-label"),
  tgOutput: document.getElementById("tg-output"),
  tgCodeSubmit: document.getElementById("tg-code-submit"),
  tgCode: document.getElementById("tg-code"),
  tgSubmit: document.getElementById("tg-submit"),
  tgQrHint: document.getElementById("tg-qr-hint"),
  tgCancel: document.getElementById("tg-cancel"),
  tgError: document.getElementById("tg-error"),
  toast: document.getElementById("toast"),
};

const jobs = new Map();
const rows = new Map();
const historyRows = new Map();
let filter = "all";
let view = "history";
let history = [];
let historyFilter = "all";
let downloadDir = "";
let toastTimer = null;
let updateUrl = "";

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
  archive: "Compressed",
  program: "Program",
  torrent: "Torrent",
  other: "Other",
};
const SOURCE_LABELS = {
  app: "App",
  extension: "Extension",
  browser: "Browser",
  telegram: "Telegram",
  mega: "Mega",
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
  chevron: svg('<path d="m6 9 6 6 6-6"/>'),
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
  // Filter by state
  if (filter === "all") {
    // In "all" view, show everything
  } else if (filter === "torrent") {
    if (job.kind !== "torrent") return false;
  } else if (filter === "downloading") {
    if (!isActive(job)) return false;
  } else if (filter === "completed") {
    if (job.state !== "completed") return false;
  } else if (filter === "paused") {
    if (job.state !== "paused") return false;
  } else if (filter === "error") {
    if (job.state !== "error") return false;
  }

  // Filter by view (active/completed)
  if (view === "active" && !isActive(job)) return false;
  if (view === "completed" && job.state !== "completed") return false;

  return true;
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

  // IDM-style meta: size, status, time left, speed
  const meta = document.createElement("div");
  meta.className = "job-meta";
  const size = document.createElement("span");
  size.className = "meta-size";
  const status = document.createElement("span");
  status.className = "meta-status";
  const timeLeft = document.createElement("span");
  timeLeft.className = "meta-timeleft";
  const speed = document.createElement("span");
  speed.className = "meta-speed";
  const error = document.createElement("span");
  error.className = "meta-error";
  meta.append(size, status, timeLeft, speed, error);

  // Multi-file jobs (Telegram albums, MEGA folders, torrents) can expand to
  // list every file with its own open/reveal buttons.
  const files = document.createElement("div");
  files.className = "job-files";
  files.hidden = true;

  main.append(head, url, progress, meta, files);

  const actions = document.createElement("div");
  actions.className = "job-actions";
  const filesToggle = makeAction("files", "Show files", ICONS.chevron);
  const pause = makeAction("pause", "Pause", ICONS.pause);
  const resume = makeAction("resume", "Resume", ICONS.play);
  const folder = makeAction("folder", "Show in folder", ICONS.folder);
  const remove = makeAction("remove", "Remove from list", ICONS.trash);
  actions.append(filesToggle, pause, resume, folder, remove);

  root.append(icon, main, actions);

  return {
    root, icon, name, badge, url, fill, size, status, timeLeft, speed, error,
    files, filesToggle, pause, resume, folder,
  };
}

function renderJobFiles(row, files) {
  const signature = files.map((file) => `${file.path}:${file.size}`).join("|");
  if (row.filesSignature === signature) return;
  row.filesSignature = signature;
  row.files.replaceChildren();
  for (const file of files) {
    const item = document.createElement("div");
    item.className = "job-file";

    const label = document.createElement("button");
    label.type = "button";
    label.className = "job-file-name";
    label.dataset.filePath = file.path;
    label.dataset.action = "file-open";
    label.textContent = file.name;
    label.title = file.path;

    const size = document.createElement("span");
    size.className = "job-file-size";
    size.textContent = formatBytes(file.size);

    const open = makeAction("file-open", "Open file", ICONS.open);
    open.dataset.filePath = file.path;
    const reveal = makeAction("file-folder", "Show in folder", ICONS.folder);
    reveal.dataset.filePath = file.path;

    item.append(label, size, open, reveal);
    row.files.append(item);
  }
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

  // IDM-style: Size (downloaded/total)
  const total = job.total > 0 ? ` / ${formatBytes(job.total)}` : "";
  setText(row.size, `${formatBytes(job.downloaded)}${total}`);

  // IDM-style: Status
  const statusText = STATE_LABELS[job.state] || job.state;
  setText(row.status, statusText);
  row.status.className = `meta-status ${job.state}`;

  // IDM-style: Time left (ETA for active downloads)
  const eta = isActive(job) ? formatEta(job.etaSecs) : "";
  setText(row.timeLeft, eta ? `Time left: ${eta}` : "");

  // IDM-style: Speed
  const speedText = isActive(job) ? formatSpeed(job.speedBps) : "";
  setText(row.speed, speedText);

  // Error
  const error = job.error || "";
  setText(row.error, error);
  row.error.title = error;

  const files = Array.isArray(job.files) ? job.files : [];
  const multiFile = files.length > 1;
  if (multiFile) renderJobFiles(row, files);
  setHidden(row.filesToggle, !multiFile);
  if (!multiFile) row.root.dataset.filesOpen = "";
  const openFiles = row.root.dataset.filesOpen === "1";
  setHidden(row.files, !multiFile || !openFiles);
  row.filesToggle.classList.toggle("active", multiFile && openFiles);

  setHidden(row.pause, !isActive(job));
  setHidden(row.resume, !(job.state === "paused" || job.state === "error"));
  setHidden(row.folder, !job.path);
}

function updateStats() {
  const all = [...jobs.values()];
  const active = all.filter(isActive);
  // Completed = finished jobs not yet recorded plus everything in history,
  // matching the unified list (avoids double-counting by path).
  const historyPaths = new Set(history.map((entry) => entry.path));
  const done =
    all.filter(
      (job) => job.state === "completed" && job.path && !historyPaths.has(job.path),
    ).length + history.length;
  els.countActive.textContent = String(active.length);
  els.countDone.textContent = String(done);
  if (els.sideActiveCount) els.sideActiveCount.textContent = `(${active.length})`;
  if (els.sideCompletedCount) els.sideCompletedCount.textContent = `(${done})`;

  const speed = active.reduce((sum, job) => sum + (Number(job.speedBps) || 0), 0);
  els.totalSpeed.textContent = formatSpeed(speed) || "0 B/s";
}

function updateEmptyMessage() {
  if (view === "history") {
    if (visibleHistory().length === 0) {
      els.emptyTitle.textContent = "No downloads yet";
      els.emptyText.textContent = "Paste a link or magnet above to get started.";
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

  const showEmpty = view === "all" || view === "active" || view === "completed";
  if (showEmpty) {
    setHidden(els.empty, list.length > 0);
    updateEmptyMessage();
  }
  updateStats();
}

const CATEGORY_EXTENSIONS = {
  video: ["mp4", "m4v", "mkv", "webm", "mov", "avi", "flv", "ts", "mpg", "mpeg", "wmv", "3gp"],
  audio: ["mp3", "m4a", "aac", "flac", "wav", "ogg", "opus", "wma"],
  image: ["jpg", "jpeg", "png", "gif", "webp", "avif", "bmp", "svg", "tiff", "ico"],
  document: ["pdf", "doc", "docx", "xls", "xlsx", "ppt", "pptx", "txt", "csv", "epub", "rtf", "odt", "ods"],
  archive: ["zip", "rar", "7z", "tar", "gz", "bz2", "xz", "zst", "iso"],
  program: ["exe", "msi", "apk", "dmg", "deb", "rpm", "appimage", "bin"],
};

function categoryFor(name, kind) {
  const dot = (name || "").lastIndexOf(".");
  const ext = dot >= 0 ? name.slice(dot + 1).toLowerCase() : "";
  for (const [category, extensions] of Object.entries(CATEGORY_EXTENSIONS)) {
    if (extensions.includes(ext)) return category;
  }
  return kind === "torrent" ? "torrent" : "other";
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
  badge.className = "badge completed";
  badge.textContent = "Completed";
  head.append(name, badge);

  // IDM-style meta for history: size, status, date, source
  const meta = document.createElement("div");
  meta.className = "job-meta history-meta";
  const size = document.createElement("span");
  size.className = "meta-size";
  const status = document.createElement("span");
  status.className = "meta-status completed";
  const date = document.createElement("span");
  date.className = "meta-date";
  const source = document.createElement("span");
  source.className = "meta-source";
  const error = document.createElement("span");
  error.className = "meta-error";
  meta.append(size, status, date, source, error);

  setText(size, formatBytes(entry.size));
  setText(status, "Completed");
  setText(date, formatDate(entry.completedAt));
  setText(source, SOURCE_LABELS[entry.source] || "App");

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
  return { type: "history", root, icon, name, badge, meta, path, open, folder, remove };
}

function unifiedEntries() {
  const items = [];

  // Get paths of history entries to avoid duplicates
  const historyPaths = new Set(history.map(e => e.path));

  // Active downloads (not completed) - sorted by start time (newest first)
  const activeJobs = [...jobs.values()].filter(job => job.state !== "completed");
  activeJobs.sort((a, b) => Number(b.startedAt) - Number(a.startedAt));
  for (const job of activeJobs) {
    items.push({
      type: "job",
      key: `job:${job.id}`,
      id: job.id,
      time: Number(job.startedAt) || 0,
      category: categoryFor(job.name, job.kind),
      job,
      isActive: true,
    });
  }

  // Completed jobs that are NOT yet in history
  const completedJobs = [...jobs.values()].filter(job => job.state === "completed" && job.path && !historyPaths.has(job.path));
  for (const job of completedJobs) {
    items.push({
      type: "job",
      key: `job:${job.id}`,
      id: job.id,
      time: Number(job.startedAt) || 0,
      category: categoryFor(job.name, job.kind),
      job,
      isActive: false,
    });
  }

  // History entries (most recent first) - these represent completed downloads
  for (const entry of history) {
    items.push({
      type: "history",
      key: `history:${entry.id}`,
      id: entry.id,
      time: (Number(entry.completedAt) || 0) * 1000,
      category: entry.category || "other",
      entry,
    });
  }

  // IDM-style list: oldest at the top, newest arrivals at the bottom.
  items.sort((a, b) => a.time - b.time);
  return items;
}

function visibleHistory() {
  // Show all downloads (active + completed + history) by default.
  return unifiedEntries()
    .filter((item) => historyFilter === "all" || item.category === historyFilter);
}

function syncHistory() {
  const list = visibleHistory();
  const wanted = new Set(list.map((item) => item.key));

  for (const [key, row] of historyRows) {
    if (!wanted.has(key)) {
      row.root.remove();
      historyRows.delete(key);
    }
  }

  const previousLast = els.history.lastElementChild?.dataset.key || "";
  let cursor = els.history.firstChild;

  for (const item of list) {
    let row = historyRows.get(item.key);
    if (!row) {
      row = item.type === "job" ? createRow(item.job) : createHistoryRow(item.entry);
      row.root.dataset.key = item.key;
      historyRows.set(item.key, row);
    }
    if (item.type === "job") updateRow(row, item.job);

    if (row.root !== cursor) els.history.insertBefore(row.root, cursor);
    cursor = row.root.nextSibling;
  }

  for (const child of [...els.history.children]) {
    if (!child.dataset.key || !wanted.has(child.dataset.key)) child.remove();
  }

  const lastKey = els.history.lastElementChild?.dataset.key || "";
  if (lastKey && lastKey !== previousLast) {
    els.history.scrollTop = els.history.scrollHeight;
  }

  const total = history.reduce((sum, entry) => sum + (Number(entry.size) || 0), 0);
  const count = history.length;
  els.historySummary.textContent =
    count === 0 ? "0 files" : `${count} file${count === 1 ? "" : "s"} · ${formatBytes(total)}`;

  if (view === "history") {
    setHidden(els.empty, list.length > 0);
    updateEmptyMessage();
  }

  updateStats();
}

function applyView() {
  const isAll = view === "all";
  const isActive = view === "active";
  const isCompleted = view === "completed";
  const isHistory = view === "history";

  // Use history list container for unified views (all, history, completed)
  const useUnifiedList = isAll || isHistory || isCompleted;

  setHidden(els.jobs, useUnifiedList);
  setHidden(els.history, !useUnifiedList);

  // Show filter tabs (Downloading, Paused, etc.) for active-heavy views
  const showFilterTabs = isAll || isActive || isCompleted;
  setHidden(els.tabs, !showFilterTabs);

  // Always show category tabs
  setHidden(els.categoryTabs, false);

  // The metrics ribbon stays visible in every view.
  setHidden(els.downloadStats, false);
  setHidden(els.historySummary, !isHistory);
  setHidden(els.clearHistory, !isHistory);

  for (const button of els.views.children) {
    button.classList.toggle("active", button.dataset.view === view);
  }

  if (useUnifiedList) {
    syncHistory();
  } else {
    syncJobs();
  }

  const visible = useUnifiedList ? visibleHistory() : [...jobs.values()].filter(matches);
  setHidden(els.empty, visible.length > 0);
  updateEmptyMessage();
  updateSidebarActive();
}

function updateSidebarActive() {
  for (const button of els.sideItems) {
    button.classList.toggle("active", button.dataset.sideView === view);
  }
  if (els.sidebarTorrents) {
    els.sidebarTorrents.classList.toggle(
      "active",
      view === "all" && historyFilter === "torrent",
    );
  }
}

function toast(message, kind = "bad") {
  els.toast.textContent = message;
  els.toast.className = `toast show ${kind}`;
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => {
    els.toast.className = "toast";
  }, 4600);
}

function applyTheme(theme) {
  const selected = window.DMTheme ? window.DMTheme.apply(theme) : "blue";
  for (const button of els.themeSwatches) {
    button.setAttribute(
      "aria-pressed",
      button.dataset.theme === selected ? "true" : "false",
    );
  }
  return selected;
}

function applySettings(settings) {
  if (settings.downloadDir) {
    downloadDir = settings.downloadDir;
    els.folderPath.textContent = downloadDir;
    els.folderPath.title = downloadDir;
    refreshStorage();
  }
  applyTheme(settings.theme || "blue");
  els.startWithWindows.checked = settings.startWithWindows === true;
  if (settings.version) {
    els.settingsVersion.textContent = settings.version;
  }
}

// Ring circumference for r=18.
const STORAGE_RING_C = 113.097;

async function refreshStorage() {
  if (!downloadDir) return;
  try {
    const disk = await invoke("disk_space", { path: downloadDir });
    if (disk && disk.totalBytes > 0) {
      const free = formatBytes(disk.freeBytes);
      setText(els.storageLabel, `${downloadDir} • ${free} free`);
      els.storageLabel.title = downloadDir;
      setText(els.storageHealth, `${downloadDir} (${free} free)`);
      els.storageHealth.title = downloadDir;
      const fraction = Math.max(0, Math.min(1, disk.freeBytes / disk.totalBytes));
      els.storageRingFill.style.strokeDasharray = `${(fraction * STORAGE_RING_C).toFixed(1)} ${STORAGE_RING_C.toFixed(1)}`;
      return;
    }
  } catch {
    /* fall through to the plain folder label */
  }
  setText(els.storageLabel, downloadDir);
  els.storageLabel.title = downloadDir;
  setText(els.storageHealth, downloadDir);
  els.storageHealth.title = downloadDir;
}

// Live speed sparkline: one sample per second from the active jobs.
const speedSamples = [];

function drawSparkline() {
  const canvas = els.speedSpark;
  if (!canvas) return;
  const ctx = canvas.getContext("2d");
  if (!ctx) return;
  const width = canvas.width;
  const height = canvas.height;
  ctx.clearRect(0, 0, width, height);
  if (speedSamples.length < 2) return;
  const max = Math.max(...speedSamples, 1);
  const gradient = ctx.createLinearGradient(0, 0, width, 0);
  gradient.addColorStop(0, "#8b5cf6");
  gradient.addColorStop(1, "#22d3ee");
  ctx.beginPath();
  speedSamples.forEach((value, index) => {
    const x = 2 + (index / 39) * (width - 4);
    const y = height - 3 - (value / max) * (height - 9);
    if (index === 0) ctx.moveTo(x, y);
    else ctx.lineTo(x, y);
  });
  ctx.strokeStyle = gradient;
  ctx.lineWidth = 2;
  ctx.lineJoin = "round";
  ctx.lineCap = "round";
  ctx.stroke();
}

function sampleSpeed() {
  const speed = [...jobs.values()]
    .filter(isActive)
    .reduce((sum, job) => sum + (Number(job.speedBps) || 0), 0);
  speedSamples.push(speed);
  if (speedSamples.length > 40) speedSamples.shift();
  drawSparkline();
}

async function loadHistory() {
  try {
    history = await invoke("get_history");
    syncHistory();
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

for (const button of els.sideItems) {
  button.addEventListener("click", () => {
    view = button.dataset.sideView;
    applyView();
  });
}

els.sidebarTorrents?.addEventListener("click", () => {
  view = "all";
  historyFilter = "torrent";
  for (const child of els.categoryTabs.children) {
    child.classList.toggle("active", child.dataset.category === "torrent");
  }
  applyView();
});

els.sidebarSettings?.addEventListener("click", openSettings);

els.sidebarBandwidth?.addEventListener("click", () => {
  els.metrics?.scrollIntoView({ behavior: "smooth", block: "nearest" });
  els.metrics?.classList.remove("flash");
  void els.metrics?.offsetWidth;
  els.metrics?.classList.add("flash");
  setTimeout(() => els.metrics?.classList.remove("flash"), 1500);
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

els.categoryTabs.addEventListener("click", (event) => {
  const button = event.target.closest("button[data-category]");
  if (!button) return;
  historyFilter = button.dataset.category;
  for (const child of els.categoryTabs.children) {
    child.classList.toggle("active", child === button);
  }
  if (view === "history" || view === "all" || view === "completed") {
    syncHistory();
  } else {
    syncJobs();
  }
  updateSidebarActive();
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
    syncHistory();
    setHidden(els.empty, visibleHistory().length > 0);
    updateEmptyMessage();
    toast("History cleared", "ok");
  } catch (err) {
    toast(errorText(err), "bad");
  }
});

async function removeJobWithConfirm(id, row) {
  const label = row?.querySelector(".job-name")?.textContent || "this download";
  if (!window.confirm(`Delete "${label}" and its file(s)?`)) return;
  await invoke("remove_job", { id, deleteFiles: true });
}

async function handleFileAction(button, row) {
  if (!row) return false;
  if (button.dataset.action === "files") {
    const open = row.dataset.filesOpen === "1";
    row.dataset.filesOpen = open ? "" : "1";
    const panel = row.querySelector(".job-files");
    if (panel) panel.hidden = open;
    button.classList.toggle("active", !open);
    button.title = open ? "Show files" : "Hide files";
    return true;
  }

  const path = button.dataset.filePath;
  if (!path) return false;
  if (button.dataset.action === "file-folder") {
    await invoke("reveal_path", { path });
  } else {
    await invoke("open_file", { path });
  }
  return true;
}

els.jobs.addEventListener("click", async (event) => {
  const button = event.target.closest("button[data-action]");
  if (!button || button.disabled) return;

  const row = button.closest(".job");
  const id = row?.dataset.id;
  if (!id) return;

  button.disabled = true;
  try {
    if (await handleFileAction(button, row)) return;
    if (button.dataset.action === "pause") {
      await invoke("pause_job", { id });
    } else if (button.dataset.action === "resume") {
      await invoke("resume_job", { id });
    } else if (button.dataset.action === "folder") {
      await invoke("open_folder", { id });
    } else if (button.dataset.action === "remove") {
      await removeJobWithConfirm(id, row);
    }
  } catch (err) {
    toast(errorText(err), "bad");
  } finally {
    button.disabled = false;
  }
});

els.history.addEventListener("click", async (event) => {
  const button = event.target.closest("button");
  if (!button || button.disabled) return;

  const row = button.closest(".job");
  const key = row?.dataset.key || "";
  const [type, ...rest] = key.split(":");
  const id = rest.join(":");
  if (!type || !id) return;

  button.disabled = true;
  try {
    if (await handleFileAction(button, row)) return;
    if (type === "job") {
      if (button.dataset.action === "pause") {
        await invoke("pause_job", { id });
      } else if (button.dataset.action === "resume") {
        await invoke("resume_job", { id });
      } else if (button.dataset.action === "folder") {
        await invoke("open_folder", { id });
      } else if (button.dataset.action === "remove") {
        await removeJobWithConfirm(id, row);
      }
    } else {
      const entry = history.find((item) => item.id === id);
      if (!entry) return;
      if (button.dataset.haction === "open") {
        await invoke("open_file", { path: entry.path });
      } else if (button.dataset.haction === "folder") {
        await invoke("reveal_path", { path: entry.path });
      } else if (button.dataset.haction === "remove") {
        history = await invoke("remove_history", { id });
        syncHistory();
        setHidden(els.empty, visibleHistory().length > 0);
        updateEmptyMessage();
      }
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
  const key = row?.dataset.key || "";
  const [type, ...rest] = key.split(":");
  if (type !== "history") return;
  const entry = history.find((item) => item.id === rest.join(":"));
  if (!entry) return;
  try {
    await invoke("open_file", { path: entry.path });
  } catch (err) {
    toast(errorText(err), "bad");
  }
});

/* ---------- Telegram account ---------- */

let tgSession = null;
let tgQrTimer = null;
let tgMethod = "";
let tgStarting = false;
let tgPendingEvents = [];

function setTgError(message) {
  els.tgError.textContent = message || "";
  els.tgError.hidden = !message;
}

function setTgRunning(running) {
  els.tgRunning.hidden = !running;
  for (const button of els.tgMethods) button.disabled = running;
  if (!running) {
    els.tgCodeSubmit.hidden = true;
    els.tgQrHint.hidden = true;
  }
}

function stopTgQrTimer() {
  if (tgQrTimer) {
    clearInterval(tgQrTimer);
    tgQrTimer = null;
  }
}

function appendTgOutput(text) {
  let clean = String(text || "").replace(/\x1b\[[0-9;?]*[ -/]*[@-~]/g, "");
  const marker = "Scan this QR code with Telegram mobile app:";
  const markerAt = clean.lastIndexOf(marker);
  if (markerAt >= 0) {
    clean = clean.slice(markerAt);
    els.tgOutput.textContent = "";
  }
  els.tgOutput.textContent = (els.tgOutput.textContent + clean).slice(-30000);
  els.tgOutput.scrollTop = els.tgOutput.scrollHeight;
}

function resetTgMethod() {
  tgMethod = "";
  for (const button of els.tgMethods) button.dataset.active = "false";
  els.tgCodeFields.hidden = true;
  els.tgDesktopFields.hidden = true;
  setTgError("");
}

async function refreshTelegramStatus() {
  try {
    const status = await invoke("get_telegram_auth_status");
    if (status?.namespace) els.tgNamespace.value = status.namespace;

    if (status?.error) {
      els.tgStatus.textContent = `Telegram unavailable: ${status.error}`;
      els.tgSignedIn.hidden = true;
      els.telegramAccountLabel.textContent = "Telegram";
      return;
    }

    if (status?.isLoggedIn) {
      const name =
        status.firstName || status.username || `User ${status.userId || ""}`.trim() || "Telegram";
      els.tgSignedIn.hidden = false;
      els.tgName.textContent = name;
      els.tgAvatar.textContent = (name[0] || "T").toUpperCase();
      els.tgUsername.textContent = status.username
        ? `@${status.username}`
        : status.userId
          ? `User ${status.userId}`
          : "Signed in";
      els.tgStatus.textContent = `Signed in${status.namespace ? ` · ${status.namespace}` : ""}`;
      els.telegramAccountLabel.textContent = name.length > 14 ? "Telegram" : name;
    } else {
      els.tgSignedIn.hidden = true;
      els.tgStatus.textContent = status?.namespace
        ? `Not signed in · ${status.namespace}`
        : "Not signed in";
      els.telegramAccountLabel.textContent = "Telegram";
    }
  } catch (err) {
    els.tgStatus.textContent = `Could not check Telegram: ${errorText(err)}`;
    els.tgSignedIn.hidden = true;
    els.telegramAccountLabel.textContent = "Telegram";
  }
}

async function openTelegramModal() {
  els.tgModal.hidden = false;
  resetTgMethod();
  setTgRunning(false);
  els.tgOutput.textContent = "";
  await refreshTelegramStatus();
}

function closeTelegramModal() {
  els.tgModal.hidden = true;
  tgPendingEvents = [];
  tgStarting = false;
  if (tgSession != null) cancelTelegramLogin();
}

async function startTelegramLogin(method) {
  tgMethod = method;
  resetTgMethod();
  tgMethod = method;
  for (const button of els.tgMethods) {
    button.dataset.active = String(button.dataset.method === method);
  }
  setTgError("");

  const args = {
    method,
    namespace: els.tgNamespace.value.trim() || "default",
  };

  if (method === "code") {
    const phone = els.tgPhone.value.trim();
    if (!phone) {
      setTgError("Enter your phone number in international format first.");
      els.tgPhone.focus();
      return;
    }
    args.phone = phone;
  }

  if (method === "desktop") {
    const path = els.tgDesktopPath.value.trim();
    if (!path) {
      setTgError("Choose your Telegram Desktop / tdata folder first.");
      els.tgDesktopPath.focus();
      return;
    }
    args.desktop = path;
    args.passcode = els.tgDesktopPasscode.value;
  }

  els.tgOutput.textContent = "";
  els.tgRunningLabel.textContent =
    method === "qr"
      ? "Waiting for the QR code…"
      : method === "code"
        ? "Waiting for the login code…"
        : "Importing the Telegram Desktop session…";
  els.tgCodeSubmit.hidden = method !== "code";
  els.tgQrHint.hidden = method !== "qr";
  setTgRunning(true);

  tgStarting = true;
  tgPendingEvents = [];
  try {
    tgSession = await invoke("telegram_login_start", args);
    tgStarting = false;
    if (method === "qr") {
      stopTgQrTimer();
      tgQrTimer = setInterval(() => {
        if (tgSession == null) return;
        invoke("telegram_login_input", { session: tgSession, value: "" }).catch(() => {});
      }, 2500);
    }
    // tdln can print its first prompt before the invoke resolves. Replay those
    // events now that the session id is known.
    const queued = tgPendingEvents;
    tgPendingEvents = [];
    for (const event of queued) {
      if (event.payload?.session === tgSession) handleTelegramLoginEvent(event);
    }
  } catch (err) {
    tgStarting = false;
    tgPendingEvents = [];
    tgSession = null;
    setTgRunning(false);
    setTgError(errorText(err));
  }
}

async function submitTelegramCode() {
  if (tgSession == null) return;
  const value = els.tgCode.value.trim();
  if (!value) {
    setTgError("Enter the code Telegram sent you, or your 2FA password.");
    els.tgCode.focus();
    return;
  }
  try {
    await invoke("telegram_login_input", { session: tgSession, value });
    els.tgCode.value = "";
    setTgError("");
    els.tgRunningLabel.textContent = "Verifying with Telegram…";
  } catch (err) {
    setTgError(errorText(err));
  }
}

async function cancelTelegramLogin() {
  if (tgSession == null) return;
  const session = tgSession;
  tgSession = null;
  stopTgQrTimer();
  try {
    await invoke("telegram_login_cancel", { session });
  } catch {
    // The process may have exited already.
  }
  setTgRunning(false);
}

async function logoutTelegram() {
  try {
    await invoke("telegram_logout", {
      namespace: els.tgNamespace.value.trim() || "default",
    });
    toast("Logged out of Telegram", "ok");
    await refreshTelegramStatus();
  } catch (err) {
    setTgError(errorText(err));
  }
}

els.telegramAccount.addEventListener("click", openTelegramModal);
els.tgClose.addEventListener("click", closeTelegramModal);
els.tgModal.addEventListener("click", (event) => {
  if (event.target === els.tgModal) closeTelegramModal();
});
els.tgLogout.addEventListener("click", logoutTelegram);

for (const button of els.tgMethods) {
  button.addEventListener("click", () => {
    const method = button.dataset.method;
    if (method === "qr") {
      tgMethod = "qr";
      els.tgCodeFields.hidden = true;
      els.tgDesktopFields.hidden = true;
      startTelegramLogin("qr");
    } else if (method === "code") {
      tgMethod = "code";
      els.tgCodeFields.hidden = false;
      els.tgDesktopFields.hidden = true;
      setTgError("");
      els.tgPhone.focus();
    } else {
      tgMethod = "desktop";
      els.tgCodeFields.hidden = true;
      els.tgDesktopFields.hidden = false;
      setTgError("");
      els.tgDesktopPath.focus();
    }
  });
}

els.tgCodeStart.addEventListener("click", () => startTelegramLogin("code"));
els.tgDesktopStart.addEventListener("click", () => startTelegramLogin("desktop"));
els.tgSubmit.addEventListener("click", submitTelegramCode);
els.tgCode.addEventListener("keydown", (event) => {
  if (event.key === "Enter") submitTelegramCode();
});
els.tgCancel.addEventListener("click", cancelTelegramLogin);

els.tgDesktopBrowse.addEventListener("click", async () => {
  try {
    const selected = await invoke("plugin:dialog|open", {
      options: {
        directory: true,
        multiple: false,
        title: "Choose Telegram Desktop tdata folder",
      },
    });
    const path = typeof selected === "string" ? selected : selected?.path ?? null;
    if (path) els.tgDesktopPath.value = path;
  } catch (err) {
    setTgError(errorText(err));
  }
});

els.tgNamespace.addEventListener("change", async () => {
  if (tgSession != null) return;
  try {
    await invoke("set_telegram_namespace", {
      namespace: els.tgNamespace.value.trim() || "default",
    });
    await refreshTelegramStatus();
  } catch (err) {
    setTgError(errorText(err));
  }
});

async function handleTelegramLoginEvent(event) {
  const payload = event.payload || {};
  if (tgStarting && tgSession == null) {
    if (tgPendingEvents.length < 200) tgPendingEvents.push(event);
    return;
  }
  if (payload.session !== tgSession) return;

  if (event.event === "telegram-login-output") {
    appendTgOutput(payload.text);
    return;
  }

  // telegram-login-exit
  tgSession = null;
  stopTgQrTimer();
  setTgRunning(false);
  if (payload.success) {
    toast(`Signed in to Telegram${payload.namespace ? ` (${payload.namespace})` : ""}`, "ok");
    els.tgOutput.textContent = "";
    await refreshTelegramStatus();
  } else {
    const tail = els.tgOutput.textContent.trim().split("\n").filter(Boolean).slice(-1)[0] || "";
    setTgError(
      tail
        ? `Telegram sign-in failed: ${tail}`
        : "Telegram sign-in failed. Check the details above and try again.",
    );
  }
}

async function openUpdate() {
  if (!updateUrl) return;
  try {
    await invoke("open_external_url", { url: updateUrl });
  } catch (err) {
    toast(errorText(err), "bad");
  }
}

async function refreshUpdate() {
  try {
    const info = await invoke("check_for_update");
    if (!info || !info.available || !info.url) {
      els.updateBtn.hidden = true;
      updateUrl = "";
      if (info && info.current) els.settingsVersion.textContent = info.current;
      return info;
    }
    updateUrl = info.url;
    els.updateLabel.textContent = info.latest ? `Update ${info.latest}` : "Update";
    els.updateBtn.title = info.latest
      ? `Download Manager ${info.latest} is available — click to open the release page`
      : "A newer version is available — click to open the release page";
    els.updateBtn.hidden = false;
    return info;
  } catch {
    els.updateBtn.hidden = true;
    return null;
  }
}

function setUpdateStatus(message, kind = "") {
  els.settingsUpdateStatus.textContent = message || "";
  els.settingsUpdateStatus.className = `settings-status${kind ? ` ${kind}` : ""}`;
}

async function checkUpdateFromSettings() {
  els.settingsCheckUpdate.disabled = true;
  setUpdateStatus("Checking GitHub…");
  try {
    const info = await refreshUpdate();
    if (!info) {
      els.settingsInstallUpdate.hidden = true;
      els.settingsOpenUpdate.hidden = true;
      setUpdateStatus(
        "Could not reach GitHub. Check your connection and try again.",
        "bad",
      );
      return;
    }
    if (info.current) els.settingsVersion.textContent = info.current;
    if (info.available && info.url) {
      // Prefer the in-app installer; the release page stays as a fallback.
      els.settingsInstallUpdate.hidden = !info.assetUrl;
      els.settingsOpenUpdate.hidden = false;
      setUpdateStatus(`Version ${info.latest} is available.`, "ok");
    } else {
      els.settingsInstallUpdate.hidden = true;
      els.settingsOpenUpdate.hidden = true;
      setUpdateStatus(`You have the latest version (${info.current}).`);
    }
  } finally {
    els.settingsCheckUpdate.disabled = false;
  }
}

async function installUpdate() {
  els.settingsInstallUpdate.disabled = true;
  els.settingsCheckUpdate.disabled = true;
  setUpdateStatus("Downloading update…");
  try {
    // On success the backend installs the new exe and exits the app (a helper
    // script swaps the file and relaunches), so this promise may never
    // resolve — the catch below only matters for real failures.
    await invoke("download_and_install_update");
    setUpdateStatus("Update installed. Restarting…", "ok");
  } catch (err) {
    setUpdateStatus(errorText(err), "bad");
    els.settingsInstallUpdate.disabled = false;
    els.settingsCheckUpdate.disabled = false;
  }
}

async function openSettings() {
  els.settingsModal.hidden = false;
  setUpdateStatus("");
  try {
    const settings = await invoke("get_settings");
    applySettings(settings);
  } catch (err) {
    toast(errorText(err), "bad");
  }
  checkUpdateFromSettings();
}

function closeSettings() {
  els.settingsModal.hidden = true;
}

for (const button of els.themeSwatches) {
  button.addEventListener("click", async () => {
    const previous = window.DMTheme ? window.DMTheme.current() : "blue";
    const theme = button.dataset.theme;
    applyTheme(theme);
    try {
      const settings = await invoke("set_theme", { theme });
      applySettings(settings);
    } catch (err) {
      applyTheme(previous);
      toast(errorText(err), "bad");
    }
  });
}

els.startWithWindows.addEventListener("change", async () => {
  const enabled = els.startWithWindows.checked;
  els.startWithWindows.disabled = true;
  try {
    const settings = await invoke("set_start_with_windows", { enabled });
    applySettings(settings);
    toast(
      enabled
        ? "Download Manager will start with Windows in the tray"
        : "Start with Windows disabled",
      "ok",
    );
  } catch (err) {
    els.startWithWindows.checked = !enabled;
    toast(errorText(err), "bad");
  } finally {
    els.startWithWindows.disabled = false;
  }
});

els.settingsBtn.addEventListener("click", openSettings);
els.settingsClose.addEventListener("click", closeSettings);
els.settingsModal.addEventListener("click", (event) => {
  if (event.target === els.settingsModal) closeSettings();
});
document.addEventListener("keydown", (event) => {
  if (event.key === "Escape" && !els.settingsModal.hidden) closeSettings();
});
els.settingsCheckUpdate.addEventListener("click", checkUpdateFromSettings);
els.settingsInstallUpdate.addEventListener("click", installUpdate);
els.settingsOpenUpdate.addEventListener("click", openUpdate);

// The top-bar button opens Settings (where the in-app installer lives)
// instead of sending the user to the browser.
els.updateBtn.addEventListener("click", openSettings);

(async function init() {
  try {
    const settings = await invoke("get_settings");
    applySettings(settings);
    refreshUpdate();
    setInterval(refreshUpdate, 6 * 60 * 60 * 1000);
    sampleSpeed();
    setInterval(sampleSpeed, 1000);

    const initial = await invoke("list_jobs");
    for (const job of initial) jobs.set(job.id, job);
    syncJobs();

    await loadHistory();
    applyView();

    await listen("update-download-progress", (event) => {
      const progress = event.payload || {};
      if (progress.total > 0) {
        setUpdateStatus(
          `Downloading update… ${formatBytes(progress.received)} of ${formatBytes(progress.total)}`,
        );
      } else {
        setUpdateStatus("Downloading update…");
      }
    });

    await listen("job-update", (event) => {
      const job = event.payload;
      if (!job || !job.id) return;
      jobs.set(job.id, job);
      const useUnified = view === "all" || view === "history" || view === "completed";
      if (useUnified) syncHistory();
      else syncJobs();
    });

    await listen("job-removed", (event) => {
      jobs.delete(event.payload);
      const useUnified = view === "all" || view === "history" || view === "completed";
      if (useUnified) syncHistory();
      else syncJobs();
    });

    await listen("history-updated", () => {
      loadHistory();
    });

    await listen("telegram-login-output", (event) => {
      handleTelegramLoginEvent({ event: "telegram-login-output", payload: event.payload });
    });
    await listen("telegram-login-exit", (event) => {
      handleTelegramLoginEvent({ event: "telegram-login-exit", payload: event.payload });
    });
  } catch (err) {
    toast(errorText(err), "bad");
  }
})();
