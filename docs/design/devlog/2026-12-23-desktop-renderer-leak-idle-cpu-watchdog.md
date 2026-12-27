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
| 15 | P2 | C | apps/web/src/browser/hostedBrowserWebviewStyle.ts:69 | On macOS a hidden browser tab is parked off screen but stays paintable. | refuted by measurement: 0 frames/s while parked (Fix 4) |
| 15a | P2 | C | apps/desktop/src/preview/TabLife.ts:655 | An agent's tab keeps its page unthrottled for its whole life, and Electron then draws it at the full rate even parked off screen. | measured |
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
- While the same pressure lasts, triggers follow 30, 60, 120, 240 and then 300 s. Pressure worse than anything
  the series saw acts at once: a new reason, a quarter more memory in use, or a fifth less memory left on the machine. Pressure has to be gone for 300 s before the series starts over.
- Critical pressure runs a window's full reclaim within that window's cooldown. Typing holds it back for at most 60 s, and a
  request that has to wait stays pending. A warning clears the web cache only when at least 4 MiB can be given back.
- Failing first, with the new entry still pointing at the forced path: "GC gap 30 s" in the 300 s test and forced GCs on a
  17 MiB heap. After: 0 GCs in 30 simulated minutes at 17 MiB, and no gap under 300 s at 140 MiB.
- Desktop suite: 2,265 pass, 5 fail, 8 skipped. The 5 are in the updater and login shell suites. One expects Linux file names
  and fails on macOS without this change too. The other four wait on real processes: one also failed without this change, and
  all four pass when their files run alone.

## Fix 2: idle CPU (causes 1, 2, 3, 6, 7, 12, 13 and 14)
- useComputerUseSessions watches and releases only the thread whose run started or ended. Before, one new run among 20 caused
  20 releases and 21 watches.
- Its projection depends on the lines, running items and checkpoint of a view, so streamed text leaves it alone, and the
  request lookup uses the cached derivation.
- browser/handoffCompletion.ts reads a thread again only when its log changed.
- An empty machinesReplaying list stays the same list. Ten pushes used to wake every card watcher ten times with "everything
  changed"; now each wake names the changed card. The notifier needs that name to recognise a thread born while watching.
- The bell, the inbox and the tray signature read all cards once per card map, or only the threads held here.
- The tray keeps a watched thread while it runs. Threads past its eight are covered by the emergency stop's watches.
- The local cache builds its payload when it writes, at most every 30 s for a steady feed. A payload is built only from a
  settled state, so a reset cannot replace a whole copy with a partial one. Quit, close and refusal are handled. A crash can
  lose up to 30 s of cached cards, which the host sends again.

Same load as the baseline (20 background threads streaming, a remote thread open), one run each:

| | Before | After |
|---|---|---|
| Renderer CPU | 17.2% | 5.9% |
| Main thread busy with script | 11.5% | 3.5% |
| Full transcript replays in about 45 s | 37 | 5 |
| Transcript bytes replayed | 16.6 MB | 2.1 MB |

