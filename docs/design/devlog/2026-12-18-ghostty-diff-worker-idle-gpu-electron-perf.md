# 2026-12-18 — Ghostty WASM Terminal Reuse, Diff Worker Cap, Idle GPU Pause & Electron Startup/Reclaim

Base: `origin/goat2` (`534cb24f3c5527afbbb52175bca3d63eeea3d861`)
Class: C3 (cross-module performance changes across `apps/web` and `apps/desktop`)

## Problem & Root Causes

1. **Ghostty WASM terminal per-event churn (`apps/web/src/terminal/ghostty/`)**
   - `runtime.ts`: `GhosttyRuntime.load()` buffered full WASM bytes via `response.arrayBuffer()` sequentially for both binaries, and `alloc()` allocated a fresh `Uint8Array` wrapper and zero-filled even write-only buffers.
   - `core.ts`: short writes, key UTF-8 text, mouse size/position reports, focus reports, paste encoding, viewport scroll requests, point coordinate conversions, and selection range queries each performed per-call `ghostty_wasm_alloc_u8_array` / `ghostty_wasm_alloc_usize` + free pairs and two-pass encode probes. Full-refresh `snapshot()` allocated a throwaway grid of `rows * cols` empty cells before immediately overwriting every row from the iterator. Key-up events ran full key-encoder ABI sequences even when Kitty report-event-types (`flag 2`) was off.
   - `surfacePointer.ts`: `hasSelection()` decoded the full UTF-8 `selectionText()` string just to check non-emptiness.
   - `surfaceInput.ts`: `onKeyUp` invoked `core.encodeKey(event, "release")` unconditionally on every tracked key release.
   - `renderer.ts`: `renderGhosttySnapshot()` pushed/popped a Canvas 2D clip region (`save`/`beginPath`/`rect`/`clip`/`restore`) and allocated `slice().map().join("")` arrays + style closures on every styled text run.
   - Note on terminal search: no terminal scrollback search feature exists in `apps/web/src/terminal/` on `origin/goat2`; no unwired API was added.

2. **Diff worker pool bloat, double-render, expand fade & idle GPU animations (`apps/web/src/`)**
   - `components/DiffWorkerPoolProvider.tsx`: capped WASM Shiki workers at 6 (with 240 AST LRU entries), subscribed to all client settings changes even though `resolveDiffThemeName()` only depends on rendered light/dark appearance, and unconditionally called `onStoreChange()` synchronously inside `subscribeSharedWorkerPool` on every mount.
   - `components/diffs/StyledDiffCodeView.tsx`: applied `@starting-style { opacity: 0 }` unconditionally to `[data-diff], [data-file]`, triggering 200ms opacity transitions on initial mount and virtualized scroll remounts.
   - `motion/motion.css` & `motion/motionClock.ts`: infinite Tailwind/ambient utility classes (`.animate-pulse`, `.animate-spin`, `.animate-ping`, `.animate-skeleton`, `.animate-status-ping`, etc.) were not paused under `html[data-motion-rest="true"]`, and hiding the page transitioned the governor to `paused` without setting `data-motion-rest="true"`.

3. **Electron Nightly V8 code cache, startup ordering & popout memory reclaim (`apps/desktop/src/`)**
   - `electron/ElectronProtocol.ts`: `goat2-nightly` omitted `codeCache: true` even though Nightly serves packaged content-hashed bundles like `goat2`.
   - `main.ts`: `beginDesktopHostStart()` ran after UA/protocol setup; initial application menu construction ran before `createWindow()`; `macSnapShotIpc.syncShortcut()` ran synchronously before `createWindow()` instead of behind `afterFirstPaint`. (`browserSessions.getSession("default")` was already deferred prior to this change.)
   - `preload.cts`: audited `ipcRenderer.sendSync("goat2:host-info")`. Kept unchanged because `info.build !== null` synchronously gates `contextBridge.exposeInMainWorld("goat2Desktop", ...)` (security boundary for untrusted frames), `apps/web/src/branding.ts:35` reads `window.goat2Host.build` synchronously at top-level module load, and placing auth tokens in `additionalArguments` would expose secrets via process argv to subframes.
   - `window/threadPopouts.ts`, `window/threadPopoutWindow.ts`, `window/idleMemoryReclaimWindow.ts`: popout windows were never attached to `idleReclaim`; `createThreadPopoutManager` held the hidden main window unthrottled (`thread-popouts`) for as long as any popout was open; `collectGarbage` called `HeapProfiler.collectGarbage` without best-effort `Memory.purgeMemory`.

## Changes Made

