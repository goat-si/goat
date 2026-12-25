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
    // The person's own Reduce motion setting (hooks/useAppearancePrefs.ts) stills the boot line before the app loads.
    if (window.localStorage.getItem("goat2:reduced-motion") === "true") root.setAttribute("data-reduced-motion", "true");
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
    } else if (!custom && root.classList.contains("dark")) {
      // Match hooks/useDarkBrightness.ts before the first stylesheet paints.
      const raw = Number(local.getItem("goat2:dark-brightness"));
      const level = Number.isFinite(raw) ? Math.min(100, Math.max(0, Math.round(raw))) : 0;
      if (level) {
        root.dataset.darkBrightness = String(level);
        root.style.setProperty("--dark-lift", level + "%");
      }
    } else if (custom) {
      // Cleared by the app once it has run 10 seconds; three unfinished boots in a row mean safe mode.
      local.setItem("goat2:appearance-boot-strikes", String(strikes + 1));
    }
  } catch {}
  // Kept palette colours (appearanceBootCache.ts): painted before the stylesheet and the app load, so a kept theme
  // shows on the first frame. Never in safe mode; only the listed properties, only plain colour values.
  try {
    const root = document.documentElement;
    const local = window.localStorage;
    const palette = local.getItem("goat2:theme-palette");
    if (palette && !root.hasAttribute("data-safe-appearance")) {
      const cache = JSON.parse(local.getItem("goat2:theme-boot") || "null");
      const half = cache && cache.palette === palette ? cache[root.classList.contains("dark") ? "dark" : "light"] : null;
      const color = /^(?:#(?:[0-9a-f]{3,4}|[0-9a-f]{6}|[0-9a-f]{8})|(?:rgba?|hsla?|hwb|lab|lch|oklab|oklch)\([0-9a-z.,%\s/+-]*\))$/i;
      if (half && typeof half === "object" && !Array.isArray(half)) {
        for (const prop of [
          "--goat2-bg", "--goat2-canvas", "--goat2-surface", "--goat2-sidebar", "--goat2-rail", "--goat2-ink",
          "--surface-shell", "--surface-sidebar", "--surface-well", "--fg-primary",
          "--background", "--foreground", "--sidebar", "--app-chrome-background",
        ]) {
          const value = half[prop];
          if (typeof value !== "string" || value.length > 64 || !color.test(value)) continue;
          root.style.setProperty(prop, value);
          if (prop === "--goat2-bg") root.style.backgroundColor = value;
        }
      }
    }
  } catch {}
  // The boot shell's Reload (index.html, shown when the bundle never takes over) keeps the whole address: its plain
  // href="" fallback would drop a #token= fragment the app has not read yet.
  try {
    document.addEventListener("click", (event) => {
      const target = event.target;
      if (target instanceof Element && target.closest('[data-boot-reload="html"]')) {
        event.preventDefault();
        window.location.reload();
      }
    });
  } catch {}
})();
