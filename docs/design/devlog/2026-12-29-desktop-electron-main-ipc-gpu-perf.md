# Electron Main, Preload, IPC, WebContents & GPU/Memory Performance Sweep

- **Date:** 2026-12-29
- **Base:** `origin/goat2` (`d3a821103c17ffdd03059c1f3cab91d1432fbe56`)
- **Code commit:** `6d59918f8b6015673db5ecfe32ad0876e6913380`
- **Scope:** `apps/desktop/src/` (excluding `apps/desktop/src/mainQuit.ts`, which is owned by a parallel crashpad lane; `crates/goat2-host-core/src` `+0L`)

## Motivation & Reported Profiling Context

- **Reported:** Live macOS profiling observed Electron Main RSS at 321 MB (262 MB peak footprint) and GPU Helper footprint at 231–251 MB (800 MB peak, 44–45 IOSurfaces totaling ~153 MB).
- **Observed (static audit of `apps/desktop/src/` at `d3a821103c`):** Every `ipcMain.handle`/`on`, `webContents.send`, `sendSync`, `fs.*Sync`, `execSync`/`spawnSync`, `BrowserWindow`, `WebContentsView`, `session`, `protocol.handle`, `setInterval`/`setTimeout`, `powerMonitor`, `Menu.buildFromTemplate`, and `Tray` rebuild path was inventoried. Seven concrete sources of ongoing main-process CPU churn, synchronous disk I/O, redundant native OS menu/badge/window-bounds work, missing background throttling, and unbounded/uncleaned lifecycle handles were identified and patched.

## Root Causes & Fixes (`6d59918f8b`)

### 1. Child `goat2-host` Stderr/Stdout Start-Watch Retention
- **Finding:** `apps/desktop/src/hostErrorRedaction.ts` (`attachHostStartWatch`) and `apps/desktop/src/hostSupervisor.ts` (`#watchStart`, `#spawn`, `#clearReadyTimer`) left the startup stderr/stdout `data` listeners attached for the entire lifetime of a healthy child host process. Every host runtime stderr line was UTF-8 decoded, split, regex-redacted, and pushed through `onError` -> `#set({ lastError })` -> `onState` IPC broadcasts to renderer windows even after the host was ready.
- **Fix:**
  - `apps/desktop/src/hostErrorRedaction.ts`: `attachHostStartWatch` now tracks named `onData`/`onEnd` listeners and a `stopped` flag; its cleanup accepts `{ keepStderr?: boolean }` and by default detaches both listeners and drops buffered `pending` text immediately. `onEnd` also detaches `onData`.
  - `apps/desktop/src/hostSupervisor.ts`: `#clearReadyTimer(keepStderr = false)` detaches stderr immediately on `#maybeReady`, `#endLookups`, `stop()`, `restart()`, and `#spawn()`; `#onExit` passes `!wasUp` so pre-ready startup crash stderr still drains until `end`. `#spawn()` uses a named `onStdout` listener and detaches it once `announce !== null` or generation changes. `#watchStart` also bails out if `cancelled && !keepStderrOnCancel` before the lazy `import("./hostErrorRedaction.ts")` resolves, preventing late replay of early chunks.

### 2. Periodic Sync Disk I/O & Unnecessary Focus Stat Calls
- **Finding:** `apps/desktop/src/updates/updateWindow.ts` (`watchUpdateWindow`) called `openDate()` (synchronous `readFileSync("settings.json")` + `JSON.parse()`) every 60 seconds even when `updates.getState().downloadedVersion === null`. `apps/desktop/src/main.ts` ran synchronous `desktopUpdaterBackend.checkBundleUnlinked()` (`lstatSync`) on every window `focus` event without throttling, and `apps/desktop/src/updates/desktopUpdateBackend.ts` re-stat'd even after already entering `unlinked_bundle_restart_required`.
- **Fix:**
  - `apps/desktop/src/updates/updateWindow.ts`: Guard on `updates.getState().downloadedVersion === null` before calling `openDate()`.
  - `apps/desktop/src/updates/desktopUpdateBackend.ts`: Short-circuit `checkBundleUnlinked()` when status is already `unlinked_bundle_restart_required`.
  - `apps/desktop/src/main.ts`: Throttle focus-triggered `checkBundleUnlinked()` checks to at most once per 10 seconds using monotonic `performance.now()`.

