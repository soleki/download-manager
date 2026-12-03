const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;

const els = {
  url: document.getElementById("url"),
  connections: document.getElementById("connections"),
  add: document.getElementById("add"),
  jobs: document.getElementById("jobs"),
  empty: document.getElementById("empty"),
  folder: document.getElementById("folder"),
  bridge: document.getElementById("bridge"),
  openFolder: document.getElementById("open-folder"),
  tabs: document.getElementById("tabs"),
  countActive: document.getElementById("count-active"),
  countDone: document.getElementById("count-done"),
  totalSpeed: document.getElementById("total-speed"),
  toast: document.getElementById("toast"),
};

const jobs = new Map();
let filter = "all";
let toastTimer = null;

const UNITS = ["B", "KB", "MB", "GB", "TB"];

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
  if (value <= 0) return "";
  return `${formatBytes(value)}/s`;
}

function formatEta(seconds) {
  if (seconds == null || !isFinite(seconds) || seconds <= 0) return "";
  const s = Math.round(seconds);
  if (s < 60) return `${s}s`;
  const m = Math.floor(s / 60);
  const rs = s % 60;
  if (m < 60) return `${m}m ${String(rs).padStart(2, "0")}s`;
  const h = Math.floor(m / 60);
  return `${h}h ${String(m % 60).padStart(2, "0")}m`;
}

function escapeHtml(value) {
  return String(value ?? "").replace(/[&<>"']/g, (ch) => {
    switch (ch) {
      case "&":
        return "&amp;";
      case "<":
        return "&lt;";
      case ">":
        return "&gt;";
      case '"':
        return "&quot;";
      default:
        return "&#39;";
    }
  });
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

function actionsFor(job) {
  const buttons = [];
  if (isActive(job)) {
    buttons.push(
      `<button data-action="pause" data-id="${job.id}" title="Pause">❚❚</button>`,
    );
  }
  if (["paused", "error"].includes(job.state)) {
    buttons.push(
      `<button data-action="resume" data-id="${job.id}" title="Resume">▶</button>`,
    );
  }
  if (job.path) {
    buttons.push(
      `<button data-action="folder" data-id="${job.id}" title="Show in folder">📁</button>`,
    );
  }
  buttons.push(
    `<button data-action="remove" data-id="${job.id}" title="Remove from list">✕</button>`,
  );
  return buttons.join("");
}

function jobCard(job) {
  const pct = progressPercent(job);
  const total = job.total > 0 ? ` / ${formatBytes(job.total)}` : "";
  const speed = isActive(job) ? formatSpeed(job.speedBps) : "";
  const eta = isActive(job) ? formatEta(job.etaSecs) : "";
  const error = job.error
    ? `<span class="err" title="${escapeHtml(job.error)}">${escapeHtml(job.error)}</span>`
    : "";
  const kindIcon = job.kind === "torrent" ? "🧲" : "↓";

  return `
    <article class="job ${escapeHtml(job.state)}">
      <div class="job-icon" title="${escapeHtml(job.kind)}">${kindIcon}</div>
      <div class="job-main">
        <div class="job-head">
          <span class="job-name" title="${escapeHtml(job.name)}">${escapeHtml(job.name)}</span>
          <span class="badge ${escapeHtml(job.state)}">${escapeHtml(job.state)}</span>
        </div>
        <div class="job-url" title="${escapeHtml(job.url)}">${escapeHtml(job.url)}</div>
        <div class="bar">
          <div class="fill ${escapeHtml(job.state)}" style="width:${pct.toFixed(1)}%"></div>
        </div>
        <div class="job-meta">
          <span>${formatBytes(job.downloaded)}${total}</span>
          <span>${speed}</span>
          <span>${eta ? `ETA ${eta}` : ""}</span>
          ${error}
        </div>
      </div>
      <div class="job-actions">${actionsFor(job)}</div>
    </article>`;
}

function emptyMessage() {
  switch (filter) {
    case "downloading":
      return ["No active downloads", "Add a link or magnet to start downloading."];
    case "paused":
      return ["Nothing paused", "Paused downloads appear here and can be resumed."];
    case "completed":
      return ["No completed downloads yet", "Finished files will show up here."];
    case "torrent":
      return ["No torrents yet", "Paste a magnet link or a .torrent URL above."];
    case "error":
      return ["No failures", "Failed downloads land here so you can retry."];
    default:
      return [
        "Nothing here yet",
        "Paste a link or magnet above. The browser extension can also send downloads here.",
      ];
  }
}

function render() {
  const list = [...jobs.values()]
    .filter(matches)
    .sort((a, b) => Number(a.id) - Number(b.id));

  els.jobs.innerHTML = list.map(jobCard).join("");
  els.empty.hidden = list.length > 0;

  const [title, subtitle] = emptyMessage();
  els.empty.querySelector("h2").textContent = title;
  els.empty.querySelector("p").textContent = subtitle;

  const all = [...jobs.values()];
  const active = all.filter(isActive);
  els.countActive.textContent = String(active.length);
  els.countDone.textContent = String(
    all.filter((j) => j.state === "completed").length,
  );
  els.totalSpeed.textContent = formatSpeed(
    active.reduce((sum, j) => sum + (Number(j.speedBps) || 0), 0),
  );
}

function toast(message) {
  els.toast.textContent = message;
  els.toast.classList.add("show");
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => els.toast.classList.remove("show"), 5200);
}

