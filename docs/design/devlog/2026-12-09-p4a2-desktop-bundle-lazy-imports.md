# 2026-12-09 P4-A2 (SB-02): bundle the desktop main process, lazy subsystems

Lane: `goat2_part4_p4a2_desktop_bundle_lazy_imports`. Base: `origin/goat2` at `fd58f1f725` (after #4695 P4-A). Class: C3
(build pipeline and main-process boot order of `apps/desktop`; no IPC channel, preload contract or handler changes).

## Problem

`apps/desktop` shipped tsc's unbundled output: 173 files in `dist/`. `dist/main.js` reached 153 modules (1.83 MB of
tsc output) through static imports, all loaded and evaluated before main.ts's first line and before Electron's ready
event: the browser/preview stack, updater, snapshot, passkeys, screen relay, computer-use safety, tray, permission
guide, editor launcher, CLI links and the login-shell probe.

## Decisions

- Bundler: rolldown 1.3.4, already in the lockfile through vite 8.4.0; added to the catalog and as a desktop
  devDependency (no new package in `pnpm-lock.yaml`, one importer edge). GOAT v1 also bundles its desktop main
  process with rolldown (`vp pack`, goat-si/goat `apps/desktop/vite.config.ts` @ 916b5ccc1b2). tsdown is not in the
  workspace.
- `apps/desktop/scripts/bundle-main.ts`: ESM entry `dist/main.js`, chunks `dist/<name>-<hash>.js` (all in `dist/`, so
  every chunk's `import.meta.url` directory is `dist`); the three `.cts` preloads as single strict CommonJS files at
  their old paths. External: `electron`, `node:*`, `@goat2/secret-redaction` (still resolved from
  `dist/node_modules`, emitted by `scripts/emit-secret-redaction.ts`). Not minified; JSDoc comments dropped.
  `tsconfig.build.json` is gone; `node --test` keeps running the TypeScript sources.
- Lazy boundary: `src/mainSubsystems.ts` re-exports everything main.ts first needs after ready. main.ts starts
  `import("./mainSubsystems.ts")` at its first line; `whenReady` awaits it and runs `installSubsystems()` (the old
  top-level construction code, same order) before the tray, menu, first window and host start. So every installer's
  IPC handlers still exist before any renderer can call them, and every `ipcMain.*` in main.ts is still top-level.
- Paths reachable before install are guarded by `subsystemsInstalled`: host `onState` (relay, safety bridge, CLI
  links), `getPasskeyBridgeConnection`, `second-instance` (queued, replayed after the first window), `activate`,
  `before-quit`/`will-quit` (a quit before install skips the disposals and marks the boot abandoned), and the
  deep-link / open-file / app-link window creation (was `app.isReady()`). A chunk that fails to load or a subsystem
  that throws while built shows an error box and exits, as the same failure in a static import did.
- Split for the boot chunk: `preview/localPreviewScheme.ts` (scheme privileges registered before ready) and
  `shell/sshSessionEnvironment.ts` (SSH variables dropped at load), both re-exported from their old modules.
- `permissions/showPermissionGuide.ts` now finds `mac-permission-preload.cjs` beside its chunk in `dist/` and the icon at
  the app root.
- P4-A's "no await in the ready handler" rule becomes "the only await is the subsystem chunk"
  (`mainBootNoReload.test.ts`); the probe below shows it holds no window back.

## Check

Boot chunk (entry plus its static chunk imports, `bootChunk()`): 1,284,793 bytes / 153 modules bundled before the
lazy split (1,254.7 KiB) -> 193,000 bytes / 41 modules (188.5 KiB). Lazy chunks: `mainSubsystems` 1,078 KiB plus the five
request-time chunks from the 2026-12-08 lane.

Electron 45.5.0 startup probe on this MacBook Air (12 alternating runs each, scratch data dir, `GOAT2_HOST_BIN=/bin/false`,
protocol registration stubbed, exits at the first `browser-window-created`), median ms since process start (min):

| mark | base (tsc, `fd58f1f725`) | after |
|---|---|---|
| `main.js` evaluated | 70.7 (69.4) | 52.8 (51.5) |
| `app.ready` | 94.2 (92.7) | 77.4 (75.9) |
| first `BrowserWindow` | 153.4 (151.4) | 141.8 (139.8) |

ASAR smoke: the built `dist` packed with `apps/desktop/scripts/pack-app-asar.ts` and run by Electron from `app.asar`: the
first window opened (subsystem chunk loaded and installed), all 7 chunks imported from inside the archive, and the
three preloads exist at the paths main.ts and the permission guide use. The preloads parse inside Electron's
sandboxed preload wrapper and declare none of its parameter names.

Guards: `src/bootBundle.test.ts` bundles in memory with the build's config and fails over 200,000 bytes or when a listed
subsystem is in the boot chunk (a static `preview/Manager.ts` import added to main.ts: 844,322 bytes, both cases fail);
`src/startupImportGraph.test.ts` checks the source graphs and the install order; `preview/secretRedactionDist.test.ts`
now keys on `dist/main.js` (it would have skipped forever on the old `dist/preview/CaptureRedaction.js`).

Gates: `pnpm --filter @goat2/desktop build` exit 0; `pnpm --filter @goat2/desktop typecheck` exit 0;
`cd apps/desktop && pnpm test` 1210 tests, 1210 pass, 0 skipped, 0 fail (base 1201); `pnpm check:ratchets` pass;
`node scripts/check-discipline.ts origin/goat2 HEAD` 0 findings.

## Review (Codex xai/grok-4.7, read-only, one round on 655689837d)

No P0/P1. P2s taken: a quit while whenReady awaits the chunk now marks the boot abandoned in before-quit (no host
exists yet, so that quit cannot be cancelled); `bootBundle.test.ts` bundles the preloads in memory and parses each one
as Electron runs a sandboxed preload (strict, only `require("electron")`), and checks `@goat2/secret-redaction` stays an
import (CI tests without a dist build, so `secretRedactionDist.test.ts` skips there). Rolldown renames a top-level
binding that would shadow a wrapper parameter (a `const process` added to a preload still parsed), so v1's IIFE wrapper is
not needed for that. Fix forward (P3): sourcemaps for desktop.log frames; runtime guards on the post-install IPC
handlers (no renderer exists before install today).

NOT RUN: `scripts/build-dev-app.sh` full Dev app build and install (heavy; the ASAR smoke covers the dist layout it packs);
Windows and Linux packaged runs (`scripts/release/package-platform-release.ts` copies the same `dist`).