What is left in the profile is spread out; the largest app function is 0.4% (comparing the sidebar's card maps on each push).
The sidebar passes named in the plan audit only stood out under the discarded load and are not changed.

## Fix 3: memory (causes 11 and 16)
- When the last timeline of a thread closes at its live end, hostStore.ts releaseOlderLines cuts the thread back to its live
  window, for the lines held now and for what streams next. A reader who left inside the history keeps the lines and the
  place. A thread still reading a page, a backfill or a folded turn is left alone. A thread that stays open after
  scrolling back keeps its lines until it is closed.
- Inline tool images are limited to 16 MiB of data URLs per client, diff lists to 32 and pull request details to 64. What is on
  screen is never dropped, and a dropped entry is read from the host again.
- The view for a thread link nobody holds lets go of its redirect handler, and the render it closed over, once answered.
- Left alone: board stores, terminals, project logos and turn checkpoints (drafts, live state or a few hundred bytes each), the
  file-change output (a shared vector keeps it whole on purpose), and a single very long running turn (kept whole on purpose).

## Fix 4: idle drawing (causes 8, 9, 10 and 15a)
- motion/motionRest.ts gives script-driven motion the state CSS already reads: awake, resting (20 s without input or a change on
  screen) and away (resting while another window has the focus).
- Idle and sleeping faces are still while the page rests. The spinner of a running row and a working face are activity signals:
  they go on in a focused window, as docs/MOTION.md has it, and stop once the window is away. The spinner now also follows the
  app's own Reduce motion setting, which it ignored.
- Streamed text no longer puts off the rest of an unfocused window. Input or the focus coming back wakes it.
- A browser tab inside the window takes the focus from the app's document. The document cannot tell that from another window, so
  a window whose active element is a browser tab counts as in use and keeps its old behaviour. NOT RUN: that case in a real
  focused Electron window (no window could take the focus on the build machine).
- An agent's tab is throttled once nobody has used it for 90 s, counted from its opening, the agent's last step or read, or a paired
  person's last input. Any of those, a page load, or a live view of the tab on another device puts it back
  to full speed. Agent input, an open dialog and a
  running capture put it off. Before, only an idle thread of this machine let the tab hibernate.

A page that draws on every frame, in the repository's Electron on macOS:

| Embedded page | Throttling on | Throttling off (an agent's tab) |
|---|---|---|
| On screen | 60 frames/s | 60 frames/s |
| Parked off screen, as the app does | 0 frames/s | 60 frames/s |
| Parked with opacity 0 | 0 frames/s | not measured |

## Before and after
Real Chrome, the production bundle of b1ce71ef16 against the one of 0aaa478e14, 3,347 cards on 16 machines. CPU rows are medians of
three alternating runs, the memory rows one 5-minute run each. The Mac was shared with other work (load average 7 to 18).

| Scenario | Measure | Before | After |
|---|---|---|---|
| 20 background threads streaming, a remote thread open | renderer CPU | 16.5% | 7.0% |
| | main thread in script | 11.2% | 4.1% |
| | full transcript replays, bytes | 22, 9.7 MB | 3, 1.3 MB |
| 12 running rows on screen, focused, streaming | renderer CPU, draws/s | 8.7%, 25-59 | 8.1%, 25-28 |
| The same, another window focused for 22 s | renderer CPU | 10.6% | 3.8% |
| | GPU process CPU, draws/s | 2.0%, 25 | 0.4%, 0 |
| The same, streams stopped | renderer CPU | 3.1% | 0.15% |
| | GPU process CPU, draws/s | 2.0%, 25 | 0.03%, 0 |
| Focused again, streams stopped | renderer CPU, draws/s | 3.0%, 25 | 3.1%, 25 |

| 5 minutes, 20 threads streaming, a run turning over and a thread switch every 5 s | Before | After |
|---|---|---|
| Renderer RSS, peak of the minute samples | 740 MB | 565 MB |
| Renderer RSS after full GC and 2 s | 488 MB | 455 MB |
| V8 heap after full GC | 83 MB | 85 MB |
| Thread subscriptions, of them full replays | 767, 447 | 62, 62 |
| Transcript bytes received | 208 MB | 26 MB |

What this does and does not show:
- The heap after a full GC did not shrink, and did not grow with the run either. The gain is garbage that is no longer made.
- A focused window with running rows keeps drawing its spinners 12.5 times a second, as docs/MOTION.md asks.
- The bot face is covered by its browser test only; this fixture shows none on the rail.
- NOT RUN: the packaged app on the machine of the report. The reproduction reached 17-20% renderer CPU before the change, not
  48-57%, and 740 MB, not 2,047 MB, so how much of the production load these causes explain is open until a build with
  them runs there for some hours.

## Independent review of the diff
Round 1 at 4dcae347fc: BLOCK, one P1. The reviewer reproduced the P1, the P2s and the partial cache; the rest was found by
reading. Everything but the last point is fixed, with a test that fails without the fix:
- P1: the agent tab throttle heard steps only. Reads (observe, evaluate, waits, logs) and a paired person's input neither put it off
  nor lifted it, so a page could stall under an agent that was reading it.
- P2: a tab that was only opened, or whose page process was replaced while throttled, was never throttled.
- P2: the watchdog's back-off started over each time a second metric came back over its threshold. A series now keeps the worst it saw.
- P2: one thread view that failed to open stopped the periodic cache write.
- P3: a thread catching up during a card reset stored a partial cache, falling available memory did not count as worse pressure, and
  a throwing payload build stopped later lazy saves.
- Open (P3): a reader who leaves while an older page is still loading keeps the loaded lines until the thread is opened and closed again.
- Round 2 at 8e4eb7e9e5: PASS, 0 P0, 0 P1. Its reproductions of the P1 and P2s now show the fixed behaviour. Only this devlog changed after it.
- After round 2, found by the web unit suite once goat2 was merged in: the P3 fix for partial caches skipped every direct save until the
  first card sync, so a cold start that ended early lost its projects and transcripts. Now only a reset holds saves back, until
  the next catch-up. A client test covers the cold start. With several machines resetting at once, the first one's catch-up ends
  the hold, so a copy can miss another machine's cards until the next save (P3). Closed 2026-12-27, see
  [memory sweep, wave 3](./2026-12-27-mem-sweep-w3-web-desktop.md).
- Round 3 at 53aca6af75, with goat2 merged in: PASS, 0 P0, 0 P1. Only this devlog changed after it.
- P3: every page load counts as use, so a parked page that reloads itself more often than every 90 s is never throttled. Closed 2026-12-27, see
  [memory sweep, wave 3](./2026-12-27-mem-sweep-w3-web-desktop.md).

## Checks on the reviewed code
- Client 3,378 tests, web unit 10,098 tests, typecheck of web, desktop and client, ratchets, frontend layers, lint, entry bundle, parity
  and discipline: pass. The web unit suite had run at 4dcae347fc only, on the wrong ground that no web source changed after it: its
  tests run the client package, and two of them failed on the review fix described above. 
- On the merged tree at 53aca6af75: client 3,725 and web unit 10,294 pass, with typecheck, ratchets, lint, entry bundle, parity and
  discipline. Desktop: 2,279 pass, 1 fail (the Linux file name expectation), 8 skipped. Web browser: 1,352 pass, 2 fail. The counts
  below are from before the merge.
- Web browser suite, 1,335 tests, two full runs on a busy machine (load average up to 49): 2 and then 6 failures, no test in both. All
  eight files pass three times out of three on their own.
- Desktop suite: 2,274 pass, 2 fail, 8 skipped. One failure expects Linux file names and fails on macOS without this change. The other
  has a 3 s limit in a real browser and passes three times out of three on its own.
- NOT RUN: Rust tests (no Rust change), the packaged app, Windows and Linux.

## Bundle ceiling
After the merge of goat2 at a6f83724d8 the first frame of "bots with a worker panel" is 2,599,940 B gzip, 940 B over its ceiling of
2,599,000 B. goat2 alone is at 2,598,410 B, 590 B below it; this change adds about 1.5 KB there (the lazy cache write, the reset and
rest rules, the bounded maps). All of it sits in modules the first frame imports, so none of it can load later. The ceiling of that one start state
goes up by 2,000 B (0.08%) to 2,601,000 B. The other ceilings stay.