function errorText(err) {
  if (typeof err === "string") return err;
  if (err && typeof err === "object") {
    return err.message || JSON.stringify(err);
  }
  return String(err);
}

async function addDownload() {
  const url = els.url.value.trim();
  if (!url) return;

  els.add.disabled = true;
  try {
    await invoke("add_download", {
      url,
      connections: Number(els.connections.value),
    });
    els.url.value = "";
    els.url.focus();
  } catch (err) {
    toast(errorText(err));
  } finally {
    els.add.disabled = false;
  }
}

els.add.addEventListener("click", addDownload);
els.url.addEventListener("keydown", (event) => {
  if (event.key === "Enter") addDownload();
});

els.openFolder.addEventListener("click", async () => {
  try {
    await invoke("open_folder");
  } catch (err) {
    toast(errorText(err));
  }
});

els.tabs.addEventListener("click", (event) => {
  const button = event.target.closest("button[data-filter]");
  if (!button) return;
  filter = button.dataset.filter;
  for (const child of els.tabs.children) {
    child.classList.toggle("active", child === button);
  }
  render();
});

els.jobs.addEventListener("click", async (event) => {
  const button = event.target.closest("button[data-action]");
  if (!button) return;

  const { action, id } = button.dataset;
  button.disabled = true;
  try {
    if (action === "pause") {
      await invoke("pause_job", { id });
    } else if (action === "resume") {
      await invoke("resume_job", { id });
    } else if (action === "folder") {
      await invoke("open_folder", { id });
    } else if (action === "remove") {
      await invoke("remove_job", { id, deleteFiles: false });
    }
  } catch (err) {
    toast(errorText(err));
  } finally {
    button.disabled = false;
  }
});

(async function init() {
  try {
    const settings = await invoke("get_settings");
    els.folder.textContent = settings.downloadDir;
    els.folder.title = settings.downloadDir;
    els.bridge.textContent = `Bridge :${settings.bridgePort}`;

    const initial = await invoke("list_jobs");
    for (const job of initial) jobs.set(job.id, job);
    render();

    await listen("job-update", (event) => {
      const job = event.payload;
      jobs.set(job.id, job);
      render();
    });

    await listen("job-removed", (event) => {
      jobs.delete(event.payload);
      render();
    });
  } catch (err) {
    toast(errorText(err));
  }
})();
