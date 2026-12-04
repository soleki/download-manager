const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;

const els = {
  form: document.getElementById("form"),
  filename: document.getElementById("filename"),
  url: document.getElementById("url"),
  category: document.getElementById("category"),
  folder: document.getElementById("folder"),
  browse: document.getElementById("browse"),
  start: document.getElementById("start"),
  cancel: document.getElementById("cancel"),
  counter: document.getElementById("counter"),
  error: document.getElementById("error"),
  source: document.getElementById("source"),
};

let current = null;
let busy = false;

const SOURCE_LABELS = {
  app: "Started from the app",
  browser: "From the built-in browser",
  extension: "From your browser extension",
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

function clear() {
  current = null;
  els.form.reset();
  els.url.textContent = "";
  els.category.value = "other";
  els.category.dataset.category = "other";
  els.counter.hidden = true;
  showError("");
  els.start.disabled = true;
  els.cancel.disabled = true;
}

function render(item) {
  if (!item) {
    clear();
    return;
  }

  current = item;
  els.filename.value = item.filename || "";
  els.url.textContent = item.url || "";
  els.url.title = item.url || "";
  els.category.value = item.category || "other";
  els.category.dataset.category = item.category || "other";
  els.folder.value = item.destDir || "";
  els.source.textContent = SOURCE_LABELS[item.source] || "Download Manager";

  const multiple = Number(item.total) > 1;
  els.counter.hidden = !multiple;
  els.counter.textContent = multiple ? `${item.index} of ${item.total}` : "";

  document.title = item.filename ? `Download ${item.filename}` : "Download";
  showError("");
  els.start.disabled = false;
  els.cancel.disabled = false;
  setTimeout(() => els.start.focus(), 0);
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
    const next = await invoke("confirm_pending", {
      id: current.id,
      destDir: folder,
      filename: els.filename.value.trim() || null,
      category: els.category.value,
    });
    if (next) render(next);
    else clear();
  } catch (err) {
    showError(errorText(err));
    els.start.disabled = false;
    els.cancel.disabled = false;
  } finally {
    busy = false;
  }
}

async function cancel() {
  if (!current || busy) return;
  busy = true;
  els.start.disabled = true;
  els.cancel.disabled = true;
  try {
    const next = await invoke("cancel_pending", { id: current.id });
    if (next) render(next);
    else clear();
  } catch (err) {
    showError(errorText(err));
    els.start.disabled = false;
    els.cancel.disabled = false;
  } finally {
    busy = false;
  }
}

els.browse.addEventListener("click", browse);
els.start.addEventListener("click", start);
els.cancel.addEventListener("click", cancel);
els.category.addEventListener("change", () => {
  els.category.dataset.category = els.category.value;
});
els.form.addEventListener("submit", (event) => {
  event.preventDefault();
  start();
});

document.addEventListener("keydown", (event) => {
  if (event.key === "Escape") {
    event.preventDefault();
    cancel();
    return;
  }
  if (event.key === "Enter" && !event.shiftKey) {
    if (event.target === els.browse) return;
    event.preventDefault();
    start();
  }
});

(async function init() {
  try {
    await listen("pending-update", (event) => {
      const item = event.payload;
      if (!item) {
        clear();
        return;
      }
      if (!current || current.id !== item.id) {
        render(item);
        return;
      }
      // Keep the user's edits while refreshing the queue counter.
      current = item;
      const multiple = Number(item.total) > 1;
      els.counter.hidden = !multiple;
      els.counter.textContent = multiple ? `${item.index} of ${item.total}` : "";
    });
    render(await invoke("get_pending"));
  } catch (err) {
    showError(errorText(err));
  }
})();
