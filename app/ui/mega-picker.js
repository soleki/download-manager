const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;

const els = {
  title: document.getElementById("picker-title"),
  fileList: document.getElementById("file-list"),
  selectionInfo: document.getElementById("selection-info"),
  selectAll: document.getElementById("select-all"),
  deselectAll: document.getElementById("deselect-all"),
  folder: document.getElementById("folder"),
  browse: document.getElementById("browse"),
  start: document.getElementById("start"),
  cancel: document.getElementById("cancel"),
  error: document.getElementById("error"),
  counter: document.getElementById("counter"),
  sourceInfo: document.getElementById("source-info"),
};

let currentFiles = [];
let currentFolders = [];
let currentUrl = "";
let loadingUrl = "";
let busy = false;

function errorText(err) {
  if (typeof err === "string") return err;
  if (err && typeof err === "object") return err.message || JSON.stringify(err);
  return String(err);
}

function showError(message) {
  els.error.textContent = message || "";
  els.error.hidden = !message;
}

function clear() {
  currentFiles = [];
  currentFolders = [];
  currentUrl = "";
  els.fileList.innerHTML = "";
  els.selectionInfo.textContent = "0 of 0 files selected";
  els.counter.hidden = true;
  showError("");
  els.start.disabled = true;
  els.cancel.disabled = true;
}

function formatBytes(bytes) {
  if (bytes === 0) return "0 B";
  const k = 1024;
  const sizes = ["B", "KB", "MB", "GB", "TB"];
  const i = Math.floor(Math.log(bytes) / Math.log(k));
  return parseFloat((bytes / Math.pow(k, i)).toFixed(2)) + " " + sizes[i];
}

function getFileIcon(mimeType, isFolder) {
  if (isFolder) {
    return `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V7Z"/></svg>`;
  }
  if (mimeType && mimeType.startsWith("image/")) {
    return `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><rect x="3" y="3" width="18" height="18" rx="2"/><circle cx="9" cy="9" r="2"/><path d="m21 15-3.086-3.086a2 2 0 0 0-2.828 0L6 21"/></svg>`;
  } else if (mimeType && mimeType.startsWith("video/")) {
    return `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><rect x="2" y="2" width="20" height="20" rx="2.18"/><path d="M22 12A10 10 0 0 0 12 2"/><path d="M10 8l6 4-6 4V8Z"/></svg>`;
  } else if (mimeType && mimeType.startsWith("audio/")) {
    return `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M9 18V5l12-2v13"/><circle cx="6" cy="18" r="3"/><circle cx="18" cy="16" r="3"/></svg>`;
  } else {
    return `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8Z"/><polyline points="14 2 14 8 20 8"/><path d="M16 13H8"/><path d="M16 17H8"/><path d="M10 9H8"/></svg>`;
  }
}

function renderFileItem(file, index) {
  const li = document.createElement("li");
  li.className = "file-item";
  li.dataset.index = index;
  li.dataset.handle = file.handle;
  li.dataset.isFolder = file.is_folder;
  li.setAttribute("role", "option");
  li.setAttribute("aria-selected", file.selected);

  const checkbox = document.createElement("input");
  checkbox.type = "checkbox";
  checkbox.className = "file-checkbox";
  checkbox.checked = file.selected;
  checkbox.addEventListener("change", () => toggleFile(index));

  const icon = document.createElement("div");
  icon.className = "file-icon";
  icon.innerHTML = getFileIcon(file.mime_type, file.is_folder);

  const info = document.createElement("div");
  info.className = "file-info";

  const name = document.createElement("div");
  name.className = "file-name";
  name.textContent = file.name;
  name.title = file.name;

  const meta = document.createElement("div");
  meta.className = "file-meta";
  if (file.is_folder) {
    meta.textContent = `Folder · ${file.children?.length || 0} items`;
  } else {
    const remotePath = file.path && file.path !== file.name ? ` · ${file.path}` : "";
    meta.textContent = `${formatBytes(file.size)} · ${file.mime_type || "File"}${remotePath}`;
  }

  info.append(name, meta);

  li.append(checkbox, icon, info);

  li.addEventListener("click", (e) => {
    if (e.target === checkbox) return;
    toggleFile(index);
  });

  return li;
}

function toggleFile(index) {
  const file = currentFiles[index];
  if (!file) return;
  file.selected = !file.selected;
  renderFiles();
  updateSelectionInfo();
}

function renderFiles() {
  els.fileList.innerHTML = "";
  currentFiles.forEach((file, index) => {
    els.fileList.appendChild(renderFileItem(file, index));
  });
}

