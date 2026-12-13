# Desktop Cross-OS Menus, Context Menus, System Tray, Window Chrome & Startup Dialog Polish (OS-Design-B)

## Goal
Audit and polish Electron main-process OS-specific UI branching across **macOS (`darwin`)**, **Windows (`win32`)**, and **Linux (`linux` X11 & Wayland)** strictly within the disjoint write scope (`apps/desktop/src/window/**` excluding `DesktopWindowAppearance.ts`, `apps/desktop/src/tray/**`, and `apps/desktop/src/app/fatalStartupDialog.ts`), aligning with T3 Code, Orca, and GOAT 1 parity without touching sibling-owned files (`DesktopWindowAppearance.ts` / `WinWCO-L`, `updates/**` / `#5959`, `main.ts`, `mainReady.ts`, `desktopText.ts`).

## Baseline & Dual A-Gate Plan Review
- **Base ref:** `origin/goat2` @ `2a3a8a6916d74f270fe4361b61cb0fb37c86c130`
- **Dual A-Gate Reviewers:** 2 independent Antigravity Gemini 4 Neon reviewers (Architecture/Scope/Ratchets/Security & Cross-OS Electron 45 UX/Edge Cases).
- **Key Dual A-Gate findings incorporated before implementation:**
  1. Kept `apps/desktop/src/window/linuxChromePolicy.ts` strictly Electron-runtime-free (types-only + read-only imports from `DesktopWindowAppearance.ts`) so `appWindowLifecycle.test.ts` continues running directly under Node, and kept `DesktopApplicationMenu.ts` free of relative `./linuxChromePolicy.ts` imports so `desktopI18n.test.ts`'s VM `createRequire` loader stays green.
  2. Hosted the `WeakMap<BrowserWindow, openExternalIfSafe>` registry in `apps/desktop/src/window/attachMainWindow.ts` (boot chunk -> lazy chunk direction only, zero reverse import) and propagated resolved `openExternal` to `did-create-window` popups in `guestContextMenu.ts`.
  3. Kept `assets.normal` (16x16 @1x) and `assets.normal2x` (32x32 @2x) with explicit DIP dimensions on Windows instead of tinting macOS 18x18 template PNGs, avoiding Windows Custom Theme (`AppsUseLightTheme` vs `SystemUsesLightTheme`) invisible-icon regressions, `18->16` fractional downscale blur, and unwired `mainReady.ts` `TrayPort.setImage` seams.
  4. Hardened `guestContextMenu.ts` URL/image checks: rejected embedded credentials & control chars in `parseSafeLinkUrl`, restricted `Save Image` (`contents.downloadURL`) to credential-free `http:`/`https:` or bounded raster `data:image/*` (rejecting `file:`, custom schemes, and `data:image/svg+xml`), kept `Copy Image` working for `blob:` images while gating on `hasImageContents !== false`, and kept `clipboard.writeText` to a single call site (within `os-side-effect-allowlist.ts` cap `<= 2`).
  5. Updated `syncWindowSurfaceAppearance` to call `win.setBackgroundColor(color)` and only `win.setTitleBarOverlay({ symbolColor })` on non-macOS (omitting `color`/`height` to stay disjoint from `WinWCO-L`), wrapped in `try/catch` for native-frame windows.
  6. Preserved 1-microtask settlement in `trayResidency.ts` via `.then(finishProbe, () => finishProbe(false))` wrapped in `try/catch` so Linux StatusNotifier probe failures close the window cleanly instead of trapping `probing = true`.
  7. Preserved DIP coordinates in `sanitizeDisplayWorkAreas` (never dividing Electron's DIP `workArea` by `scaleFactor`) with fallback to `bounds` on degenerate Wayland hotplug rectangles.

## Summary of Changes
- **Application Menu (`apps/desktop/src/window/DesktopApplicationMenu.ts`):**
  - Gated macOS-only `{ role: "zoom" }` and `{ role: "front" }` in Window menu to `darwin` (`win32`/`linux` keep clean `{ role: "minimize" }`).
  - Grouped File menu with separators and localized `{ role: "quit", label: t("quitNamed", { name: displayName }) }` on Windows/Linux.
  - Enabled hidden `CmdOrCtrl+Shift+=` zoom-in accelerator across all 3 platforms (keeping `Cmd/Ctrl+W` and `Cmd/Ctrl+F` unregistered and Help menu's 3 diagnostics items unchanged).
  - Enforced `setAutoHideMenuBar(true)` and `setMenuBarVisibility(false)` on non-macOS `BrowserWindow`s inside `configureApplicationMenu` so menu rebuilds (e.g. locale changes) never surface native Win32/GTK menu bars below custom titlebars.
- **Context Menus (`apps/desktop/src/window/browserContextMenu.ts`, `guestContextMenu.ts`, `attachMainWindow.ts`):**
  - Added display-only `CmdOrCtrl+R` hint (`registerAccelerator: false`) to `browserContextMenuPrefix`.
  - Added pure, unit-testable `buildGuestContextMenuTemplate` with safe `Open` (`http:`/`https:` via `attachMainWindow.ts` WeakMap to `openExternalIfSafe`, propagated to `did-create-window` popups), `Copy Link`, `Copy Email`, `Copy Image`, safe `Download` (`Save Image` via `contents.downloadURL`), editable vs read-only editing roles (with platform `pasteAndMatchStyle` hint `Alt+Shift+Cmd+V` vs `Ctrl+Shift+V`), `Inspect Element` (`Alt+Command+I` vs `Ctrl+Shift+I`), separator normalization, and non-macOS popup menu-bar hiding.
- **System Tray (`apps/desktop/src/tray/DesktopTray.ts`, `trayMenu.ts`, `trayMenuPayload.ts`, `trayResidency.ts`):**
  - Formalized explicit platform icon representations (`darwin` template 1x/2x, `win32` 16x16 @1x & 32x32 @2x high-contrast badge, `linux` single 32x32 AppIndicator PNG).
  - Added idempotent `destroyed` lifecycle guard across `update`, `updateComputerUse`, `refresh`, `click`, and `destroy`.
  - Added control/bidi sanitization and Win32 127-UTF-16-code-unit surrogate-safe clamping in `trayToolTip`.
  - Fixed Windows/Linux empty-title leading-middot bug, preserved ` · project/machine` metadata with a title floor during truncation, and stripped control/bidi characters across `trayMenu.ts` and `trayMenuPayload.ts`.
  - Fixed Linux unhandled rejection / sync throw in `trayResidency.ts` so failed StatusNotifier probes close the window safely.
- **Window Chrome & Startup Dialog (`apps/desktop/src/window/linuxChromePolicy.ts`, `appWindowLifecycle.ts`, `threadPopouts.ts`, `apps/desktop/src/app/fatalStartupDialog.ts`):**
  - Added live `did-change-theme-color` -> `syncWindowSurfaceAppearance` (`setBackgroundColor` + non-macOS `symbolColor`-only `setTitleBarOverlay`) and non-macOS `applyNonMacMenuBarPolicy` in `appWindowLifecycle.ts`.
  - Added Linux `did-finish-load` popout reveal fallback, tiling-WM / `GOAT2_LINUX_NATIVE_FRAME=1` native-frame fallback, and HiDPI DIP work-area sanitization in `threadPopouts.ts`.
  - Sanitized `fatalStartupDialog.ts` to strip raw V8 `at ...` stack frames, legacy T3 brand leftovers (`T3 Code`/`t3code`), and control/bidi characters from the visible dialog (bounded to `<= 800` chars) while preserving diagnostic stack traces in `Copy Details`.

## Staged Seams (Explicitly Outside Disjoint Scope)
- Main-window construction in `apps/desktop/src/main.ts` (`getWindowTitleBarOptions`) and `apps/desktop/src/window/DesktopWindowAppearance.ts` (`WinWCO-L`) were intentionally not modified; `resolvePopoutWindowChromeOptions` currently applies to thread popouts while `syncWindowSurfaceAppearance` and `applyNonMacMenuBarPolicy` apply to both the main window and thread popouts via `appWindowLifecycle.ts`.
- Windows `SystemUsesLightTheme` live taskbar theme icon swapping requires `apps/desktop/src/mainReady.ts` (`TrayPort.setImage` + registry/theme listener), intentionally left untouched under disjoint scope.

## Verification Proofs
*(Updated after all checks and Dual C-Gate complete.)*
- `NOT RUN:` GUI screenshot capture (`ui-screenshot-waived` — pure Electron main-process menu/context-menu/tray/dialog code).
- `NOT RUN:` Full Rust workspace suite (`crates/**` untouched) and `lane=full` CI (`0 ci:*` labels per lane rules).