### 3. Native Menu, Tray, Title, Badge, Bounds & i18n Churn
- **Finding:** Duplicate `ui-strings` pushes rebuilt the full native Application Menu, Tray menu, and window titles; `desktopText.ts` reconstructed `Intl.PluralRules` on every plural lookup and re-extracted English placeholder signatures on every catalog push; `setNotificationBadge` re-invoked `app.setBadgeCount` or decoded base64 PNGs via `nativeImage.createFromDataURL` + `win.setOverlayIcon` even when unchanged; `DesktopTray` called `tray.setToolTip` and rebuilt menus on unchanged computer-use snapshots; `attachMainWindowBounds` rewrote window state JSON synchronously on `close` even when bounds/maximized state were unchanged; `updateTitles` called `win.setTitle` even when unchanged.
- **Fix:**
  - `apps/desktop/src/i18n/desktopText.ts`: Cache `Intl.PluralRules` per locale and `DESKTOP_TEXT_EN` placeholder signatures lazily; detect identical `{ locale, strings }` payloads in `setDesktopUiStrings` without bumping `uiStringsRevision` or notifying subscribers; export `desktopUiStringsVersion()`.
  - `apps/desktop/src/mainIpcHandlers.ts`: Skip native menu/tray/title rebuilds in `onUiStrings` when `desktopUiStringsVersion()` did not change; deduplicate `setNotificationBadge` on POSIX (`app.setBadgeCount`) and Windows (`nativeImage.createFromDataURL` + `win.setOverlayIcon`, using a `WeakSet<BrowserWindow>` so newly opened windows still receive the active overlay).
  - `apps/desktop/src/tray/DesktopTray.ts`: Deduplicate `tray.setToolTip` and short-circuit `updateComputerUse` when `{ threadCount, appCount, statusText }` is unchanged.
  - `apps/desktop/src/window/attachMainWindow.ts`: Skip duplicate synchronous `writeMainWindowState` disk writes when `(bounds, maximized)` has not changed.
  - `apps/desktop/src/main.ts`: Skip `win.setTitle(title)` when `win.getTitle() === title`.

### 4. Background Throttling, Hidden GPU/Renderer Memory Purge & Idle Reclaim
- **Finding:** Main-window `<webview>` attachments (`attachMainWindow.ts`), doc-viewer guests (`docViewerIsolation.ts`), and preview popups (`PopupLifecycle.ts`) did not explicitly lock `backgroundThrottling: true`; freezing hidden idle preview tabs (`ControlSession.ts`) did not send `Memory.purgeMemory`; hiding/minimizing the main window did not notify main-process `idleHeapReclaim`.
- **Fix:**
  - Locked `backgroundThrottling: true` in `apps/desktop/src/window/attachMainWindow.ts`, `apps/desktop/src/security/docViewerIsolation.ts` (`DOC_VIEWER_WEB_PREFERENCES`), and `apps/desktop/src/preview/PopupLifecycle.ts`.
  - `apps/desktop/src/preview/ControlSession.ts`: Send best-effort CDP `Memory.purgeMemory` immediately after freezing an idle hidden guest.
  - `apps/desktop/src/window/idleMemoryReclaimWindow.ts` & `apps/desktop/src/main.ts`: Added `onWindowHidden` callback on `hide`/`minimize` wired to `desktopRuntime?.idleHeapReclaim.noteCandidate("window-hidden")`.

### 5. Document Viewer & Preview / Recovery Timer & Memory Bounds
- **Finding:** `docViewerIsolation.ts` scheduled an un-cancellable 60-second expiry timer per opened document, pinning up to 64 MiB HTML bodies after `close()`, `bind()`, or eviction; its per-document `refused` URL `Set` had no upper bound; empty `admitted` sets stayed in the map. `preview/Manager.ts` left 30-second `axWarm` timers running across `clearAgentActivity`/`destroy` and could arm one for a destroyed `WebContents`. `main.ts` and `window/threadPopouts.ts` did not clear `render-process-gone` recovery timers when the window closed.
- **Fix:**
  - `apps/desktop/src/security/docViewerIsolation.ts`: Cancel `entry.cancelExpiry` on `release()` and `bind()`, cap `entry.refused` at `DOC_VIEWER_MAX_REFUSED_URLS = 512`, and prune empty `admitted` sets.
  - `apps/desktop/src/preview/Manager.ts`: Clear `axWarm` timers on `clearAgentActivity` and `destroy()`, and guard arming with `!wc.isDestroyed()`.
  - `apps/desktop/src/main.ts` & `apps/desktop/src/window/threadPopouts.ts`: Clear pending `render-process-gone` recovery timers on window `closed`.

