# 2026-12-08 Desktop startup: preload and main-process import graph

Lane: `goat2_r4_desktop_preload_opt`. Base: `origin/goat2` at `71ff7ddfb`. Class: C2 (one package, `apps/desktop`; no contract, IPC channel or handler registration moves).

## Phase P: measurements (before)

Measured on a Linux lane VM (4 cores), Electron 45.5.0 under Xvfb, compiled `apps/desktop/dist` (`pnpm --filter @goat2/desktop build`),
scratch data dir and `HOME`, `GOAT2_HOST_BIN=/bin/false`, a `data:` page as the app URL and a stamped `build-info.json`
(so the unpackaged `git` probes in `readBuildInfo` do not run, as in a packaged app). The probe is an ESM entry that records
`performance.now()` marks and then `await import()`s `dist/main.js`. Warm page cache, 5-7 runs, medians.

### Preload

- `src/preload.cts` compiles to one 41 KB `dist/preload.cjs`. Its only runtime `require` is `electron`; every other import is `import type`.
  No second bridge or duplicate `exposeInMainWorld`. Nothing to split.
- Its one synchronous IPC (`goat2:host-info` via `sendSync`) stays: the window reloads when the host changes, and the answer must be the
  host of that load (`additionalArguments` would be frozen at window creation).
- Every `on*` subscription returns a matching `removeListener`.

### Main process timeline (ms since process start, median)

| phase | ms |
|---|---|
| probe entry to first line of `main.js` (linking/evaluating its static imports) | ~70 |
| `main.js` top-level body (of which `createPreviewManager` ~10) | ~15 |
| main evaluated to `app.ready` | ~40 |
| `whenReady` to `createWindow` (tray 7, default browser session 13-19, menu 6-11) | ~30 |
| `createWindow` | ~10 |

Loading the 154 static modules alone (no `main.js` body), in Electron: 61-81 ms (median 63).

### Static import graph of `dist/main.js`

155 modules, 1,982,316 bytes. Largest subgraphs reachable only through one direct import of `main.js`:
`preview/Manager` 718 KB / 43 modules, `updates/desktopUpdateBackend` 205 KB / 18, `screen/ScreenRelay` 152 KB / 5,
`passkeys/PasskeyBridgeServer` 99 KB / 3.

## Plan

Defer three subgraphs that run only inside an already async request/install path, behind a cached `import()`:

1. `screen/ScreenRelay.ts` `serveRequest` (already async, called per relay frame): load `ScreenTabOps.ts` and `ScreenTabVerify.ts`
   (and `ScreenTabExtras.ts` through them) on the first request. A failed load is logged and refused `unavailable`, so the relay still replies and
   frees its `serving` entry (its `.then` has no `catch`).
2. `passkeys/PasskeyBridgeServer.ts` `#processRequestLine` (already async): load `policy.ts` (and the 67 KB vendored public suffix list) before
   `validateWirePayload`, inside the existing `try`, so a failed load fails closed (`invalid_request`). The bridge only starts on macOS, so
   Linux/Windows never load it. No await is added after the busy check, so the "one ceremony at a time" check and `#activeCeremony` assignment
   stay in one synchronous run; two concurrent requests resume in arrival order.
3. `updates/desktopUpdateBackend.ts` `installUpdate` (async, runs only to install a verified update): load `applyVerifiedUpdate.ts` there;
   `createNodeInPlaceUpdateDeps()` moves with it (it is pure). Injected `inPlaceUpdateDeps` (tests) keep working.

Not changed, with reasons:

- `preview/automation/AutomationPorts` (206 KB): created eagerly in `createPreviewManager` and called synchronously (`isAgentTab`).
- `Recording`/`Screencast`/`AnnotationCapture`: created eagerly; capture redaction is in that path.
- `ElectronUpdaterAdapter`/`DesktopUpdates`: built eagerly with the update IPC; deferring them would move update IPC readiness.
- Default browser session priming before `createWindow`: documented invariant (sessions primed before any `<webview>` can attach).
- No `ipcMain.handle`/`ipcMain.on` registration, window creation step, deep-link queue, tray, menu or updater configure call moves.

Renderer/IPC hot paths reviewed, no change needed: tray feed (coalesced, JSON-deduplicated, 1.5 s floor, `apps/web/src/desktop/trayMenuFeed.ts`),
badge (`count === shown` guard, `apps/web/src/notifications/badge.ts`), browser surface store (`present`/`presentContent` equality guards,
`apps/web/src/v1/browser/browserSurfaceStore.ts`), preview tab state (callers guard no-op updates, `apps/desktop/src/preview/TabLife.ts`),
window bounds (500 ms debounce, flushed on close, `apps/desktop/src/main.ts`).

### Regression guard