function updateSelectionInfo() {
  const selected = currentFiles.filter(f => f.selected).length;
  const total = currentFiles.length;
  els.selectionInfo.textContent = `${selected} of ${total} file${total !== 1 ? "s" : ""} selected`;
  els.start.disabled = selected === 0;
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
    const path = typeof selected === "string" ? selected : selected?.path ?? selected?.url ?? null;
    if (path) els.folder.value = path;
  } catch (err) {
    showError(errorText(err));
  }
}

async function startDownload() {
  if (busy) return;
  const folder = els.folder.value.trim();
  if (!folder) {
    showError("Choose a download folder.");
    els.folder.focus();
    return;
  }

  const selectedFiles = currentFiles.filter(f => f.selected && !f.is_folder);
  if (selectedFiles.length === 0) {
    showError("Select at least one file to download.");
    return;
  }

  busy = true;
  els.start.disabled = true;
  els.cancel.disabled = true;
  showError("");
  els.sourceInfo.textContent = "Downloading selected files…";

  let success = false;
  try {
    const result = await invoke("download_mega_files", {
      files: selectedFiles.map(f => ({ ...f, selected: true })),
      destDir: folder,
      url: currentUrl,
    });
    const count = Array.isArray(result) ? result.length : 0;
    els.sourceInfo.textContent = count
      ? `Downloaded ${count} file${count === 1 ? "" : "s"} to ${folder}`
      : "Download finished";
    els.title.textContent = "Download Complete";
    success = true;
  } catch (err) {
    showError(errorText(err));
  } finally {
    busy = false;
    els.cancel.disabled = false;
    els.start.disabled = success ? true : !currentFiles.some(f => f.selected && !f.is_folder);
  }
}

async function cancel() {
  if (busy) return;
  busy = true;
  els.start.disabled = true;
  els.cancel.disabled = true;
  try {
    clear();
  } finally {
    busy = false;
  }
}

async function loadMegaContent(url) {
  if (loadingUrl === url) return;
  loadingUrl = url;
  currentUrl = url;
  els.title.textContent = "Loading Mega link…";
  els.sourceInfo.textContent = url;
  els.counter.hidden = true;
  showError("");
  els.start.disabled = true;
  els.cancel.disabled = true;

  try {
    const data = await invoke("get_mega_content", { url });
    currentFiles = data.files.map((f, i) => ({
      ...f,
      selected: !f.is_folder,
      _index: i,
    }));
    currentFolders = data.folders || [];
    renderFiles();
    updateSelectionInfo();
    els.counter.hidden = false;
    els.counter.textContent = `${currentFiles.length} file${currentFiles.length !== 1 ? "s" : ""} found`;
    els.title.textContent = currentFiles.length ? "Mega Files Found" : "No Files Found";
    els.sourceInfo.textContent = `Mega: ${url}`;
    els.start.disabled = currentFiles.filter(f => f.selected).length === 0;
    els.cancel.disabled = false;
  } catch (err) {
    const message = errorText(err);
    clear();
    els.title.textContent = "Mega Files";
    showError(message);
  } finally {
    if (loadingUrl === url) loadingUrl = "";
  }
}

els.browse.addEventListener("click", browse);
els.selectAll.addEventListener("click", () => {
  currentFiles.forEach(f => f.selected = true);
  renderFiles();
  updateSelectionInfo();
});
els.deselectAll.addEventListener("click", () => {
  currentFiles.forEach(f => f.selected = false);
  renderFiles();
  updateSelectionInfo();
});
els.start.addEventListener("click", startDownload);
els.cancel.addEventListener("click", cancel);
els.folder.addEventListener("keydown", (e) => {
  if (e.key === "Enter") startDownload();
});

document.addEventListener("keydown", (e) => {
  if (e.key === "Escape") {
    e.preventDefault();
    cancel();
  }
  if (e.key === "Enter" && !e.shiftKey && e.target !== els.browse) {
    e.preventDefault();
    startDownload();
  }
});

(async function init() {
  try {
    await listen("mega-picker-open", (event) => {
      const { url, downloadDir } = event.payload || {};
      if (url) {
        if (downloadDir) els.folder.value = downloadDir;
        loadMegaContent(url);
      }
    });
  } catch (err) {
    showError(errorText(err));
  }

  // A freshly created window may have missed the open event; fetch the
  // request that was stored when the picker was opened.
  try {
    const pending = await invoke("get_pending_mega_picker");
    if (pending?.url) {
      if (pending.downloadDir) els.folder.value = pending.downloadDir;
      loadMegaContent(pending.url);
    }
  } catch (err) {
    showError(errorText(err));
  }
})();