### 6. Watchdog Blur/Battery/Suspend Coalescing & `SYSTEM_WAKE` Scoping
- **Finding:** `mainSubsystemInstall.ts` triggered `watchdog.evaluateNow("window-blur")` (`app.getAppMetrics()` + Linux `/proc/meminfo` sync read) on every `browser-window-blur` event without throttling; the 60s watchdog timer never paused on `powerMonitor` `suspend` or slowed down on battery; `main.ts` broadcast `SYSTEM_WAKE` to `BrowserWindow.getAllWindows()` instead of only live trusted app windows.
- **Fix:**
  - `apps/desktop/src/runtime/lowMemoryWatchdog.ts`: Added `batteryIntervalMs` (default `max(intervalMs, 180_000)`), `initiallyOnBattery`, `setPaused(paused)`, and `setPowerMode("ac" | "battery")` with complete timer teardown in `dispose()`.
  - `apps/desktop/src/mainSubsystemInstall.ts`: Throttled blur watchdog evaluations to once per 10 seconds (`BLUR_WATCHDOG_MIN_INTERVAL_MS = 10_000` via monotonic `performance.now()`), wired `powerMonitor` `suspend`/`resume`/`on-battery`/`on-ac` (re-checking `isOnBatteryPower()` on resume), and removed all four `powerMonitor` listeners in `desktopRuntime.dispose()`.
  - `apps/desktop/src/main.ts`: Scoped `SYSTEM_WAKE` broadcasts to live trusted `allAppWindows()`.

## Independent Code C-Gate Review

- Independent review ran against commit `3a0e5a870a` (verdict: **APPROVE**, 0 P0, 0 P1).
- All 6 non-blocking P2 suggestions from the review were folded into `6d59918f8b`:
  1. Early-return in `hostSupervisor.ts` `#watchStart` when `cancelled && !keepStderrOnCancel` before lazy `hostErrorRedaction` load finishes (and `stderr: ended ? null : child.stderr`).
  2. Include `appCount` in `DesktopTray.ts` `sameComputerUse`.
  3. Monotonic `performance.now()` for the 10s focus/blur throttles in `main.ts` and `mainSubsystemInstall.ts`.
  4. Re-sync battery power mode via `readOnBattery()` on `powerMonitor` `resume` in `mainSubsystemInstall.ts`.
  5. Guard `axWarm` timer creation with `!wc.isDestroyed()` in `preview/Manager.ts`.
  6. Reset shared `desktopText` state in `finally` inside `mainIpcHandlers.perf.test.ts`.

## Verification (Fresh on Final HEAD)

- **Desktop build + boot bundle:** `pnpm --filter @goat2/desktop build` + `src/bootBundle.test.ts` (boot chunk within 200 KiB budget, pure ASCII emitted chunks).
- **Targeted desktop unit & regression suite:** 17 test files covering all 17 modified production files + boot/post-paint/OAuth/perf suites (`201/201` passed).
- **Typecheck:** `pnpm --filter @goat2/desktop typecheck` (0 errors).
- **Discipline gate:** `node scripts/check-discipline.ts origin/goat2 HEAD` (`0 finding(s)`).
- **Surface parity gate:** `pnpm check:parity` (`0 finding(s)`).
- **Line-count cap:** Max modified non-test `.ts` file is `apps/desktop/src/preview/Manager.ts` at 999 lines (all 17 modified non-test files `<= 999` lines).
- **UI screenshot waiver (`ui-screenshot-waived`):** Pure Electron main-process, IPC, lifecycle, and memory-management optimizations with zero visual/DOM/CSS/layout changes.

### `NOT RUN:`
- `NOT RUN:` Live macOS / Windows Electron app profiling with Activity Monitor / `footprint` / GPU IOSurface counters (Linux headless worktree; live RSS/IOSurface delta is inferred from removed listeners/timers/throttling gaps and must be measured on a macOS desktop build).
- `NOT RUN:` `pnpm check:ratchets` (fails in this worktree because `apps/web` optional native dependency `oxc-transform-react` is not installed; `apps/web` was not touched, and the `file-lines-over-1000` ratchet for all touched files was verified directly via `wc -l`).
- `NOT RUN:` Full `pnpm --filter @goat2/desktop test` green gate on Node v22.24.0 (2934/2961 passed; 5 pre-existing untouched test files fail under Linux Node v22.24.0 due to `compileCache` API mismatch, ASAR EXDEV, and Node 22 timer/event-loop differences unrelated to this diff).
