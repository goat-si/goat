# 2026-12-12 Theme boot cache: no default-colour flash before the host connects

Lane: `fix/desktop-web-theme-boot-cache` from `origin/goat2` @ `fb8783cac0773671b07170190d73156f72151cd7`. Class C3 (web + desktop
boot path, localStorage format, Electron window). Owner report: Desktop and Web paint black/default first, then the kept
environment theme 1-2 s later once the host WebSocket answers.

## Root causes (observed on base)

1. `apps/web/src/appearanceHostSync.ts:123` starts every boot with `environmentTheme: null` and nothing ever stores it.
   `goat2:theme-palette` already holds the environment theme's id (written by `applyHostAppearanceSnapshot`), so
   `resolvePaletteColors` (`appearanceThemeImport.ts:776`) finds no match and paints the default look until the host frame.
2. `apps/web/public/theme-boot.js` sets only `html.dark` / `data-theme` / safe mode. Nothing restores palette surfaces
   before the stylesheet paints `html, body { background-color: var(--goat2-bg) }` (`app.css:263`).
3. `apps/desktop/src/window/DesktopWindowAppearance.ts:20` paints the Electron window `#171717` (dark) / `#ffffff` (light),
   which matches neither `--goat2-bg` (`#0E1117` / `#F5F5F5`) nor a kept theme.

## Plan (vertical wiring)

| Layer | Change |
|---|---|
| storage (appearanceThemeImport.ts) | `goat2:environment-theme`: read/write the validated environment theme, parsed by the same checks as `goat2:custom-themes` (safe colours, canvas+text). No review, no history. |
| storage (appearanceThemeImport.ts) | `goat2:theme-boot`: `{palette, light?, dark?}`, each half a map of a fixed allowlist of shell properties (`THEME_BOOT_CSS_PROPERTIES`) taken from the same declarations `applyThemePaletteToDom` sets (extracted into a pure `paletteDeclarations(colors, appearance)`). Removed when the palette is Default or has no colours. |
| applier (appearanceThemeImport.ts) | `applyThemePaletteToDom` also removes the boot's inline `background-color`, and keeps `<meta name="theme-color">` equal to the painted `--goat2-bg` as `#rrggbb` (the default look reports `#0e1117` / `#f5f5f5`; safe mode leaves it as it is). |
| store (appearanceHostSync.ts) | `ensureInitialized` hydrates `environmentTheme` from storage. `setState` stores the environment theme when it changes and refreshes the boot cache when palette, custom themes or environment theme change. Only a host frame changes `environmentTheme`, so disconnects keep it; an explicit host frame without one clears it and its storage. |
| boot (public/theme-boot.js) | After the safe-mode decision and only when `data-safe-appearance` is not set: read `goat2:theme-boot`, require `palette === goat2:theme-palette`, pick the resolved half, set only allowlisted properties whose value passes a strict colour pattern (hex or rgb/hsl/oklch/... without nested parens, <= 64 chars), and set `root.style.backgroundColor` to `--goat2-bg`. Everything inside try/catch. |
| desktop (DesktopWindowAppearance.ts) | Defaults `#0E1117` / `#F5F5F5` (the `--goat2-bg` values). `window-background.json` in userData holds the last `#rrggbb` the page reported through `did-change-theme-color` (null, which Electron reports at every navigation, is ignored); `getInitialWindowBackgroundColor(dark, saved)` uses it only when it is valid and its lightness matches the window's dark/light, and `--safe-mode` launches ignore it. |
| desktop (main.ts) | Read the file in `createWindow` (sync, tiny, same as window-state.json) and attach the theme-color listener. No new IPC or preload change. |

Safe mode is unchanged: the strike counter and `data-safe-appearance` decision run before the cache step, which skips
entirely in safe mode; the applier still paints Default in safe mode and drops the theme-color meta.

## Verification

- RED -> GREEN: `apps/web/src/appearanceHostSync.bootCache.test.ts` (cold boot hydrates the environment theme on frame 0,
  disconnect keeps it, explicit host clear removes it), `apps/web/src/appearance/themeBoot.test.ts` (cache applied before
  React; skipped in requested and crash-loop safe mode; malformed, unsafe, unknown-property and stale-palette entries fail
  closed), `apps/desktop/src/window/DesktopWindowAppearance.test.ts`.
- `pnpm --filter @goat2/web typecheck`, affected web Vitest files, `pnpm --filter @goat2/desktop typecheck` + affected
  desktop tests, `pnpm check:ratchets`, `node scripts/check-discipline.ts origin/goat2 HEAD`, boot screenshot.

## A-gate (Grok 4.7, review task `thr_d5b3d4a597bfda656fea631f3ddd6706`): FAIL, three P1s, all folded

1. Safe mode removed `<meta name="theme-color">`; Electron then reported null and Desktop deleted
   `window-background.json`. Fixed: the applier leaves the theme colour alone in safe mode (`appearanceThemeImport.ts`),
   test "leaves the theme colour alone in safe mode".
2. Another window's palette change reloaded against a stale in-memory environment theme and rewrote the boot cache
   from it. Fixed: `applyHostAppearanceSnapshot` stores the environment theme before the palette,
   `reloadAppearancePaletteFromStorage` reads it, and `useAppearancePrefs` reloads on `goat2:environment-theme` too.
   Test "reads the environment theme another window stored".
3. A pristine host's first read uploaded the local palette and kept the cached environment theme. Fixed: that branch
   sets `environmentTheme: null`. Test "drops a kept environment theme when the first read finds a pristine host".

Also folded: palettes use `oklch()`, which a theme colour may not take, so the page reports `--goat2-bg` as
`#rrggbb` (`toHexColor`). Kept as is (P2/P3): the desktop window uses the kept colour only while the OS look matches
the one it was kept under (no luminance test); crash-loop safe mode is decided in the page, so the window may show
the kept colour until the default look paints; boot values are checked one property at a time; `color()` /
`color-mix()` values wait for the app.

## Evidence

- RED on base (`fb8783cac07`): cold boot `environmentTheme` undefined; theme-boot restored no colours; desktop test
  failed (no API, `#171717`).
- Boot capture: same storage, `/src/main.tsx` refused, Chromium: base paints `rgb(14, 17, 23)` / well
  `rgb(23, 27, 34)`, this branch `rgb(26, 31, 41)` / well `rgb(32, 38, 49)` (the kept theme).



## C-gate (Grok 4.7, review task `thr_28595a4a0671e67372f5ef7607ef9168`): PASS on `f5285eda0fd`

While it ran, its notes raised one more P1: Electron reports a null theme colour at every navigation and reload, before the new page
sets its colour, so a page that then crashed or started in safe mode deleted `window-background.json`. Fixed:
`rememberWindowBackground` ignores null and the default look reports its own background (so choosing Default still
replaces a kept palette colour). Tests: "follows the page's theme colour ..." (desktop) and "reports the painted
background as the page theme colour, the default look's included" (web). The same notes confirmed the
`paletteDeclarations` extraction is equivalent (61 properties, same values and order; also checked by script) and the
other two A-gate fixes. The run then reviewed the final head `f5285eda0fd` with the fix: no P0/P1, PASS. P2 kept: the
kept window colour is used only when the OS look matches; crash-loop safe mode may show the kept window colour until
the default look paints; `color()` / `color-mix()` wait for the app. P3: one redundant environment-theme write.
