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

## Dual C-Gate Review (2x Antigravity Gemini 4 Neon)
- **Reviewed commit:** `bf9e0cf634f6ec434456cae6df31c3fa52c67d54`
- **Reviewer 1 (Code/Security/Scope/Ratchets):** `VERDICT: PASS` (0 P0, 0 P1; 2 non-blocking P2s noted for fix-forward: clamp fallback length in `trayLabel`, check percent-encoded control chars in `parseMailtoAddress`).
- **Reviewer 2 (Cross-OS Electron 45 Behavior):** `VERDICT: PASS` (0 P0, 0 P1; 6 non-blocking P2s noted for fix-forward: `0.22` WCAG midpoint luminance threshold in `isDarkHexColor`, `queueMicrotask` on sync `hostAvailable` throw, `&` escaping in spellcheck suggestions, sync throw guard on `clipboard.writeText`, dynamic metadata budget for short tray titles, explicit `GOAT2_LINUX_NATIVE_FRAME=0|false` opt-in override).

## Verification Proofs (Fresh Runs on `bf9e0cf634f6ec434456cae6df31c3fa52c67d54`)
- **RED -> GREEN proof:** Targeted cross-OS tests (`DesktopApplicationMenu.test.ts`, `guestContextMenu.test.ts`, `linuxChromePolicy.test.ts`, `appWindowLifecycle.test.ts`, `DesktopTray.test.ts`, `trayMenu.test.ts`, `trayResidency.test.ts`, `fatalStartupDialog.test.ts`) failed before implementation and passed `58/58` (`0` failed, `0` skipped) after implementation.
- `pnpm --filter @goat2/desktop test`: **exit 0** (`1962` tests, `1956` passed, `0` failed, `6` pre-existing skipped in `RotatingLogFile`; includes `bootBundle.test.ts`, `startupImportGraph.test.ts`, `desktopI18n.test.ts`, `macIconAssets.test.ts`).
- `pnpm -r typecheck`: **exit 0** across all 18 workspace packages.
- `pnpm lint:oxlint`: **exit 0** (`0` warnings, `0` errors across 12,335 files).
- `pnpm check:i18n`: **exit 0** (`9` languages, `10,942` keys, `0` missing, `0` problems, `0` hardcoded).
- `pnpm check:ratchets`: **exit 0** (11,597 source files scanned; `non-null-assertions: 0/0`, `casts-to-any: 0/0`, `loop-string-concat: 0/0`, `os-side-effect-apis: 0/0`, `ts-orphan-exports-and-stubs: 218/219`).
- `node scripts/verify-electron-fuses.ts`: **exit 0** (`4/4` minimal macOS entitlements PASS, `0%` `disable-library-validation`).
- `node scripts/check-discipline.ts origin/goat2 HEAD`: **exit 0** (`discipline: 0 finding(s)`).
- `NOT RUN:` GUI screenshot capture (`ui-screenshot-waived` — pure Electron main-process menu/context-menu/tray/dialog code).
- `NOT RUN:` Full Rust workspace suite (`crates/**` untouched) and `lane=full` CI (`0 ci:*` labels per lane rules).
