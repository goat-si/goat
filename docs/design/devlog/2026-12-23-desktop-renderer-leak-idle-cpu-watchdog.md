# Desktop renderer memory, idle CPU and watchdog cooldown

## Goal
Find and fix the causes of three defects seen on a production desktop build (5 h uptime, 3,347 threads, 16 linked
machines, one window, no open browser tabs), and prove each fix with a test that fails first and with measurements.

- **A.** The low-memory watchdog logs "next cooldown 300 s" and still forces a V8 GC every 30-60 s on a 17 MiB heap.
- **B.** The main window's renderer grows from 628 MB to 2,047 MB RSS in about 2 hours.
- **C.** The renderer uses 48-57% CPU and the GPU process 38% while nobody touches the app.

Base: origin/goat2 at b1ce71ef16.

## Method
- Four read-only audits (desktop main process, store and socket churn, memory retention, compositor work), each finding
  marked confirmed, likely or refuted.
- A production web bundle in real Chrome (headless, own profile) with the desktop endpoint and tray bridge injected, against
  the mesh-30 fake host with 3,347 cards on 16 machines. A proxy in front of it adds local running threads: a 200-item
  current turn each, streamed text five times a second, two finished items every 4 s, a run ending and one starting every
  5-10 s, and a card push every 100 ms. CPU is process time from the browser, not wall time.
- The load first moved lastActivityAt on every push. The host does that only when a run starts or finishes or a person
  writes (crates/goat2-thread-store/src/fold.rs record_activity), so those runs were discarded and repeated.

## Causes, ranked
Status "measured" means the profile or the counters show it. "Code" means the code path proves the mechanism and its share of
the production load is not known.

| # | Sev | Defect | Where | Mechanism | Status |
|---|---|---|---|---|---|
| 1 | P0 | B, C | apps/web/src/preview-sessions/useComputerUseSessions.ts:641 | An always-mounted hook watches every local running thread. When one run starts or ends it releases all watches and takes them again. Only five closed threads are kept, so most transcripts are sent again in full. | measured |
| 2 | P0 | C, B | useComputerUseSessions.ts:169, :290 | With a thread open, each streamed frame rebuilds every running transcript, uncached, once per mounted consumer. | measured |
| 3 | P0 | C, B | apps/web/src/browser/Goat2BrowserHost.tsx:331 | The browser host rebuilds every held transcript, uncached, on every store notification, to see whether a handoff ended. Found by the profile, missed by all four audits. | measured |
| 4 | P1 | A | apps/desktop/src/runtime/idleHeapReclaim.ts:189, mainSubsystemInstall.ts:572 | The watchdog calls the forced reclaim, which skips both the 300 s backoff and the 96 MiB minimum heap. | code, simulated |
| 5 | P1 | A | apps/desktop/src/runtime/lowMemoryWatchdog.ts:42 | Its own cooldown is a fixed 30 s, and a reclaim cannot lower the metrics that trigger it (main RSS, app working set), so it repeats for ever. | code |
| 6 | P1 | C | packages/goat2-client/src/hostStore.ts:467 | Every cards_caught_up stores a new empty machinesReplaying array. It is compared by identity, so every card watcher reads all cards on every push. | code, counted |
| 7 | P1 | C | inbox/InboxBridge.tsx:83, requests/inboxCountFeed.ts:70, desktop/trayMenuFeed.ts:353 | Three always-mounted readers scan all cards on every notification, streamed text included. | measured |
| 8 | P1 | C | components/sidebar/sidebarSpinner.ts:27 | The sidebar spinner timer ignores the motion rest and window blur. | measured |
| 9 | P1 | C | apps/web/src/motion/motionClock.ts:139 | A blurred but visible window rests only after 20 s without motion, and streamed text restarts that wait. | code |
| 10 | P1 | C | apps/web/src/face/useBotFace.ts:90 | The rail's bot face animates while idle or asleep and ignores the rest and blur. | code |
| 11 | P1 | B | packages/goat2-client/src/hostStore.ts:501, :579 | Loading older lines once turns the 1,500-line window off for that thread until it is reset. | code, simulated |
| 12 | P2 | C | desktop/trayMenuFeed.ts:370 | The tray follows the 8 most recently updated running threads, so with more than 8 running it swaps subscriptions. | code, simulated |
| 13 | P2 | C | packages/goat2-client/src/hostClient/snapshot.ts:299 | The local cache payload is built before its debounce, on every push, and steady traffic postpones the write for ever. | code, counted |
| 14 | P2 | C | apps/web/src/browser/remoteBrowserTabs.ts:155 | Walks every card whenever any held thread changes. | measured |
| 15 | P2 | C | apps/web/src/browser/hostedBrowserWebviewStyle.ts:69 | On macOS a hidden browser tab is parked off screen but stays paintable. | code |
| 16 | P2 | B | state/review.ts:104, timeline/hostItems.ts:24, chunkedCow.ts:317, threadSync.ts:294 and small maps | Kept per key without a count or byte limit. | code |

