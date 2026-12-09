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
  `ready-to-show` (on Linux also its app page's `did-finish-load`: Linux can miss `ready-to-show`, and v1
  `DesktopWindow.ts:822-824` reveals on both there; elsewhere the page loads before its first frame), or a 10 s cap from
  the window's creation, so work still runs when a window never paints. It then runs
  each task in its own macrotask (`setImmediate`) and logs `boot: first app window painted (<signal>) N ms after it
  was created`. Through it run the CLI shim sync and `registerDefaultProtocolClients`. The tray and system-wake hooks
  move after `createWindow()` (same tick, so no tray feed can arrive before the tray exists).
- The updater stays configured at once (A-Gate round 1): the renderer's newer-host check
  (`apps/web/src/desktop/newerHostUpdateCheck.ts`) may ask for a check before the first paint, an unconfigured
  `DesktopUpdates.check` answers "not checked", and that version is never asked again. Its automatic first check is
  already 15 s after `configure()`, and `configure()` only starts asynchronous I/O. Nothing under
  `apps/desktop/src/updates/` changes.

## A-Gate (Grok 4.7 xhigh, read-only, 2026-12-09)
GO-with-fixes, no P0/P1. The updater P1 risk (above) was raised mid-audit and fixed before its verdict. Its three P2s
are folded:

- A real host with `?fake=` (desktop, `?host=`, hosted) mounts with no scene state when `scenes.ts` fails to load,
  instead of the fatal screen; the fake host still fails loudly.
- `did-finish-load` opens the gate on Linux only.
- The deferred shim sync reads `supervisor.state` when it runs (a service host may have replaced the one that was ready).
  The call site keeps `syncCliShimsOnce(state)`, which `cliShim.test.ts` pins.

GOAT 1 (`916b5ccc1b2`, per the auditor): `DesktopApp.ts:366` configures updates before the window, first check after a
15 s sleep; `DesktopCliShim.install` writes a launcher file without running binaries; Windows protocol clients register
in `DesktopClerk.ts:185-195` before ready. No post-paint deferral there; GOAT 2's shim sync is heavier (it runs
`version`), which is why it moves.

## C-Gate (Grok 4.7 xhigh, read-only, round 1 on `2b0f8b47c4`)
READY-with-P2s, no P0/P1; the A-Gate fixes verified. Folded:

- P2: the cap timer and a task already queued for the next macrotask were not tied to quit. `afterFirstPaint.cancel()`
  runs at the top of `will-quit` (the quit goes ahead): held and queued work and the cap timer are dropped.
- P3: an empty `?fake=` became a scene; it is "no scene" again, as before.

Kept: the readback tests slice a fixed window of `main.ts` (P3, brittle by design like `mainBootNoReload.test.ts`).
- Not touched (non-overlap): `apps/desktop/src/updates/`, `screen/`, `preview/`, `apps/web/src/host/demo*`.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_p4_coldstart_tail` | Part 4 cold-start tail lane | web scenes chunk, desktop post-paint gate | see PR |

## Verification Proofs
On the branch (observed, this Mac):

- Failing first (commit `3db793b6ea`, tests only, sources at base): `src/test/entryIsolation.test.ts` fails with
  `main.tsx -> scenes.ts`; `apps/desktop/src/mainPostPaint.test.ts` fails 4 of 4. (`app/afterFirstPaint.test.ts` fails
  only because the module did not exist yet; it is not counted as a fail-before proof.)
- `pnpm --filter @goat2/web build`: entry chunk `index-*.js` 10,122,357 -> 10,119,727 bytes (-2,630 B) against
  `3676f7f336`; after merging `origin/goat2` `3d6e7d8203` (#4794 demo presets touched `main.tsx` and
  `entryIsolation.ts`), 10,122,847 -> 10,120,212 bytes (-2,635 B, base built with the two files from `3d6e7d8203`).
  New chunk `scenes-*.js` 2,838 bytes. The large SB-05 cut (11,291,357 -> 10,003,035) is #4700's.
- Playwright on the merged head: `inspector`, `liveoutput`, `minimap` and #4794's `demo-presets` specs, 9 passed.
- `node --test 'src/**/*.test.ts'` in apps/desktop on the final head: 1264 tests, 1263 pass, 0 fail, 1 skipped.
- `pnpm --filter @goat2/web test`: on `00494c7308` 6189 pass, 1 skipped, 1 timeout (`timelineEmbeds.test.tsx`); on
  `2b0f8b47c4`, run while a reviewer and Playwright loaded the Mac, 6183 pass, 1 skipped, 7 failed in 4 files none of
  which this change reaches (`openVsxThemes`, `ShortcutsSettingsScreen`, `keybindingsHost`, `timelineEmbeds`: 4
  timeouts, 3 timing assertions). Those 4 files alone: 55/55 pass.
- `pnpm --filter @goat2/desktop typecheck`, `pnpm --filter @goat2/web typecheck`, `pnpm check:ratchets`: exit 0.
  `python3 scripts/v1-lift.py --check`: 0 problems. `node scripts/check-discipline.ts origin/goat2 HEAD`: 0 findings.
- Playwright (dev server) `e2e/inspector.spec.ts e2e/liveoutput.spec.ts e2e/minimap.spec.ts` (`?fake=v1-inspector`,
  `v1-live-output`, `v1-minimap`: scene UI state now loaded on demand): 4 passed.

NOT RUN: a packaged app start (ademark A1 before/after needs a release build on a clean machine); the Electron dev
app by hand; the rest of the Playwright e2e suite; Windows and Linux desktop runs; Rust (no Rust change).

## Open Gaps
- `V1ThreadDetailsPopover` and `V1CommandPalette` stay in the entry (P4-C open gap).
- An official ademark A1 pair needs a packaged release build on a clean machine.

