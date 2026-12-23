# Renderer memory diet, wave 2: cache flush before GC, browser views under pressure, private memory in the log

## Goal

- A full renderer reclaim collects what the page's own caches held, because the page drops them first.
- Under desktop memory pressure warm background browser tabs hibernate, and the normal limit is back once it is over.
- The watchdog log says how much private memory each process holds, next to resident and working-set sizes.

Not in scope: UI, thresholds of the watchdog, the reclaim gates in `idleMemoryReclaim.ts`, host crates.

## Baseline & Audit Evidence

Baseline `f3d262c8ad`, 2026-12-23. Everything below was read in the code at that commit.

- `apps/desktop/src/window/idleMemoryReclaimWindow.ts:143-169` runs `HeapProfiler.collectGarbage` and
  `Memory.purgeMemory` without telling the page. The page's pass (`apps/web/src/lib/idleMemoryReclaim.ts`) runs on its
  own events, and on the watchdog's event, which is published after the renderers' reclaim.
- `apps/desktop/src/runtime/lowMemoryWatchdog.ts` publishes only when a warning or critical trigger reclaims. It never
  says that pressure is over, so nothing driven by it could go back to normal.
- The page treats every watchdog event that is not critical as a warning.
- `apps/web/src/browser/browserMemoryPressure.ts` follows only the host status. `browserWarmLimits` already maps
  normal, elevated and critical to 3, 1 and 0 warm tabs.
- Electron 45.7.0 documents `MemoryInfo.privateBytes` of `app.getAppMetrics()` for Windows only (`electron.d.ts`).
  `process.getProcessMemoryInfo().private` exists on every platform, for the calling process only.

## Plan

1. **Flush before GC.** New probe operation `flush-caches` on the existing probe and sample channels. The preload runs the
   page's listener (`goat2Desktop.onMemoryFlushRequest`, trusted page only), waits for it and answers. Main asks right
   before it attaches the debugger and waits at most 250 ms, then collects anyway. No listener: the preload answers at
   once. The page runs its reclaim pass at once and answers after a few message tasks, so a terminal that the pass
   suspended has unmounted. The pass has the reason `memory-watchdog`, so speculative prewarms are dropped too.
2. **Watchdog level.** The watchdog remembers the level it last published. A higher level that does not reclaim (back-off)
   is published at once. A lower one is published after it lasted 30 s, so a value hovering at a threshold does not
   flap. A warning trigger after a critical one lowers the level at once. Level events have `reclaimed: false` and start
   no reclaim in main; the page still runs its own cheap pass for a raised level, and ignores `normal`.
   `memory.watchdogStatus` answers the published level (`normal` while the watchdog is off), and the latest check's
   level as `sampledSeverity`.
3. **Browser tabs.** `browserMemoryToneStore` takes the worse of the host status level and the watchdog level. A page that
   subscribes late asks `memory.watchdogStatus`, and an event that came first wins. It works without a host client.
4. **Private memory.** The watchdog reads `app.getAppMetrics()` once per check. At a trigger it also collects private bytes:
   Electron's own value on Windows, otherwise main's `process.getProcessMemoryInfo()` and a `private-bytes` probe answered
   by each trusted app window's preload. Those ids count down from -1 and the reclaim probes count up from 1, so they
   never settle each other. Only the log line waits for the readings, at most 500 ms; the next check may already
   reclaim. The log line and
   `memory.watchdogStatus` list every process with both sizes. A process without a private reading (GPU, utility and
   browser guests on macOS and Linux) is shown as unknown, and the total says how many processes it covers.

Files: `idleMemoryReclaimWindow.ts`, `preload.cts`, `mainSubsystemInstall.ts`, `lowMemoryWatchdog.ts` in `apps/desktop/src`,
`lib/idleMemoryReclaim.ts`, `browser/browserWarmSet.ts`, `browser/browserMemoryPressure.ts` and the bridge type in
`env.d.ts` in `apps/web/src`, with their tests.

How each conditional path is proved:

| Path | Test |
|---|---|
| Page answers the flush | debugger commands start only after the answer |
| Page never answers | GC runs at 250 ms, a late answer changes nothing |
| Window closes during the flush | no debugger attach |
| Page without a listener, failing listener, untrusted page | preload test |
| Recovery, hovering, back to critical inside the back-off | watchdog tests on a hand-driven clock |
| 3, 1, 0, 3 warm tabs; late subscriber; host and watchdog levels combined | store tests |
| Private reading missing, partial or never settling | watchdog log tests |

Checks: the focused tests, the `apps/desktop` and `apps/web` suites, both typechecks, `pnpm lint:oxlint`, `pnpm check:ratchets`.

## Decisions & Known Effects

- The reclaimer measures the time of the whole collection step, so the flush counts towards the cooldown (500 ms per
  ms). A flush takes a few milliseconds. One that runs into the 250 ms limit adds about two minutes, inside the 300 s
  cap: a page that does not answer is asked less often.
- The watchdog's thresholds can stay exceeded for as long as the app runs. Such a machine keeps one or no warm
  background tab for that long. The thresholds are unchanged here.
- Thread popouts are not asked for their private bytes on macOS and Linux; they show as unknown when they have their
  own process.

## Proof

Observed on Linux with Electron 45.7.0, a hidden sandboxed window, the built preload and the real reclaim modules. The
page holds one million small objects in a view that the reclaim pass suspends.

| | Order | Heap |
|---|---|---|
| baseline module | sample, GC | 44.8 -> 43.3 MiB |
| this change | sample, flush, pass, effect cleanup, answer (2 ms), GC | 50.0 -> 1.4 MiB |
| page that never answers | sample, flush, 250 ms, GC | collected, "cache flush unanswered" in the log |

The watchdog line in the same run: `workingSet=553 MiB, privateBytes=71 MiB (3 of 5 processes)`, with
`Browser 153/31`, `Tab 99/21`, `Tab 90/18`, and `GPU 131/?` and `Network Service 80/?` unknown.

NOT RUN: macOS and Windows. The private reading of main and the windows on macOS follows Electron's documentation.
NOT RUN: GPU surface sizes before and after a hibernated tab; the tests cover the limit the watchdog sets.

## Checks & Review

Observed at `6e5064b19e`; later commits change only this entry and one assertion in `lowMemoryWatchdog.test.ts`.

- Desktop suite: 2294 of 2310 pass, 8 skipped. The 8 that fail or are cancelled are in `compileCache`, `BrowserSession`,
  `stopComputerUse` and `updaterAsarFs` tests and fail the same way at the baseline on this machine (Node 22).
- Web unit suite, run at `b13407a7fa` (web sources unchanged since): 10379 of 10388 pass, 3 skipped. The 6 failures are in
  `developerSettings`, `ProofTimelineCard` and `liveVoiceV2` tests and are the same at the baseline.
- Chromium: `idleMemoryReclaim.browser.test.tsx` 5 of 5. Without the settle tasks its flush test fails.
- With the old sources in place, the new flush, preload and warm-limit tests fail.
- Both typechecks, `pnpm lint:oxlint`, `check:frontend`, `check:parity` and `check:ratchets` pass.
- Independent plan audit: two blockers, both folded into the plan (separate probe ids with a sender check; the status
  answers the published level). Code review: no P0 or P1 in either round, its two P2 findings fixed.

NOT RUN: CI. NOT RUN: the other Chromium tests.
