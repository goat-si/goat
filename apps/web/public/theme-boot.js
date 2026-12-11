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
  // Appearance safe mode (appearanceSafeMode.ts): decided here, before any app style or custom theme loads.
  try {
    const root = document.documentElement;
    const session = window.sessionStorage;
    const local = window.localStorage;
    if (new URLSearchParams(window.location.search).get("safeAppearance") === "1") {
      session.setItem("goat2:safe-appearance", "requested");
    }
    let reason = session.getItem("goat2:safe-appearance");
    const palette = local.getItem("goat2:theme-palette");
    const custom = palette !== null && palette !== "" && palette !== "default";
    const strikes = Number.parseInt(local.getItem("goat2:appearance-boot-strikes") || "0", 10) || 0;
    if (!reason && custom && strikes >= 3) {
      reason = "crash-loop";
      session.setItem("goat2:safe-appearance", reason);
    }
    if (reason) {
      root.setAttribute("data-safe-appearance", reason === "crash-loop" ? "crash-loop" : "requested");
    } else if (custom) {
      // Cleared by the app once it has run 10 seconds; three unfinished boots in a row mean safe mode.
      local.setItem("goat2:appearance-boot-strikes", String(strikes + 1));
    }
  } catch {}
})();
