// Shared accent-color helper. Every app window loads this before its own
// script so the last selected theme applies immediately, and open windows pick
// up changes through the localStorage storage event.
(() => {
  const THEMES = ["blue", "violet", "teal", "green", "amber", "rose"];

  function normalize(theme) {
    const value = String(theme || "").trim().toLowerCase();
    return THEMES.includes(value) ? value : "blue";
  }

  function apply(theme, persist = true) {
    const value = normalize(theme);
    document.documentElement.dataset.theme = value;
    if (persist) {
      try {
        localStorage.setItem("dm-theme", value);
      } catch {
        /* storage can be unavailable; the backend still remembers the theme */
      }
    }
    return value;
  }

  let saved = "blue";
  try {
    saved = localStorage.getItem("dm-theme") || "blue";
  } catch {
    /* use the default */
  }
  apply(saved, false);

  window.addEventListener("storage", (event) => {
    if (event.key === "dm-theme") apply(event.newValue || "blue", false);
  });

  window.DMTheme = {
    apply,
    normalize,
    current: () => normalize(document.documentElement.dataset.theme),
  };
})();
