(() => {
  try {
    const raw = window.localStorage.getItem("goat2:theme");
    const mode = raw === "light" || raw === "dark" || raw === "system" ? raw : "system";
    const dark =
      mode === "dark" ||
      (mode === "system" &&
        typeof window.matchMedia === "function" &&
        window.matchMedia("(prefers-color-scheme: dark)").matches);
    const resolved = dark ? "dark" : "light";
    const root = document.documentElement;
    root.classList.toggle("dark", dark);
    root.setAttribute("data-theme", resolved);
    root.setAttribute("data-theme-mode", mode);
    root.style.colorScheme = resolved;
  } catch {}
})();
