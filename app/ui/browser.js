const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;

const address = document.getElementById("address");
const form = document.getElementById("nav");

let currentUrl = "";
let editing = false;
let historyStack = [];

function errorText(err) {
  if (typeof err === "string") return err;
  if (err && typeof err === "object") return err.message || JSON.stringify(err);
  return String(err);
}

function toast(message) {
  address.value = message;
  address.select();
}

async function run(action, ...args) {
  try {
    await invoke(action, ...args);
  } catch (err) {
    toast(errorText(err));
  }
}

form.addEventListener("submit", (event) => {
  event.preventDefault();
  const value = address.value.trim();
  if (!value) return;
  editing = false;
  address.blur();
  run("browser_navigate", { url: value });
});

address.addEventListener("focus", () => {
  editing = true;
  address.select();
});

address.addEventListener("blur", () => {
  editing = false;
  address.value = currentUrl;
});

document.getElementById("back").addEventListener("click", () => run("browser_back"));
document.getElementById("forward").addEventListener("click", () => run("browser_forward"));
document.getElementById("reload").addEventListener("click", () => run("browser_reload"));
document.getElementById("home").addEventListener("click", () => run("browser_go_home"));

document.addEventListener("keydown", (event) => {
  const mod = event.ctrlKey || event.metaKey;
  if (mod && event.key.toLowerCase() === "l") {
    event.preventDefault();
    address.focus();
    address.select();
  } else if (mod && event.key.toLowerCase() === "r") {
    event.preventDefault();
    run("browser_reload");
  } else if (event.altKey && event.key === "ArrowLeft") {
    event.preventDefault();
    run("browser_back");
  } else if (event.altKey && event.key === "ArrowRight") {
    event.preventDefault();
    run("browser_forward");
  }
});

(async function init() {
  try {
    await listen("browser-url", (event) => {
      currentUrl = event.payload || "";
      if (!editing) address.value = currentUrl;
    });
  } catch (err) {
    toast(errorText(err));
  }
})();
