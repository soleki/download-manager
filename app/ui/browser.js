const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;

const els = {
  tabs: document.getElementById("tabs"),
  newTab: document.getElementById("new-tab"),
  settingsToggle: document.getElementById("settings-toggle"),
  form: document.getElementById("nav"),
  address: document.getElementById("address"),
  back: document.getElementById("back"),
  forward: document.getElementById("forward"),
  reload: document.getElementById("reload"),
  home: document.getElementById("home"),
  settings: document.getElementById("settings"),
  homeInput: document.getElementById("home-input"),
  homeSave: document.getElementById("home-save"),
  homeCancel: document.getElementById("home-cancel"),
};

let tabs = [];
let activeId = null;
let currentUrl = "";
let editing = false;
let settingsOpen = false;

function errorText(err) {
  if (typeof err === "string") return err;
  if (err && typeof err === "object") return err.message || JSON.stringify(err);
  return String(err);
}

function toast(message) {
  els.address.value = message;
  els.address.select();
}

async function run(action, args) {
  try {
    return await invoke(action, args);
  } catch (err) {
    toast(errorText(err));
    return null;
  }
}

function labelFor(tab) {
  const title = (tab.title || "").trim();
  if (title) return title;
  try {
    const url = new URL(tab.url);
    if (url.protocol === "about:") return "New Tab";
    return url.hostname.replace(/^www\./, "") || "New Tab";
  } catch {
    return "New Tab";
  }
}

function renderTabs(view) {
  if (Array.isArray(view)) {
    tabs = view;
    activeId = null;
  } else {
    tabs = Array.isArray(view?.tabs) ? view.tabs : [];
    activeId = view?.active ?? null;
  }

  els.tabs.replaceChildren();
  for (const tab of tabs) {
    const active = tab.id === activeId;

    const button = document.createElement("div");
    button.className = "tab";
    button.dataset.active = String(active);
    button.dataset.id = tab.id;
    button.setAttribute("role", "tab");
    button.setAttribute("aria-selected", String(active));
    button.tabIndex = 0;
    button.title = labelFor(tab);

    const title = document.createElement("span");
    title.className = "tab-title";
    title.textContent = labelFor(tab);
    button.appendChild(title);

    const close = document.createElement("button");
    close.className = "tab-close";
    close.type = "button";
    close.title = "Close tab";
    close.setAttribute("aria-label", "Close tab");
    close.innerHTML =
      '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.4" ' +
      'stroke-linecap="round" stroke-linejoin="round"><path d="M18 6 6 18" />' +
      '<path d="m6 6 12 12" /></svg>';
    close.addEventListener("click", (event) => {
      event.stopPropagation();
      closeTab(tab.id);
    });
    button.appendChild(close);

    button.addEventListener("click", () => switchTab(tab.id));
    button.addEventListener("keydown", (event) => {
      if (event.key === "Enter" || event.key === " ") {
        event.preventDefault();
        switchTab(tab.id);
      }
    });

    els.tabs.appendChild(button);
  }

  const active = tabs.find((tab) => tab.id === activeId);
  currentUrl = active?.url || "";
  if (!editing) els.address.value = currentUrl;

  const selected = els.tabs.querySelector(`.tab[data-id="${CSS.escape(activeId || "")}"]`);
  if (selected) selected.scrollIntoView({ block: "nearest", inline: "nearest" });
}

async function refreshTabs() {
  const view = await run("browser_tabs");
  if (view) renderTabs(view);
}

async function newTab() {
  const view = await run("browser_new_tab", { url: null });
  if (view) renderTabs(view);
  els.address.focus();
  els.address.select();
}

async function closeTab(id) {
  const view = await run("browser_close_tab", { id });
  if (view) renderTabs(view);
}

async function switchTab(id) {
  if (id === activeId) return;
  const view = await run("browser_switch_tab", { id });
  if (view) renderTabs(view);
}

function navigate(value) {
  const target = value.trim();
  if (!target) return;
  editing = false;
  els.address.blur();
  run("browser_navigate", { url: target });
}

/* ---------- address bar ---------- */

els.form.addEventListener("submit", (event) => {
  event.preventDefault();
  navigate(els.address.value);
});

els.address.addEventListener("focus", () => {
  editing = true;
  els.address.select();
});

els.address.addEventListener("blur", () => {
  editing = false;
  els.address.value = currentUrl;
});

els.back.addEventListener("click", () => run("browser_back"));
els.forward.addEventListener("click", () => run("browser_forward"));
els.reload.addEventListener("click", () => run("browser_reload"));
els.home.addEventListener("click", () => run("browser_go_home"));
els.newTab.addEventListener("click", newTab);

/* ---------- home-page settings ---------- */

async function openSettings() {
  settingsOpen = true;
  els.settings.hidden = false;
  els.settingsToggle.dataset.active = "true";
  try {
    const settings = await invoke("get_settings");
    els.homeInput.value = settings?.browserHome || "";
  } catch (err) {
    toast(errorText(err));
  }
  els.homeInput.focus();
  els.homeInput.select();
}

function closeSettings() {
  settingsOpen = false;
  els.settings.hidden = true;
  els.settingsToggle.dataset.active = "false";
}

els.settingsToggle.addEventListener("click", () => {
  if (settingsOpen) closeSettings();
  else openSettings();
});

els.homeCancel.addEventListener("click", closeSettings);

els.settings.addEventListener("submit", async (event) => {
  event.preventDefault();
  try {
    const settings = await invoke("set_browser_home", { url: els.homeInput.value });
    els.homeInput.value = settings?.browserHome || "";
    closeSettings();
  } catch (err) {
    toast(errorText(err));
  }
});

/* ---------- shortcuts ---------- */

document.addEventListener("keydown", (event) => {
  if (event.key === "Escape" && settingsOpen) {
    event.preventDefault();
    closeSettings();
    return;
  }

  const mod = event.ctrlKey || event.metaKey;
  if (!mod) {
    if (event.altKey && event.key === "ArrowLeft") {
      event.preventDefault();
      run("browser_back");
    } else if (event.altKey && event.key === "ArrowRight") {
      event.preventDefault();
      run("browser_forward");
    }
    return;
  }

  const key = event.key.toLowerCase();
  if (key === "l") {
    event.preventDefault();
    els.address.focus();
    els.address.select();
  } else if (key === "t") {
    event.preventDefault();
    newTab();
  } else if (key === "w") {
    event.preventDefault();
    if (activeId) closeTab(activeId);
  } else if (key === "r") {
    event.preventDefault();
    run("browser_reload");
  } else if (key === "Tab") {
    event.preventDefault();
    if (tabs.length < 2) return;
    const index = tabs.findIndex((tab) => tab.id === activeId);
    const next = tabs[(index + (event.shiftKey ? -1 : 1) + tabs.length) % tabs.length];
    if (next) switchTab(next.id);
  }
});

/* ---------- boot ---------- */

(async function init() {
  try {
    await listen("browser-tabs", (event) => renderTabs(event.payload));
  } catch (err) {
    toast(errorText(err));
  }
  await refreshTabs();
})();