`apps/desktop/src/startupImportGraph.test.ts` walks the static (non-type) import graph of `src/main.ts` and asserts:
the deferred modules are not reachable, and the modules that register IPC handlers or bridges at load
(`updates/DesktopUpdaterIpc.ts`, `preview/ipc.ts`, `passkeys/DesktopPasskeyIpc.ts`, `snapShot/index.ts`, `ipcChannels.ts`) still are,
so nothing that must be registered before the first renderer `invoke` becomes lazy by accident.

## Verification floor

`pnpm --filter @goat2/desktop typecheck`, `cd apps/desktop && pnpm test` (baseline before: 1150 tests, 1146 pass, 4 skipped, 0 fail),
`pnpm check:ratchets`, `node scripts/check-discipline.ts`, `python3 scripts/check-layers.py --manifests`, and the startup probe after.

## Plan audit (Codex gpt-6.1-terra, xhigh, one round)

No P0/P1. Three P2, all taken:

- A failed relay load after the deadline or a cancel answered `unavailable`, which the relay does not remember, so a repeat id could run:
  the load failure now answers `expired` when the cancellation-aware clock is past the deadline.
- A graph guard alone does not prove IPC readiness: `startupImportGraph.test.ts` also checks that every `ipcMain.*` registration and the
  bridge installers (`createDesktopUpdaterBackend`, `installMacSnapShotIpc`, `installDesktopPasskeyIpc`, `installPreviewIpc`,
  `installPreviewEventForwarding`) are top-level statements of `main.ts`, that `main.ts` has no top-level `await`, and that `createWindow()`
  is only called inside functions/callbacks.
- Dynamic imports under the packaged loader: checked with an ASAR smoke (below).

## Build

- `apps/desktop/src/screen/ScreenRelay.ts`: cached `import()` of `ScreenTabOps.ts` + `ScreenTabVerify.ts` at the top of `serveRequest`.
- `apps/desktop/src/passkeys/PasskeyBridgeServer.ts`: cached `import()` of `policy.ts` inside the existing validation `try`.
- `apps/desktop/src/updates/desktopUpdateBackend.ts`: `import()` of `applyVerifiedUpdate.ts` inside `installUpdate`.
- `apps/desktop/src/startupImportGraph.test.ts`: the startup contract above. It fails on the base (the deferred modules are reachable) and passes after.

## Check (observed on this VM)

Static graph of `dist/main.js`: 155 modules / 1,982,316 bytes before, 148 / 1,765,258 after (-217 KB, -11%).

Electron startup, 15 alternating base/after runs, median ms since process start (min in brackets):

| mark | before | after |
|---|---|---|
| `main.js` evaluated (incl. static imports) | 84.2 (75.2) | 77.0 (71.8) |
| `app.ready` | 124.3 (108.8) | 113.1 (102.8) |
| first `BrowserWindow` created | 160.6 (144.5) | 160.2 (137.9) |
| static modules only, 10 runs | 60.5 (58.8) | 56.9 (53.9) |

Module evaluation and `ready` move about 7-11 ms earlier; the first-window median is within the noise of the `whenReady` steps
(browser session priming varies 13-19 ms run to run).

ASAR smoke: the after-build `dist` packed with `apps/desktop/scripts/pack-app-asar.ts` and run by Electron 45.5.0 from `app.asar`:
relay `serveRequest` answered `unsupported_op` for an unknown op (tab ops loaded) and `expired` past its deadline; the passkey bridge
answered `bridge_unavailable` for a valid request (policy loaded and passed) and "rpId must not be a public suffix" for `co.uk`
(public suffix list loaded); `./applyVerifiedUpdate.js` resolved from `updates/desktopUpdateBackend.js` inside the archive with both exports.

Gates: `pnpm --filter @goat2/desktop typecheck` exit 0; `cd apps/desktop && pnpm test` 1156 tests, 1152 pass, 4 skipped, 0 fail
(base 1150/1146/4/0, +6 new); `pnpm check:ratchets` exit 0; `node scripts/check-discipline.ts` 0 findings;
`python3 scripts/check-layers.py --manifests` ok.

NOT RUN: a fused, signed macOS app (OnlyLoadAppFromAsar + ASAR integrity validation) exercising the three first-use paths; the smoke ran the
same archive format on Linux without fuses. `pnpm --filter @goat2/web typecheck` and web vitest: `apps/web` is unchanged.

## Code review (Codex gpt-6.1-terra, xhigh, round 1 of 2)

P0/P1: none (reviewer ran the focused suites: 57 pass, 0 fail). P2s:

- Taken: a client disconnect or bridge dispose while the passkey policy loads could still publish blocked/unavailable/pending prompt state.
  `#processRequestLine` now returns right after the load when the socket is destroyed or the server disposed; a failed load still fails closed.
  Re-checked: desktop suite 1156 / 1152 pass / 4 skipped / 0 fail, typecheck exit 0, check-discipline 0 findings, ASAR smoke unchanged.
- Fix forward (P2, not blocking): `startupImportGraph.test.ts` matches `main.ts` by line and indentation; a TypeScript AST walk would accept
  harmless reformatting and also catch top-level calls nested in blocks.