## Refuted
- Preload listeners, webContents listeners per navigation, periodic large bridge payloads, screenshots or recordings without
  tabs, powerSaveBlocker and disabled background throttling on the main window (desktop audit).
- Continuous whole-snapshot clones: none exists at idle. The serializer frame in the production sample also appears for the
  UI scheduler's own empty messages.
- Transcripts of every visited thread: closed threads are limited to five.

## Baseline
Chrome on a 16-core Mac shared with other work (load average 10-14 during the runs), one run each, before any change.

| Scenario (3,347 cards, 16 machines) | Renderer CPU | GPU process CPU | Draws/s | Notes |
|---|---|---|---|---|
| 20 background threads streaming, a remote thread open | 17.2% (15.5% while profiling) | 0.4% | 0.2 | 37 full replays and 16.6 MB of transcript in about 45 s |
| 12 running rows on screen, focused, streaming | 9.3% | 1.9% | 25.0 | |
| The same after 20 s without input | 9.5% | 1.9% | 25.2 | document at rest, spinner still drawing |
| The same, window blurred | 10.3% | 2.0% | 25.0 | |
| Blurred, streams stopped | 2.6% | 1.5% | 25.0 | 12.6 timers a second, all from the spinner |

| Memory, 20 threads streaming, a run turning over every 5 s, a thread switch every 5 s | Start | 5 min | After full GC |
|---|---|---|---|
| Renderer RSS | 454 MB | 679 MB (peak 740 MB) | 488 MB |
| V8 heap used | 69.4 MB | 176.5 MB | 83.4 MB |
| Thread subscriptions, of them full replays | | 767, 447 | |
| Transcript bytes received | | 208 MB | |

The reproduction reaches 17% renderer CPU, not the 48-57% of the production machine. The bot face is not in these runs (the
fixture shows no bot on the rail), and headless Chrome's GPU cost is not comparable with a visible Electron window.


Heap snapshots taken after a full GC, before and after 36 thread switches with 20 threads streaming, differ by about 10 MB:
compiled code is about 8 MB of it, strings of new threads 1.6 MB, and there is no detached DOM. In this load the growth is
replay garbage that the collector has not returned yet, not retained objects.

## Plan audit
Independent review of the plan, round 1: GO-WITH-FIXES, 5 blockers, all folded in. What changed:
- The watchdog's critical path keeps a pending request, so a person typing cannot starve it.
- The cache payload is built late only from a settled state, so a reset cannot overwrite a good cache with a partial one.
- A blurred window keeps its 20 s rest; it just can no longer be kept awake by streamed text.
- Lines loaded by scrolling back are released only after the reader left the thread at its live end.
- Dropped: eviction of board stores, terminals and project logos (they hold drafts or live state), the file-change output tail
  (a shared vector keeps it whole on purpose), and the voice panel (not mounted at idle).

## Fix 1: watchdog and reclaim (causes 4 and 5)
- The watchdog now uses reclaimUnderPressure, which keeps the 300 s backoff and the 96 MiB heap threshold. Only the explicit
  memory.reclaimNow request is still forced.
- While the same pressure lasts, triggers follow 30, 60, 120, 240 and then 300 s. A new critical reason or a quarter more
  memory acts at once. Pressure has to be gone for 300 s before the series starts over.
- Critical pressure runs a window's full reclaim within that window's cooldown. Typing holds it back for at most 60 s, and a
  request that has to wait stays pending. A warning clears the web cache only when at least 4 MiB can be given back.
- Failing first, with the new entry still pointing at the forced path: "GC gap 30 s" in the 300 s test and forced GCs on a
  17 MiB heap. After: 0 GCs in 30 simulated minutes at 17 MiB, and no gap under 300 s at 140 MiB.
- Desktop suite: 2,265 pass, 5 fail, 8 skipped. The 5 are in the updater and login shell suites. One expects Linux file names
  and fails on macOS without this change too. The other four wait on real processes: one also failed without this change, and
  all four pass when their files run alone.