- **`apps/web/src/terminal/ghostty/runtime.ts`**: parallel WASM fetches + `WebAssembly.instantiateStreaming` for `application/wasm` responses (with `arrayBuffer` fallback), added `allocUninitialized()`, and switched `alloc`/`allocOpaque`/`bytes`/callbacks to reuse cached `memoryBytes()` / `memoryDataView()`.
- **`apps/web/src/terminal/ghostty/core.ts`**: pre-allocated reusable WASM scratch slots (`writtenSlot`, `writeScratch` with re-entrancy guard, `encodeScratch` with single-pass fast path, `keyTextScratch`, `mouseSizeScratch`, `mousePositionScratch`, `scrollScratch`, `pointScratch`, `gridRefScratch`, `gridRefScratchEnd`, `coordinateScratch`, `selectionScratch`, `selectionFormatOptions`), freed on `dispose()`; added zero-decode `hasSelection()` and `isKittyReleaseReporting()`; skipped key-up encoding when Kitty releases are disabled; skipped throwaway grid allocation on `dirty === 2` full refreshes; reused a scratch array for row text assembly.
- **`apps/web/src/terminal/ghostty/surfacePointer.ts` & `surfaceInput.ts`**: routed `hasSelection()` to `core.hasSelection()` and skipped `encodeKey(..., "release")` when `!core.isKittyReleaseReporting()`.
- **`apps/web/src/terminal/ghostty/renderer.ts`**: hoisted background color, replaced per-run `save/clip/restore` with a lazy once-per-row clip, replaced `slice/map/join` with a reusable scratch array, eliminated per-run style closures, and cached `context.font`/`fillStyle` within each row.
- **`apps/web/src/components/DiffWorkerPoolProvider.tsx`**: capped pool size to `min(3, floor(cores / 2))` (floor 2) and AST LRU cache to 120, removed the unused `subscribeClientSettings` listener, and gated synchronous `onStoreChange()` to initial pool creation ticks so subsequent mounts do not double-render.
- **`apps/web/src/components/diffs/StyledDiffCodeView.tsx`**: gated `[data-diff], [data-file]` transition and `@starting-style` opacity behind `--goat-diff-expand-transition` / `--goat-diff-expand-start-opacity` (defaulting to `none` / `1`), enabling the 200ms fade only on explicit header/expand clicks while honoring `data-reduced-motion` and clearing on scroll.
- **`apps/web/src/motion/motion.css` & `motionClock.ts`**: added Tailwind and ambient animation classes to `html[data-motion-rest="true"]` and applied `data-motion-rest="true"` whenever `snapshot.resting || !snapshot.pageVisible`.
- **`apps/desktop/src/electron/ElectronProtocol.ts`**: enabled `codeCache: true` on `goat2-nightly` alongside `goat2` via exported `desktopSchemePrivileges()`.
- **`apps/desktop/src/main.ts`**: moved `beginDesktopHostStart()` to the start of `whenReady`, moved initial `refreshApplicationMenu()` past `createWindow()`, deferred `macSnapShotIpc.syncShortcut()` behind `afterFirstPaint`, and passed `idleReclaim` into `threadPopoutWindow` options.
- **`apps/desktop/src/window/threadPopouts.ts` & `threadPopoutWindow.ts`**: attached `idleReclaim` to every popout window and stopped holding the main window unthrottled when popouts are open.
- **`apps/desktop/src/window/idleMemoryReclaimWindow.ts`**: invoked best-effort CDP `Memory.purgeMemory` alongside `HeapProfiler.collectGarbage` during idle full reclaim and critical memory pressure reclaim.

## Verification

- Red-first unit tests failed before each change and passed after:
  - `pnpm --filter @goat2/web exec vitest run --project unit src/terminal/ghostty/ src/components/DiffWorkerPoolProvider.test.tsx src/components/diffs/StyledDiffCodeView.test.ts src/motion/motionCss.test.ts src/motion/motionClockDeltas.test.ts` (12 files, 151 tests passed)
  - `pnpm --filter @goat2/web exec vitest run --project browser src/terminal/ghostty/renderer.browser.test.ts src/terminal/ghostty/engine.browser.test.ts src/motion/motion.browser.test.tsx src/lib/idleMemoryReclaim.browser.test.tsx` (4 files, 41 tests passed)
  - `pnpm --filter @goat2/desktop test` (full desktop suite passed)
  - `pnpm --filter @goat2/web typecheck && pnpm --filter @goat2/desktop typecheck` (passed)
  - `pnpm lint:oxlint` (passed)
  - `pnpm check:ratchets` (passed)
  - `git diff --check` (passed)
  - `node scripts/check-discipline.ts origin/goat2 HEAD` (passed, 0 findings)
- Independent local review (`gpt-6.3-astra`, `high`, `default` tier): **PASS (0 P0, 0 P1)**. Follow-up polish applied for P2/P3 notes:
  - Bounded synchronized-output `indexOf(0x1b)` scan to the written subarray in `core.ts`.
  - Refreshed `memoryBytes()` inside `setTheme`'s `setRgb` helper so mid-call WASM memory growth cannot detach the cached view.
  - Restricted `instantiateStreaming` in `runtime.ts` to exact `application/wasm` MIME with cloned buffered fallback on streaming rejection.
  - Kept per-run horizontal clip for `first.italic` runs in `renderer.ts` so italic glyphs cannot overhang into adjacent columns while upright runs clip once per row.
  - Ignored header button/anchor/viewed-toggle clicks in `StyledDiffCodeView.tsx` before arming the expand fade.
  - Noted reviewer observation that `Memory.purgeMemory` may be absent on some Electron/Chromium builds; the call remains best-effort behind `try/catch` alongside `HeapProfiler.collectGarbage` so full GC and debugger detach always succeed.
- `NOT RUN:` Rust `cargo` builds/tests (TypeScript-only change, zero Rust files touched); packaged Electron installer/notarization build.
