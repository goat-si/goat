# 2026-12-09 P4 cold-start tail: SB-05 entry leftovers, SB-01 post-paint desktop work

## Goal
Finish the Part 4 cold-start rows SB-05 (web production bundle) and SB-01/SB-02 (desktop boot waterfall) on top of what
already landed: #4700 (P4-C, fake host and demo world in their own chunk, `entryIsolation.ts` guard), #4695 (P4-A,
window loads at once, no reload for the host) and #4705 (P4-A2, bundled main with a lazy subsystem chunk).

## Baseline & Audit Evidence
Baseline `origin/goat2` at `3676f7f336` (2026-12-09).

- Observed (`pnpm --filter @goat2/web build`): entry chunk `index-*.js` 10,122,357 bytes; `demoHost-*.js` 276,582 bytes.
- Observed (source map of the same build, modules matching fake/demo/scene/fixture): the entry still holds
  `apps/web/src/scenes.ts` (5,905 source bytes; `sceneUi` is used only when `?fake=` is set) and
  `apps/web/src/v1/seam/fixture/V1Fixture.tsx` (1,689 source bytes, `?v1fixture`). `hosted/hostedRuntime.ts`
  `buildFakeHostedSnapshot` is in the entry too, but `HostedSecurity.test.ts` requires
  `applyHostedOriginSceneGate("hosted-workspace", false)` to set the hosted fake snapshot synchronously, so it stays.
- Inferred from code: `apps/desktop/src/preload.cts` reads the host endpoint with `ipcRenderer.sendSync`, so the renderer's
  boot waits whenever the main process is busy.
- Inferred from code: `syncCliShimsOnce` (`apps/desktop/src/main.ts`) runs on the first host-ready state and calls
  `cliShim.ts` `syncCliShimsAtStartup`, which is synchronous and runs `execFileSync(<shim>, ["version"])` (then
  `--version`, 2 s timeout each) for every shim that is a regular file. Attaching to an already running service host
  makes that state arrive within milliseconds, while the first window is still loading.
- Inferred from code: the ready handler runs `desktopUpdaterBackend.configure()` (starts the leftover sweep: file deletes,
  disk-image ejects; the first check is already 15 s later in `updates/DesktopUpdates.ts`), the tray, system wake and
  `registerDefaultProtocolClients` (LaunchServices / registry writes) before `createWindow()`.

## Decisions
- Web: `main.tsx` loads `scenes.ts` with `import()` only when `?fake=` is set, in parallel with the demo host chunk; a
  real host with no scene still mounts synchronously in the first task. `entryIsolation.ts` lists `src/scenes.ts`, so the
  build and `entryIsolation.test.ts` fail if it comes back. V1Fixture is left: it is reached through `@v1/surfaces`,
  which the entry needs anyway, and moving it means importing v1 internals from `main.tsx` for 1.7 KB.
- Desktop: new `apps/desktop/src/app/afterFirstPaint.ts`, a gate that queues work until the first app window's
  `ready-to-show` (or a 10 s cap from the window's creation, so work still runs when a window never paints) and then runs
  each task in its own macrotask (`setImmediate`), logging `boot: first app window painted N ms after it was created`.
  Through it run: the CLI shim sync, `desktopUpdaterBackend.configure()` and `registerDefaultProtocolClients`. The tray
  and system-wake hooks move after `createWindow()` (same tick, so no tray feed can arrive before the tray exists).
  Updater code under `apps/desktop/src/updates/` is not changed; only the moment main.ts calls `configure()` moves.
- Not touched (non-overlap): `apps/desktop/src/updates/`, `screen/`, `preview/`, `apps/web/src/host/demo*`.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_p4_coldstart_tail` | Part 4 cold-start tail lane | web scenes chunk, desktop post-paint gate | see PR |

## Verification Proofs
Pending.

## Open Gaps
- `V1ThreadDetailsPopover` and `V1CommandPalette` stay in the entry (P4-C open gap).
- An official ademark A1 pair needs a packaged release build on a clean machine.

