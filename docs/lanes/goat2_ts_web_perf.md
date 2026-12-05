# Lane goat2_ts_web_perf (Q5): the web app at the owner's load

Owner request 2026-12-05: a general performance pass on apps/web as the owner uses it (150+ threads in the sidebar with many
running, long threads with thousands of timeline items, many inbound remote reports a minute, Settings and Fleet), plus the
desktop renderer's idle CPU. TS only. Lane Q2 (goat2_ts_p3_many_agents_perf, cc-04) owns the 30-subagents case; split agreed
2026-12-05: Q5 takes the sidebar rows and the per-frame card subscribers and the long-thread timeline, Q2 keeps
threadScopedCards.ts, apps/web/src/agents, seam/goat2/agents. Earlier passes this lane builds on:
goat2_perf_renderer (root cards subscription, folded launches, Button will-change), goat2_perf_timeline_layout (streaming
`:has()` restyle), goat2_perf_workers (streaming long tasks, 10-minute heap).

## How it is measured

- `apps/web/src/host/demoOwnerLoad.ts`: the owner's load on top of the demo world. 150 local thread cards (24 running), 36
  cards relayed from 3 other machines (12 running), and a long thread of 1,000 turns (3,000 timeline items: question,
  command, answer) with a checkpoint every 10 turns as the host writes them, so a fresh open replays only its tail.
- `apps/web/src/v1/seam/goat2/perf/ownerLoad.performance.browser.test.tsx` (vitest browser-perf project, headless Chromium):
  mounts the real `App` on that world with the long thread open, then measures, each step until React is quiet:
  first render and a remount; a card change of a running local thread and of a relayed one; 60 relayed card changes in
  6 s; paging the long thread back to 2,000 items (500 lines a page); appending turns there; scrolling it up 240 frames;
  opening Settings and Fleet and card changes while they are open. Commits and renders per component come from the
  DevTools-style commit hook (`test/reactRenderCounter.ts`); main-thread milliseconds (task, script, style, layout) from
  Chromium's Performance domain (`perf/ownerLoadProbe.ts`); where the time goes from a CDP CPU profile
  (`perf/mainThreadProbe.ts` `startProfile`, which now also names the nearest app caller of a matched dependency).
- Each card-change number has an idle calibration next to it (the same window with nothing changing: 4-5 ms on the threads
  screen, the running spinners).

Run (production React, as the app ships; the numbers below):
`cd apps/web && NODE_ENV=production pnpm exec vitest run --mode production --project browser-perf --silent=false src/v1/seam/goat2/perf/ownerLoad.performance.browser.test.tsx`.
CI runs the same file in React's dev build (`--project browser-perf`); the budgets in it hold in both. Host: cc-08 (Linux,
4 cores), Chromium headless shell 159.

## Baseline (goat2 cf70b53da, production React)

| Step | Result |
|---|---|
| First render, 186 cards, long thread open | timeline painted 0.9-1.3 s, settled 1.6-2.1 s; 35 commits, 8,598 renders, 690 ms main thread; 3,500 of the renders are closed Tooltip parts (TooltipTrigger 1,140, Tooltip 570, TooltipPopup 412 ...). Includes the dev server compiling lazy chunks |
| Remount on the same client (code loaded, cards held) | painted 397 ms, 8,335 renders, 345 ms main thread |
| Running local card change (sidebar) | 1.2 commits, 51 renders, ~32 ms window (idle 4.6) |
| Relayed card change | 4 commits, 87 renders, ~51 ms window: after the list commit one SidebarThreadRow state flips false/true (2 commits) |
| 60 relayed card changes in 6 s | 117 commits, 1,857 renders, 527 ms (8.8 ms per change) |
| Page the long thread back, 11 pages to 2,000 items | 987 ms main thread, 926-1,129 renders a page, a page dearer as the thread grows |
| Append a turn (4 lines) at 2,000 items | 118 ms, 9.4 commits, 1,171 renders; with only the tail loaded 52 ms |
| Scroll the long thread up, 240 frames | frame p50 58 ms, p95 108 ms, 112 long tasks; style 2.4 s, script 2.4 s |
| Settings open / card change there | 654-938 renders, 77-121 ms / 9 renders, 2.7 ms |
| Fleet open / card change there / idle | 1,004 renders, 117 ms / 1 render / 12 ms per 450 ms window with no renders |

## Verdicts

| # | Item | Verdict | Before → after (same test, production) |
|---|---|---|---|
| 1 | Long thread: every new log line decodes every loaded item again with v1's Schema | FIXED (slice 1, LANDED da0193739ad) | Schema time over 5 appended turns at 2,000 items 186 → 5 ms (dev build 211 → 16, the budget is 30); append 118 → 69-78 ms a turn; page-back to 2,000 items 987 → 827-863 ms |
| 2 | Sidebar re-renders a running thread's row on every routine card frame (local or relayed) | FIXED (slice 2, LANDED 6f818aa5b28; unread on the live card: slice 3a 81b1f4657cc) | owner load, 8 routine frames (5 local, 3 relayed): 67 renders, 40 of them rows, 36 ms → 1 render (the effect-only WorkspaceCardSync), 0 rows, 7 ms (idle window 4-5 ms). Q2's swarm (subagentsScale, 151 card frames of a launch family): sidebar group closed 4,227 → 921 renders (React 374 → 95 ms), open 15,137 → 1,259 (1,100 → 141 ms), thread view 3,574 → 1,839 |
| 3 | mesh-30: the sidebar rebuilds from all 10,000 cards on each card publish (coordinator 2026-12-05) | PARTLY FIXED (slice 3b LANDED 3dc13308c04; slice 3a 81b1f4657cc: the `ownRank` clock skip) | harness, 10,000 relayed cards, 5 s at 500 changes a second (production React): time in long tasks 5,388 → 2,903 ms, tasks over 100 ms 26 → 1, longest 479 → 132 ms; the page keeps up (78 → 201 commits for the same changes). Real mesh-30 (two runs each side, cc-08): focus-phase long tasks 49-52 → 36-37, other phases within run-to-run noise, budgets still fail (table in slice 3). Remaining: many other whole-map scans per publish (below) |
| 4 | Memory over 30 minutes of streaming at the owner's load | MEASURED, bounded, not changed | `ownerMemory.performance.browser.test.tsx`, 30 min: 233 answers (1.09 MB streamed), 6,335 routine card frames, 3,614 relayed reports. Post-GC heap 71 MB at start, 88.5 after 1 min, 126 MB at 30 min; growth flattens (minutes 21-30: +0.6 MB/min; workers lane measured the same cause: the thread log and the markdown cache, capped at 500,000 characters). DOM steady at ~13,000 elements, listeners ~1,850 |
| 5 | Renderer CPU with no work running | MEASURED, fine, not changed | Desktop (`scripts/desktop-idle-cpu.ts`: Electron under Xvfb, real goat2-host on a scratch data dir, window on `goat2-dev://app/` "GOAT 2", 60 s after 30 s warm-up): renderer 0.28 %, Electron main 0.32 %, GPU 0 %, app total 0.60 % of one core; host 0.53 %. Web app at the owner's load with nothing running (`ownerIdle.performance.browser.test.tsx`, 186 cards, a settled thread open, 60 s, production): script 8 ms in the minute, 0 timer callbacks and 0 animation frames a second; task time 1.7 %, which is the CPU profiler's own sampling and GC (no app function above 1 ms). macOS NOT RUN |
| 6 | Fleet page idle CPU (12 ms per 450 ms window, no renders) | MEASURED, GOAT 1 parity, not changed | the graph's flow animations (lifted v1 `FleetGraph.tsx`; v1 `apps/web/src/components/fleet/FleetGraph.tsx:258-264,558,755` @ 916b5ccc1b2), paused while the window is hidden |

## Slice 1: decode cache (projectThread.ts)

`V1ThreadTimeline` projects the thread's lines once per new line (`projectGoat2Lines`), and the projection ended by decoding
every visible item with v1's `OrchestrationV2ProjectedTurnItem` schema (`decodeInto`). With 2,000 items loaded that was
2,000 Effect Schema decodes per log line; the CPU profile of 5 appended turns put 240 ms (production) under
`decodeInto`. Now each timeline keeps a decode cache by item key: an item whose encoded form is structurally the same as
last time (plain wire JSON compare) reuses its decoded value, with its new position when older lines were prepended; only
new or changed items are decoded. Items no longer projected leave the cache. A reused item keeps its object identity.
GOAT 1 decodes an item once, when its event arrives; this restores that cost.

Red-first: `projectThread.test.ts` "decode cache" (an appended line keeps every unchanged decoded object and projects as
without the cache; an answered ask is decoded again; prepended pages move positions) fails on cf70b53da (no cache), and the
browser-perf budget (Schema self time over 5 appended turns < 30 ms) measured 211 ms there in the dev build and 16 ms after.

Light check P2s (fixed in slice 2): the cache prunes every key the projection did not produce (also after a failed decode
or a duplicate key), and a failed decode drops its entry. Not changed: a cached encoded item keeps references to nested
objects of its log line; log lines are never mutated in place (the store replaces them, `apply` in host/store.ts), so a
nested in-place change cannot happen.

## Slice 2: quiet sidebar cards (threads/quietCards.ts)

GOAT 1's sidebar reads quiet thread shells (`apps/web/src/components/Sidebar.tsx:918` `useQuietThreadShells`;
`packages/client-runtime/src/state/threadShell.ts:117-142` `sameApartFromStreaming`, `:302-313` @ 916b5ccc1b2): while a run is
active, a shell change that only moves its timestamps, item counts and latest message keeps the previous shell, except the
zero crossing. GOAT 2 has the same fields on the card: `updatedAt`, `appliedSeq`, `cardSeq`, `latestAnswerExcerpt` (its
zero crossing marks the thread answered, cardShell.ts). `ThreadSidebarCards` now selects the cards with `quietCardsEqual`:
when every card is unchanged or a running card changed only those fields (compared structurally: a frame decodes every
card afresh), the sidebar keeps the cards it has. Any other change, a run ending, or a card added or removed hands it the
current map. As in GOAT 1, a running row's time and excerpt are as of its last kept change; click handlers read the store.

Red-first (production React, `ownerLoad.performance.browser.test.tsx`, frames decoded as over the WebSocket with Q2's
`wireFrames`): "a running thread's routine card frame re-renders no sidebar row" had 40 row renders on da0193739ad, 0 after;
"a running thread's real change still shows in its row at once" (a rename, local and relayed) passes before and after.
`quietCards.test.ts` pins the rule's cases.

## Slice 3: incremental sidebar partition (mesh-30)

Split after the light check's round 2 (P1: shells deltas kept every earlier 10,000-card snapshot alive through the shells
WeakMap cache). Slice 3a (this landing): the `ownRank` clock skip, unread decided on the live card, and the measurement
tools (`ownerIdle`, `ownerMemory`, `scripts/desktop-idle-cpu.ts`). Slice 3b (LANDED 3dc13308c04, light check APPROVE 0a6170106): the incremental
shells and partition below, with deltas naming the previous data by a generation number instead of a reference.

At 10,000 cards every card publish rebuilt the sidebar from all of them: every shell (`deriveSidebarShells`), a 10,000-line
partition signature, the launch fold, the subagent index and every section's sort (`deriveSidebarPartition`), with
`ownRank` reading the clock for every row. Now:

- `deriveSidebarShells` compares the new cards map with the last one by card identity. When only plain cards changed in
  place (no launcher, launched thread, parent, subagent owner or side-chat link, the same keys and machines), it rebuilds
  those shells and keeps every other shell, key and index (`shellsDelta`); anything else is the full build.
- `deriveSidebarPartition` takes such a delta through `partitionDelta`: when the changed rows' signature lines are the
  same (a running row's streaming fields) it only swaps their shells into the rows; otherwise it places only the changed
  rows again (`placeRoot`, shared with the full pass, holds and releases included) and rebuilds only the sections they
  left or joined, in root order with the same GOAT 1 sorts, so rows come out exactly as a full pass orders them. The
  launch fold, dot states (`ownLaunchState`, shared with the fold) and subagent index stay.
- `ownRank` reads the clock only for a thread with a snooze (`resolveCardWokeAt` is null without one).
- Light check P2 on 4be333cdd: the sidebar decides unread on the live card (`listCardsOf` `live`), so reading a running
  thread clears its unread mark at once while the row keeps its quiet card.

Checks: `sidebarPartitionCache.test.ts` applies 80 random rounds of changes (status, answer, pin, snooze, settled
override, unread, times, title) to a world with launch families, subagents, side chats, the owner load and 600 relayed cards
and compares every round with a full pass over the same cards (rows, order, shells, ranks, sections, dot states, holds,
releases, wake time), both sort orders; a launch link, an added and a removed card take the full pass. The existing
`sidebarPrioritySort.test.tsx` (no re-sort while a running row streams) holds. `quietCards.test.ts` has the unread case
(read before the fix: unread).

Real mesh-30 (`scripts/mesh-30.sh`, fake 30-machine host, production build, cc-08, two runs each):

| gate (budget) | before slice 3 (goat2 + slices 1-2) | after slice 3 |
|---|---|---|
| long tasks in return / focus / drop / overflow / epoch (0) | 32 / 52 / 50 / 37 / 63; 31 / 49 / 53 / 39 / 61 | 29 / 36 / 49 / 37 / 55; 29 / 37 / 55 / 36 / 64 |
| first interaction return / focus (16 ms) | 73.2 / 89.2; 101.8 / 0.4 ms | 87.7 / 32.0; 130.2 / 32.2 ms |
| reset render (50 ms) | 3,385; 3,804 ms | 3,399; 4,176 ms |
| hidden CPU (5 %) | 4.71; 8.67 % | 6.50; 7.09 % |

Hidden CPU and first interaction vary that much between runs of the same code (the coordinator's run before slices 1-2:
9.90 %). The clear change is the focus phase (card churn with the window shown).

## Open (measured, next slices)

- Timeline rows still re-render on every log line through row contexts (lifted v1 MessagesTimeline): ~900 renders per
  appended turn even with only the tail loaded; remaining per-line work: `useTallEnoughToFold` measure, LegendList
  measure, `deriveMessagesTimelineRows`, `latestCompletedItems` (a `JSON.stringify` key per item).
- Scrolling the long thread: style recalculation is half the time.
- mesh-30, after slice 3 (CPU profile of 5 s of churn, production): the cost is spread over whole-map scans that run on
  every card publish outside the partition: `sortProjectSnapshots` (sidebar project groups), the palette's
  `useSortedProjectGroups` (lifted v1, `DraftHeroHeadline` on the empty threads screen), `pendingRemoteReads`
  (`useRemoteReadSync`), `remoteRepositoryFolderOf` / `remoteCardMatch`, `activeRunThreadIds` and `hasActiveDesktopControl`
  (`useComputerUseSessions`), `listCardsOf`, the store's `writeCard`, 1-2 ms each per publish at 10,000 cards. Each needs
  the same per-card incremental treatment; the 10,000-card reset render (one full build) needs the first render cheaper
  (8,600 renders of which 3,500 are closed lifted v1 tooltips).

Lane closed 2026-12-05 (owner wind-down). The open items above are queued as Q21.

## Q21 measurement roadmap

Use the same production React build mode, fixtures, viewport and phase boundaries on both sides of each change. Run the owner-load, mesh-scale profile and real mesh-30 sequentially on lidge. Compare cold and warm owner mounts, tooltip component counts, and scroll frame p50/p95. On mesh, rank the costs of repeated card publications and epoch reset separately using the CPU profiles. Record the real return/focus interaction latencies, long-task counts by phase and reset time. Profile samples, render counts and elapsed times answer different questions and retain their own units.

Take one measured cause per slice. Check a changed card against a fresh rebuild across inserts, replacements, removals, resets and missed generations. Check that any delta metadata permits older snapshots to be collected. For UI changes exercise the interaction in Chromium and compare the same workload before and after. Run a Terra xhigh light review and land verified slices individually. Re-sort the remaining work after each measurement.

### Q21 baseline on lidge, d80f1702c14

The production owner-load run passed all 14 cases. At 186 cards, the first mount painted the timeline in 333 ms, settled in 853 ms and rendered 7,729 components. The counter recorded 1,006 TooltipTrigger, 503 Tooltip, 503 TooltipRoot, 378 TooltipPopup and 378 TooltipPortal renders. Warm remount painted in 156 ms with 8,035 renders. Over 240 scroll frames, p50 was 17 ms, p95 was 19 ms and the longest was 43 ms, with zero long tasks. Q5's 58 ms scroll median was on cc-08.

The production mesh-scale browser run passed all three cases. During 2,504 changes in five seconds it recorded 302 commits, 4,529 ms of main-thread work and two long tasks (118 ms total, 68 ms maximum). Reset caught up in 255 ms and settled in 556 ms. CPU sampling of churn attributed 213 ms to callers in the project picker's useSortedProjectGroups and 196 ms to sidebar project sorting. Other self-time samples included writeCard (181 ms), threadKey (179 ms), listCardsOf (157 ms), useThreadShells (144 ms), pendingRemoteReads (142 ms) and a computer-use session selector (128 ms). Caller and self-time samples overlap. The closed draft picker consumes thread activity even while its sorted menu is invisible, so it is the first slice. Sidebar group sorting follows subject to a fresh profile.

### Q21 slice 1 — closed draft project picker

The draft hero now requests thread shells for activity sorting when its project picker opens. The closed control still reads projects for its label and available actions. The palette keeps its existing subscription. On opening, the picker reads current activity before it captures its display order. The focused tests exercise opening, closing, reversed order on reopening, and card-map enumeration (one when enabled, zero when disabled). Terra xhigh approved ab1533eab0. The mesh spec now puts its temporary Chromium profile inside the run directory chosen by the caller.

| Production measurement on lidge | d80f1702c14 | Slice 1 |
|---|---:|---:|
| Mesh-scale churn, card changes / commits | 2,504 / 302 | 2,500 / 323 |
| Churn main-thread time | 4,529 ms | 4,703 ms |
| Mesh-scale reset caught up / settled | 255 / 556 ms | 198 / 499 ms |
| Real mesh long tasks, return / focus / drop / overflow / epoch | 3 / 4 / 13 / 9 / 27 | 2 / 1 / 4 / 2 / 18 |
| Real mesh first interaction, return / focus | 57.1 / 21.6 ms | 4.8 / 1.2 ms |
| Real mesh reset, delivery + apply/paint | 1,748.8 + 106.8 = 1,855.6 ms | 1,349.0 + 142.7 = 1,491.7 ms |
| Hidden CPU | 7.49% | 9.22% |

One run per side. Churn main-thread time rose as the browser processed more commits. Both real runs completed all phases and failed the aggregate budget. The initial mesh-30 attempt could not launch full Chromium on lidge. Both real results above use the same lane-local Playwright Chromium 1255 and system setuid sandbox helper. The real baseline was replayed after the slice measurement with both production files restored to d80f1702c14.

### Q21 slice 2 — remote project membership

Slice 1 landed as `c2ead3cc0e1`. The header and list now share the same project objects and weak per-card matches while the project feed and grouping settings stay the same. A sort or a filtered view can reorder those groups without resolving each remote card's repository again. Project replacement, grouping mode and grouping overrides invalidate the matches.

With the same two existing cards, replacing one card and reading sorted and filtered views looked up the unchanged card **5 → 1** times and the replacement **2 → 1** times. Across 100 seeded card/project/settings changes, group order and remote matches equaled a fresh build. Forced GC collected the first 25 superseded maps and cards in a sequence of 30. Terra xhigh approved fd8c7915bd.

| Production mesh-scale, consecutive runs on lidge | c2ead3cc0e | fd8c7915bd |
|---|---:|---:|
| Card changes / commits during five seconds of churn | 2,507 / 222 | 2,508 / 387 |
| Remote repository folder self time (CDP samples) | 191 ms | 1 ms |
| Whole project timestamp sort self time | 210 ms | 209 ms |
| Main-thread time | 4,615 ms | 4,797 ms |
| Long tasks / time in long tasks | 36 / 2,795 ms | 1 / 52 ms |

The pair printed the full CPU ranking to measure the folder function below the top-12 cutoff. Absolute long-task counts varied under concurrent machine load. In the independent first pair, the same scenario had 12 → 46 long tasks and 314 → 146 commits. Both comparisons measured 2,500 or more changes per run.

The real mesh gate after this slice still missed every visible long-task budget (return/focus/drop/overflow/epoch: 1/1/2/2/11) and first interaction (31.4/21.2 ms). Of the 1,465 ms reset, 1,253 ms elapsed between the client's reset and caught-up events and 212 ms from caught-up to paint. During that first interval the sidebar committed 12 partial lists, the largest with 9,906 cards. Its 38 store notifications took 203 ms in total and 565 ms of the interval fell inside long tasks. Those durations overlap.

### Slice 2 commit attribution — three runs per revision

Production Q5 mesh-scale on lidge, first the five-second wall-clock workload, then a diagnostic with exactly 100 publications of 25 seeded changes. Each series ran parent/tip/tip/parent/parent/tip sequentially. Counters recorded nonempty host card publications, store notifications, sidebar layout-effect commits and the components that initiated work in each React commit. The matcher stores weak references as keys and has no subscription API. Slice 2 landed as `1510b5b50c8`.

| Wall-clock scenario, median (min–max) | c2ead3cc0e1 | 1510b5b50c8 |
|---|---:|---:|
| Churn main-thread ms | 4,793 (4,736–4,924) | 4,750 (4,638–4,751) |
| Churn React commits | 332 (286–377) | 385 (209–393) |
| Churn host card publications | 145 (118–169) | 168 (86–172) |
| Churn sidebar commits | 45 (44–46) | 45 (43–45) |
| Reset main-thread ms | 198 (188–333) | 219 (185–230) |
| Reset React commits | 12 (12–12) | 12 (12–12) |

The two runs at the commit medians show exactly where the extra 53 commits appeared. Commits with ThreadMode and WorkspaceCardSync as origins rose from 142 to 167 (+25). Commits with no component render identified by the DevTools counter rose from 97 to 125 (+28). Two list-layout origins each fell by one, and ThreadSidebarList alone rose by two. The sidebar itself committed 46 → 45 times. The empty-origin count identifies a React root commit with no counted component origin; it does not identify the scheduling hook.

Q5's generator runs on the renderer event loop. At each timer callback it sends the changes owed since the start, so a late callback sends one larger batch. In the two median observations the store published 145 → 168 batches. Holding delivery to exactly 100 batches removed the commit increase: median churn commits were 284 → 276, main-thread time 3,327 → 3,514 ms, sidebar commits 40 → 40, and component renders 14,484 → 14,478. Both revisions rendered ThreadMode and WorkspaceCardSync in all 100 publications. This reproduced an unnecessary render of the empty new-thread draft on each publication. The reset replay had one publication, one sidebar commit and 12 React commits on both revisions.

Subsequent slices compare the medians of three wall-clock churn and reset runs per revision. Both total main-thread time and React commits must remain within observed run-to-run variation or improve. A controlled-batch diagnostic can explain a difference; it does not replace the wall-clock comparison.

### Q21 slice 3 — new-thread draft renders

A draft with no selected thread now reads a stable empty card map for thread relationships. The sidebar still subscribes to its rows and the workspace still synchronizes read state. A pending thread ID keeps the full selection, including during a remote machine's reset.

The focused production Chromium case rendered ThreadMode and ThreadColumn once each on an unrelated context-usage update before the change and zero times each after. The row updated and clicking it opened its timeline. The remote-reset board fixture previously selected the local twin and failed on both the parent and changed revisions. It now selects the relayed row and tags the fake host's replies with the subscribing machine. Draft history, project selection and remote reset/replay all passed in Chromium. Terra xhigh approved 0cb09470b9.

| Production mesh-scale, three-run median (min–max) | 1510b5b50c8 | 0cb09470b9 |
|---|---:|---:|
| Churn main-thread ms | 4,827 (4,796–4,834) | 4,748 (4,740–4,777) |
| Churn React commits | 273 (206–360) | 228 (201–238) |
| Churn component renders | 15,989 | 4,032 |
| Churn host publications / sidebar commits | 113 / 45 | 133 / 46 |
| Reset main-thread ms | 319 (276–344) | 273 (249–376) |
| Reset React commits | 12 (12–12) | 12 (12–12) |

All three post-change churn runs had zero commits with ThreadMode as an origin and zero commits with no counted component origin. The independent sidebar subscription and WorkspaceCardSync updated together on the card batches.

Slice 3 landed as `7fcedc3c2a2`. To isolate the reset delivery cost, an otherwise empty Chromium 1255 page subscribed to the same 30-machine fake host using a stale epoch. It timed the first reset message through the caught-up message. All six runs received exactly 10,000 individual card messages, about 7.1 million text characters. Reading only the leading message kind took 292, 354 and 348 ms (median 348). Parsing the full JSON and counting cards took 375, 340 and 391 ms (median 375). The page ran no GOAT store, selectors or React tree. On this host, the existing 50 ms end-to-end budget was already exceeded at the browser's message-delivery step. The separate 1,253 ms interval measured with the app still leaves substantial TS work to reduce.

### Q21 slice 4 — incremental visible-list projection

HostClient now associates a published card map with its changed store keys and its predecessor's revision token. The token carries no reference to a card map. Structural changes and private in-place updates invalidate the delta. The sidebar re-evaluates the changed rows when its previous map is the direct predecessor and its read/visibility inputs still agree. The first changed visible row copies the previous output record; subsequent rows update that copy. Missed publications, uncertain row ordering, lineage changes and differing quiet/live maps use the full projection. Store notification timing and the card wire format stay the same.

A behavioral probe on 7fcedc3c2a2 changed card A's title and observed two reads each of A and unchanged B in the full projection. The successor projection read only A and retained B's identity. The implementation child's original red was a missing helper; the behavioral red was separately reproduced on the parent. Tests compared ordered entries against full rebuilds for 1,000 seeded steps, checked a running coding ancestor's effect on an unchanged child, exercised remote/local key collisions and checked collection of 25 superseded raw and projected maps. The independent Terra review approved 787ece6f46.

| Production mesh-scale, three-run median (min–max) | 7fcedc3c2a2 | 787ece6f46 |
|---|---:|---:|
| Churn main-thread ms | 4,736 (4,320–4,795) | 4,773 (4,719–4,797) |
| Churn React commits | 205 (151–259) | 209 (198–295) |
| Reset main-thread ms | 246 (201–407) | 309 (210–335) |
| Reset React commits | 12 (12–12) | 12 (12–12) |

The wall-clock medians rose by 37 ms and four commits in churn and by 63 ms in reset. All four resulting medians fall inside the observed baseline ranges.

A second three-run series held delivery at 100 publications of 25 changes. Median churn main-thread time was 4,677 → 3,150 ms and React commits were 226 → 207. Median reset time was 282 → 283 ms with 12 commits on both revisions. The wall-clock run remains the aggregate acceptance gate; the fixed-batch run measures a comparable amount of application work.

Counting listCardOf calls in a separate fixed-batch replay showed 1,001,800 → 2,497 visits for the same 2,497 changed keys across 100 publications.

The 240-frame long-thread trace at the reviewed revision found 773 ms of the 988 ms of layout under the initial height measurement in useTallEnoughToFold. With tracing and sampling enabled, scroll p50 was 38 ms and p95 62 ms. For the next slice, compare traced measurements only with the same traced scenario and compare untraced scroll separately.

### Q21 scroll experiment — initial fold measurement

Slice 4 landed as `91612e63461`. Candidate `9bbb92b5ff2` deferred the initial height read in useTallEnoughToFold to the shared ResizeObserver. In three untraced runs per revision, frame p50/p95 stayed at 17/19 ms. Median scroll main-thread time was 3,315 → 3,269 ms. The two compared traces moved forced layout from useTallEnoughToFold (773 ms of 988 ms on the parent) to LegendList's container measurement (948 ms of 1,209 ms on the candidate). Both revisions scrolled to the same offset and total height. Aggregate three-run medians were 4,787 → 4,704 ms and 302 → 297 commits for churn, and 203 → 195 ms and 12 → 12 commits for reset.

The light review identified a first-paint risk during nested ResizeObserver delivery. A Chromium probe mounted a tall message in a shallower root from a deep target's resize callback, then inspected the fold state at the next animation frame. The parent showed the fold on the first painted frame; the candidate left it expanded until the subsequent observer delivery. The candidate was reverted before publication.

### Q21 slice 6 — unopened sidebar popup trees

At the 186-card first mount, 206 of 378 TooltipPopup renders belonged to sidebar rows. These included 170 nested status/action popups and 36 rich detail popups. Each row now mounts its popup contents on first open and keeps them available for closing transitions and subsequent opens. Each trigger retains its independent Base UI root, delay, disabled condition, placement and handlers.

Production counters found zero sidebar-row popup renders at both first mount and remount after the change. Total TooltipPopup renders fell from 378 to 172 on first mount and 403 to 197 on remount. The initial 503 TooltipRoot renders stayed constant. Chromium exercised first open by keyboard, title hover, Escape, nested settlement hover/focus/reopen and the action itself. The trigger kept its accessible name and focus. A separate probe saw the same ARIA association attributes on the base and changed builds. Slim/search JSX and disabled expressions received static review; detached-window, drag and rename interactions were not independently exercised. Terra reviewed bbd87b465c; f226ba0139 strengthened the first-focus test and completed the GOAT 1 source attribution.

| Production measurement on lidge, three-run median (min–max) | 91612e63461 | f226ba0139 |
|---|---:|---:|
| Churn main-thread ms | 4,756 (4,678–4,793) | 4,754 (4,719–4,758) |
| Churn React commits | 303 (299–305) | 302 (293–303) |
| Reset main-thread ms | 192 (192–195) | 194 (188–212) |
| Reset React commits | 12 | 12 |
| First mount component renders | 7,729 | 7,259 |
| First mount main-thread ms | 405 (388–431) | 420 (410–432) |
| First timeline paint ms | 315 (300–341) | 333 (319–339) |
| Warm remount component renders | 8,035 | 7,565 (7,564–7,565) |
| Warm remount main-thread ms | 193 (186–195) | 195 (194–216) |
| Warm timeline paint ms | 149 (138–151) | 149 (148–170) |

The render-count reduction was repeatable. First-paint time increased 18 ms at the median and warm-paint time stayed at 149 ms. In a separate real mesh run, return/focus first interactions measured 5.1/0.9 ms, visible long tasks measured 30/11/2/1/17 across return/focus/drop/overflow/epoch, and the 10,000-card reset took 1,747 ms (1,606 ms to caught-up, then 141 ms to paint). The aggregate real gate remained red.

### Q21 slice 7 — read baselines and React commit gate

Slice 6 landed as `adab277a38b`. The first read-state candidate (`c669aa5726`) used direct card revisions for baseline discovery and skipped pruning when the set of known cards/machines and local read-state inputs stayed the same. The real hook enumerated the whole card map twice on a single replacement before the change and zero times after. Inclusive sampled CPU for useReadBaselines in the production churn profile was 646 → 3 ms. GC released older snapshot maps. Follow-up `8abc739733` preserved insertion order when two former bot cards gained baselines in one publication. The order case failed before that correction. The 120-step read-state sequence had the same SHA-256 digest on the actual pre-slice hook and the corrected hook (4b46daa548be), including cache/replay transitions and host unread discovery.

| Production mesh-scale, three-run median (min–max) | adab277a38b | c669aa5726 |
|---|---:|---:|
| Churn main-thread ms | 4,724 (4,717–4,800) | 4,686 (4,679–4,709) |
| Churn React commits | 304 (303–308) | 392 (392–393) |
| Reset main-thread ms | 190 (185–191) | 185 (180–221) |
| Reset React commits | 12 | 12 |

The commit gate blocked this candidate. The renderer received 210 → 251 card publications in the median observations. Of the 88 extra commits, 44 originated from ThreadSidebarCards with WorkspaceCardSync, 38 from the pending sidebar timer alone, and six from the two virtual-list layout stages (three more displayed lists). A temporary experiment removed the virtual list's extraData invalidations; the two layout stages still committed once each per displayed update. Aligning the sidebar timer with animation frames removed the standalone timer wakes in a second experiment (47 → 0), but 346 total commits still exceeded the baseline. Neither diagnostic was shipped.

#### Slice 7 commit-gate repair

Card-only effects now observe host publications directly. Remote-read retries and completion callbacks read the current cards; the desktop file-open handler resolves against the latest map, while React observes the power-hold boolean. The sidebar maintains its quiet selection on host publications and takes the latest pending card at its existing 100 ms visual deadline. Read actions and non-card prop changes still flush it. The subscriber accumulates replacement keys across the displayed interval; unsupported revisions use a full list projection. Other host subscribers retain their delivery cadence.

The production row test failed when WorkspaceCardSync rendered on an unrelated card update and passed after the repair. Tests also failed before the fixes for a suspended prop render canceling a pending wake, a forced read missing an unannounced draft, and a timer drawing the penultimate card. In the final projection diagnostic, 47 of 49 displayed batches used the accumulated delta, and two rebuilt. The old baseline digest check and forced-GC tests cover the incremental logic. The repair review at a5a5f3f3f8 found a stale closure between synchronous UiStore publications. A real UiStore regression reproduced it; b64fb38a66 recomputes the pending patch against current read state, preserving the first baseline and marking a later arrival as new.

| Production mesh-scale, three-run median (min–max) | adab277a38b | a00f4b63e2 |
|---|---:|---:|
| Churn main-thread ms | 4,734 (4,699–4,854) | 3,837 (3,732–4,214) |
| Churn React commits | 302 (299–306) | 147 (141–147) |
| Reset main-thread ms | 199 (194–410) | 199 (187–385) |
| Reset React commits | 12 | 12 |

The final churn profile attributed 5 ms to read baselines versus 646 ms on the parent. On the final revision, churn fell by 897 ms and 155 commits despite the host publishing 208 → 253 batches at the median. Both reset medians were 199 ms and 12 commits. The final focused run passed 68 unit cases and all five production Chromium row-render cases. The presentation timing hook now owns its own module, and the paced store owns its list projector; the code ratchets passed without a ceiling change. In a separate real mesh run on the reviewed repair, first interactions were 1.6/0.2 ms; visible long tasks were 1/0/1/0/3. Reset took 726 ms, including 567 ms to caught-up and 159 ms to paint. Five partial lists committed before caught-up. That real run predated the final first-seen and timer freshness fixes.

Slice 7 landed as `fa370539a8d`; the post-push typecheck passed on the landed tip.

#### Scroll style attribution

A 50-frame Chromium SelectorStats trace recorded 107 ms of selector matching. Four named find/citation highlight selectors together accounted for 12.5 ms, the largest selector family in the trace. A separate cc-15 control tested the full style cost of those rules. At 91612e63461 on four cores, six production owner-load runs alternated between the unchanged CSS and a test page with only the four named highlight styles removed. The CSSOM contained seven matching compiled rules including variants, and no registered ranges used the names. Each run scrolled 240 frames from offset 288,404 to 161,111 and finished at height 307,670. All five selected cases passed each run.

| Scroll metric, median of three (raw runs) | Unchanged CSS | Rules removed in measurement |
|---|---:|---:|
| p50 frame ms | 22 (23, 22, 22) | 17 (17, 17, 17) |
| p95 frame ms | 26 (29, 26, 26) | 20 (20, 20, 20) |
| Main-thread ms | 5,289 (5,485, 5,289, 5,205) | 3,971 (3,971, 3,957, 3,975) |
| Style ms | 2,354 (2,445, 2,354, 2,333) | 1,097 (1,092, 1,097, 1,115) |
| Layout ms | 241 (265, 240, 241) | 232 (231, 232, 256) |

This diagnostic estimates the cost when the highlight features are inactive. An implementation must preserve actual selection ranges, colors, theme overrides and citation animations when they are active.

### Q21 slice 8 — inactive highlight styles

GOAT 2's CSS scoping now guards only the four named thread-find and citation highlight selectors. Find and citation users acquire zero-specificity markers on the nearest v1 boundary before painting ranges. Multiple consumers can share a boundary; closing the last one removes its marker. The original declarations, theme variables and citation fade remain in the v1 stylesheet. On lidge, an isolated CSSOM comparison measured 1,571 ms of scroll style work with the original rules, 731 ms with an inactive ancestor guard and 843 ms with the rules removed. Those single diagnostic runs used the same 240-frame scroll and final geometry.

In Chromium the old inactive find rule still computed the configured highlight color. The guarded rule is transparent until a real range is painted. Tests covered find registration and teardown, custom colors, the original dark behavior, overlapping comment/pulse ranges, separate boundaries and owner documents. A detached-citation test caught focus moving from the user's input to the cited text; c720d1d645 uses the source window's HTMLElement and frame scheduler. Seven production Chromium cases passed, including native selection fallback without the custom highlight registry. The real app's three find shortcut, menu and navigation scenarios passed. Terra reviewed 89d37e5d1c; the provenance and focus follow-ups are recorded on the final source.

| Production measurement on lidge, three-run median (min–max) | fa370539a8d | c720d1d645 |
|---|---:|---:|
| Churn main-thread ms | 3,623 (3,621–3,837) | 3,637 (3,633–3,783) |
| Churn React commits | 147 (144–147) | 147 |
| Reset main-thread ms | 180 (178–202) | 185 (180–193) |
| Reset React commits | 12 | 12 |
| First mount component renders | 7,259 | 7,259 |
| First mount main-thread ms | 410 (403–424) | 320 (315–352) |
| First timeline paint ms | 317 (295–344) | 254 (251–279) |
| Warm remount component renders | 7,564 | 7,564 |
| Warm remount main-thread ms | 207 (191–215) | 164 (158–180) |
| Warm timeline paint ms | 161 (141–163) | 126 (122–139) |
| Scroll frame p50 ms | 17 | 17 |
| Scroll frame p95 ms | 19 (18–21) | 20 (20–21) |
| Scroll main-thread ms | 3,228 (3,221–3,381) | 2,449 (2,411–2,456) |
| Scroll style ms | 1,559 (1,549–1,590) | 731 (725–734) |

Each revision finished the scroll at offset 161,111 and height 307,670. On lidge the frame median stayed at the display interval and p95 increased 1 ms; style work fell by 828 ms. In the real mesh run, return/focus first interaction was 2.8/0.2 ms, visible long tasks were 1/0/1/0/2, and reset took 809 ms (677 ms to caught-up, 132 ms to paint). The 50 ms reset budget remains open.

### Q21 slice 9 — local computer-use session selection

On the slice 8 squash, the production churn profile attributed 746 ms to the computer-use session selectors. A single unrelated replacement enumerated the card map four times in the hook regression. The selector now maintains ordered local active-run membership across direct replacement publications. Missing history, structural changes and newly eligible keys rebuild the order. The emergency control still observes cursor and thread-view changes. Behavioral tests compare 400 membership steps and 240 session/control steps against full collection, and a forced-GC test checks that previous maps and projections can be collected. Terra xhigh approved fba8000465 against 59fe9a30874.

| Production mesh-scale on lidge, median of three (min–max) | 59fe9a30874 | fba8000465 |
|---|---:|---:|
| Churn main-thread ms | 3,646 (3,606–3,666) | 3,014 (3,009–3,039) |
| Churn React commits | 147 | 147 |
| Reset main-thread ms | 183 (181–205) | 179 (176–179) |
| Reset React commits | 12 | 12 |

The replacement test observed zero enumerations after the change. Inclusive profile time fell to 4 ms. The preview-session unit suite passed 51 tests. The targeted Chromium desktop Escape case passed, with two other cases excluded by its name filter. The real mesh run passed 30 of 35 gates. Return/focus interactions took 1.4/5.4 ms, visible long tasks numbered 1/0/1/0/4, hidden CPU measured 6.36%, and all 10,000 cards rendered in 727.8 ms. A separate experimental stream receiver in the real app took 678.4 ms for the reset and also passed 30 of 35 gates. That receiver was confined to the measurement.

Slice 9 landed as `62b69c0538d`. The post-push compile check passed.

The four-core verification of the actual slice 8 implementation also finished on cc-15. The production owner-load harness ran control/treatment/treatment/control/control/treatment. Median scroll p50/p95 improved from 22/28 to 17/20 ms, scroll task time from 5,413 to 3,925 ms, and style time from 2,398 to 1,090 ms. All six runs covered 240 frames and ended at offset 161,111 and height 307,670. First timeline paint improved from 492 to 426 ms and warm paint from 251 to 193 ms. The six selected tests passed in each run.

### Q21 slice 10 — project activity and the closed project filter

At 62b69c0538d, project selection took 399 ms of sampled CPU in Q5 churn. With 30 project records matching the mesh fixture's 30 machine folders, the same code took 747 ms. The header sorts raw cards and the visible list sorts its own filtered cards. Candidate 3c583b9a38 indexes timestamp contributions separately for both. A direct change updates the contributing group, including a decreased maximum or a tie. Unknown history rebuilds from the current cards. Terra xhigh reviewed the projection at 3c583b9a38.

The production-entry regression enumerated two successor maps on the parent and zero on the candidate. Four focused files passed 31 cases, including forked history, ties, removals and forced collection of superseded maps and cards. A separate comparison with the actual sorter from 62b69c0538d matched the complete project-key order over 1,500 seeded steps for all three sort settings. Chromium showed the open filter reorder as activity moved from oak to elm, then applied the selected scope.

| Production median of three on lidge | 62b69c0538d | 3c583b9a38 |
|---|---:|---:|
| Q5 churn main-thread ms / commits | 2,989 / 147 | 2,633 / 147 |
| Q5 reset main-thread ms / commits | 178 / 12 | 177 / 12 |
| 30 matching projects, churn main-thread ms / commits | 3,676 / 648 | 3,204 / 685 |
| 30 matching projects, reset main-thread ms / commits | 260 / 17 | 249 / 17 |

Sampled project selection fell to 59 ms in Q5 and 104 ms with matching projects. The matching-project commit ranges were 648–649 and 677–689. Each delivered reordering woke the header and the combobox trigger even when the filter was closed. The faster candidate processed 254 → 273 publications at the median. The commit regression held up publication of the candidate. Its separate real mesh run had 3.1/0.1 ms first interactions, 0/0/1/0/2 visible long tasks and a 744.6 ms reset, including 655.4 ms to caught-up and 89.2 ms to paint.

#### Project filter commit and snapshot repairs

The filter now reads live project activity when its menu is open or when two or more selected project icons can change order. In production Chromium an activity reorder caused one closed header render before the change. The repaired closed header and trigger each rendered zero times. The open menu followed updates, a keyboard reopen picked up intervening activity, and the multi-selected label reordered while the picker was closed. Terra xhigh reviewed 12653cb6a1. Its retention finding reproduced after the last consumer closed. The project group cache kept the last raw map and its card alive while the project definitions remained reachable. With a weak reference to that map, both were collected and a subsequent call without cards returned project-only ordering.

| Production median of three on lidge, main-thread ms / React commits | 62b69c0538d | f9c914eafa |
|---|---:|---:|
| Q5 churn | 2,986 / 147 | 2,641 / 147 |
| Q5 reset | 178 / 12 | 172 / 12 |
| 30 matching projects churn | 3,722 / 649 | 3,022 / 147 |
| 30 matching projects reset | 252 / 17 | 233 / 17 |

The focused unit run passed 42 tests and the project-scope Playwright run passed both cases. In the real mesh run the return/focus interactions took 1.6/0.1 ms and the visible phases recorded 0/0/1/0/4 long tasks. All 10,000 cards rendered in 709.1 ms. The host logged its final socket flush 169.8 ms after the page received the reset marker. The page received caught-up 429.8 ms after that flush and painted the complete list 109.5 ms later. Both clocks ran on lidge. These intervals include scheduling and socket backpressure.

Slice 10 landed as `07b59580bbd`. On that squash the default churn profile attributed 381 ms to cardSelectors.ts (including the worker index built for bot rows), 366 ms to the store's writeCard and 339 ms to partitionDelta. They are separate call paths. The entire sidebarPartitionCache module accounted for 526 ms including partitionDelta and shell derivation. A second run stored and retained 589 remote read positions. The remote-read sync path then took 292 ms during churn and 3 ms during reset.

### Q21 slice 11 — bot rows on card publications

The app previously rebuilt an index of bots, workers and remote parent nodes to read the bot rows. Now the bot selector owns its ordered membership, and the worker selector builds its index when queried. Unrelated direct replacements reuse membership. Replacing an existing bot rebuilds winners from the ordered bot keys, so a later duplicate still wins. Structural or unknown changes rebuild from the current record. Each revision reads a bot's configured session card from that revision, including profiles that point to a plain thread.

The parent enumerated the map twice for one unrelated replacement. The new selector enumerated it zero times for that change and for an existing bot replacement. A 1,600-step comparison with the code from 07b59580bbd matched row values and order. Forced collection covered the previous raw maps, the last closed consumer, a replaced bot and a replaced preferred session card while current rows were held. Terra xhigh approved 4a9d524b54. A separate structural test verified deletion and reinsertion of a duplicate winner and immutability of the earlier rows.

| Production Q5 mesh-scale, median of three (min–max) | 07b59580bbd | 4a9d524b54 |
|---|---:|---:|
| Churn main-thread ms | 2,684 (2,637–2,692) | 2,343 (2,287–2,355) |
| Churn React commits | 147 | 147 |
| Reset main-thread ms | 175 (168–177) | 174 (173–176) |
| Reset React commits | 12 | 12 |

Inclusive churn CPU in cardSelectors.ts fell from 381 to 1 ms. Chromium passed worker-panel navigation and the bot chat/worker separation case. A third existing board case expected three entries in the removed Now strip and failed on both revisions. The current BotSidebar and BotsRail unit suites explicitly assert its absence and passed all 13 cases. The worker navigation test now matches the exact Tasks heading. The selector/host/UI unit run passed 79 tests, the structural selector suite passed seven, and the dedicated store streaming performance case passed. Real mesh passed 30 of 35 gates, with 1.5/0.1 ms first interactions, 1/0/1/0/2 visible long tasks, 7.65% hidden CPU, and a 633.9 ms reset (530.7 ms through caught-up and 103.2 ms through paint).

Slice 11 landed as `d8028563576`. The next profile attributed 382 ms to writeCard. An isolated Chromium control performed 60 copies of a 10,000-key record, three runs per method. Median times were 80 ms for spread, 80 ms for Object.assign, 22 ms for an assignment loop with cached keys, and 12 ms for cached keys copied into a null-prototype dictionary with the ordinary prototype restored afterward. All copies retained the earlier values and key count. A separate Q5 app diagnostic wrapped each copied record in an empty-handler Proxy and copied its underlying plain target on the next write. Churn rose from 2,282 to 3,080 ms at 147 commits and reset from 172 to 230 ms at 12 commits. The diagnostic measures the cost of proxy reads and enumeration with the existing consumers.

### Q21 slice 12 experiment — materializing a shared card record

The shared card record is an ordinary JavaScript object. The client mutates an unobserved private draft in place and materializes a new record on its first write after a shared read. Caching its keys across publications is only valid while every reader honors the store's key set. Existing getSnapshot callers can take the mutable record, and arbitrary useHostSelector callbacks can return it. A diagnostic recorded more than 16,000 selector snapshot reads during churn, alongside direct feed and sidebar readers. Leaving the legacy readers on the compatible path makes a narrow read-only opt-in miss on each observed publication. The transparent-Proxy control above also cost more than the entire copy.

On d8028563576, the fresh spread baseline was 2,282 ms of churn. Three fresh-enumeration variants that retained property descriptor checks took 2,278, 2,265 and 2,290 ms. Copying from fresh enumerable string keys took 2,199 ms but lost spread's symbol and dynamic descriptor behavior. Copying entries and handling symbols separately took 2,370 ms. These are single exploratory Q5 runs; none established a compatible per-card replacement for the materialization. The normal write path remains in use. A broader card representation would need separate treatment for retained plain-record readers.

### Q21 slice 13 — remote read synchronization

The read synchronizer maintains the remote unread candidates in card-store enumeration order. Direct replacements update membership by key. Unknown order, missed history and in-place invalidation rebuild from the current map. Each send pass still reads current positions, capacity, confirmations, failures and retry time. A host capability change or a finished send can start a pass without a new card. The three focused unit suites passed 19 cases. A mounted Chromium App with local and remote twins sent the stored sequence to the remote machine when its card turned unread. A timer test with two owners of the same thread ID retried only the offline owner at the deadline.

The old hook enumerated two successor maps where the new hook enumerates zero. The 1,200-step oracle used the original full helper (identical source on both revisions), including a comparison with free send slots on each step. GC collected prior maps and the last map after the consumer was released. Terra xhigh reviewed 0f3f74217a.

| Production median of three on lidge, main-thread ms / commits | d8028563576 | 0f3f74217a |
|---|---:|---:|
| Q5 churn | 2,340 / 147 | 2,348 / 147 |
| Q5 reset | 174 / 12 | 174 / 12 |
| Churn with 589 saved remote read positions | 2,964 / 147 | 2,307 / 147 |
| Reset with 589 saved remote read positions | 184 / 12 | 176 / 12 |

All six populated runs retained all 589 positions. The remote-read churn profile attributed 271 → 5 ms to read synchronization. The default fixture has no saved reads and exits the effect before creating the index. Its eight-ms median churn increase was smaller than the observed baseline spread (2,305–2,344 ms; candidate 2,319–2,366 ms). Real mesh passed 30 of 35 gates. First interactions took 1.5/0.1 ms and visible long tasks numbered 1/0/1/0/4. The 10,000-card reset took 658.6 ms with 553.4 ms through caught-up and 105.2 ms through paint.

Slice 13 landed as `9fbbf0ca280`. The integration tip then included mobile's first long-thread performance slice, `b14b35e3e4f`. The mobile lane's 120-turn simulator backlog measurement motivates a web measurement on the same synthetic history and live frames. The web runner will measure routine card updates separately from a full turn from the shared fixture. Its 100-chunk target produces 98 assistant chunks, 15 tool-output chunks, 19 updates across eight of the 20 child cards, three usage frames and 20 own-card updates. The mobile report's 46 counted projected snapshots. Capture end-to-end delivery, renderer CPU, visible progress, cache saves, sampled projection/decoding and Markdown work, and idle/scroll activity. Use three production Chromium runs per revision. The existing owner-load and mesh-scale comparisons continue to cover the 186-card and 10,000-card workloads.

## References learned

The reference study used the home Mac's `200_ade/218_t3code` notes 020, 070, 090 and 096, the `200_ade/217_orca` dossier, and both product entries under `800_knowledge/views/by-product`. The architecture and comparison notes distinguish UI projections, the desktop shell and server persistence. The 096 delta describes bounded history reads and avoiding empty persistence transactions during streaming. This distinction matters for the web test because its normal cache writes run on catch-up and use a debounced localStorage payload. Each measured save must identify the code path and the data actually serialized.

- **T3 Code.** Incremental row projection and stable row identities let unchanged timeline entries retain their rendered content. T3 also measures lane width on geometry changes. GOAT's lifted MessagesTimeline already calls useIncrementalTimelineRows and useStableRows, and avoids measuring width on every streamed chunk. The web profile therefore measures how often live updates reach that boundary and which inputs invalidate it. [T3 timeline at 6903ffa](https://github.com/pingdotgg/t3code/blob/6903ffa43c74777ae9e44071ea84a282c379ef3d/apps/web/src/components/chat/MessagesTimeline.tsx#L708)
- **Streaming Markdown.** T3 reuses parsed, completed blocks while a safe trailing block grows. References, footnotes, heading identity and editing can require whole-document context. GOAT's ChatMarkdown already uses splitMarkdownBlocks and caches finished blocks. The replay includes rich Markdown so parse work and fallback behavior can be measured on the app's actual renderer. [T3 block splitter](https://github.com/pingdotgg/t3code/blob/6903ffa43c74777ae9e44071ea84a282c379ef3d/apps/web/src/components/chat/markdownStreamBlocks.ts#L28) · [T3 renderer](https://github.com/pingdotgg/t3code/blob/6903ffa43c74777ae9e44071ea84a282c379ef3d/apps/web/src/components/ChatMarkdown.tsx#L2253)
- **Orca.** Orca restores a scroll anchor on structural list changes and lets the virtualizer handle measurement churn during direct scrolling. Its media viewer lives above virtual rows, so scrolling its source row out of view preserves the open viewer. For GOAT these are behavioral checks on any change to row lifetimes, measurement or scrolling. The earlier nested ResizeObserver experiment demonstrates the importance of checking the first painted frame too. [Orca scroll anchor](https://github.com/stablyai/orca/blob/802699f2b5e9e717dc7a19bbe30e8ee4a1a7c806/src/renderer/src/lib/list-interaction/virtualized-scrolling/useVirtualizedScrollAnchor.ts#L264) · [Orca viewer ownership](https://github.com/stablyai/orca/blob/802699f2b5e9e717dc7a19bbe30e8ee4a1a7c806/src/renderer/src/app-shell/AppRootSurfaces.tsx#L226)

On December 6, 2026, the native Aside REPL verified the current public main revisions and five pinned source files over HTTP. Independent requests confirmed the two revisions and the cited implementation markers.

### Q21 120-turn renderer baseline

The shared replay contains 1,213 contiguous historical lines and 720 items. It sends 191 live frames over 3,736 ms. The web adapter prepends the preceding real checkpoint for paging and maps three synthetic item fields to their web wire equivalents. The corrected replay rendered a partial assistant answer before completion and produced zero undecodable-item alerts. A distinct correctness phase holds completion while checking the final streamed tail against the scroll viewport. The timed phases preserve the input schedule.

Three production Chromium diagnostic runs at 128a7b9bbb counted calls in the real projection, Markdown and storage paths. The cache had completed its initial write before the measured window. The observations include the same settlement window and CPU sampler on each run. Inclusive source samples overlap.

| Measurement, median of three | Card frames alone | Full live turn | Idle |
|---|---:|---:|---:|
| React commits | 112 | 514 | 0 |
| Component renders | 14,359 | 61,680 | 0 |
| Renderer main-thread ms | 798 | 1,137 | 242 |
| Renderer script ms | 231 | 796 | 1 |
| Full log projection calls | 0 | 19 | 0 |
| Persisted + transient decode candidates / actual decoder calls | 0 / 0 | 16,360 / 230 | 0 / 0 |
| Baseline cache writes during the phase | 0 | 0 | 0 |

The full-turn projections visited 23,255 log lines. The web seam uses projectGoat2Lines and its decode cache. The instrumented mobile streamCache.sync and findProjectedMessage paths had zero calls in this renderer. Catch-up requested two initial saves and the web cache coalesced them into one roughly 45,585-character payload; observed serialization took about 0.2 ms. The live turn requested zero saves. The rich assistant answer used safe streaming block splitting 99 times. Markdown parsed 109 blocks totaling 19,003 source characters, with a median 27.7 ms in the actual parser and transforms.

A separate control changed only a running selected card's sequence and answer excerpt 46 times while keeping the log fixed. It caused zero full log projections and 138 React commits. During the full turn, a React fiber probe observed 141 changes of the revert, fork, rollback and workspace-retry callbacks and 148 changes of the pull-request opener in the row context. The GOAT 2 renderer paid for these updates even when it reused the projected log. An independently paced worker sent all 191 frames in 3,738 ms in a control run. Median and p95 delivery lag were 0 and 4 ms, measured separately from the 2,500 ms quiet window.

Across three 65-second idle runs, the timeline status clock fired once per run. The entire idle interval recorded six React commits, 815 component renders and 19 ms of script at the median. Animation snapshots at the start and end showed one visible status pulse and zero off-viewport animations. In a 120-frame control with no scrolling, median commits/renders were 0/0. Scrolling for 120 frames produced 121 scroll events, 339 commits, 27,939 renders and 367 ms of script. Frame p50/p95 were 17.7/21.2 ms. The totals include expected mounting and measuring of virtualized rows.

In a real Electron BrowserWindow running the production GOAT web renderer with desktop context, an external WebSocket process delivered the same 191 frames. Three runs on the baseline measured 1,229/1,235/1,286 ms of renderer task time and 967/966/1,004 ms of script. The p95 send-to-renderer-callback lag was 3/8/3 ms, with maxima of 56/52/57 ms. Each run loaded all 1,213 lines, showed partial Markdown before completion and verified the final answer. This measurement used the renderer in Electron without the packaged GOAT preload or main process.

### Q21 slice 14 — live timeline row action handlers

The row context used by the virtual list received new callback identities on routine renders. The callbacks for pull-request links, reverting, forking, checkpoint rollback and workspace retry now forward through the existing commit-safe callback hook. The row still sees whether fork and retry are available. The Chromium regression rendered an unchanged consumer three times where two were expected before the change, and passed afterward. It checks that replacing a handler, navigating to another thread, and removing and restoring an action deliver the current target. Terra xhigh approved 39c208b1f7. Both lift manifests pin the adaptation and the reconstruction test checks the original bytes.

| Production Chromium, median of three | Baseline | Stable handlers |
|---|---:|---:|
| 120-turn stream, main-thread ms / script ms | 1,231 / 964 | 1,038 / 777 |
| 120-turn stream, commits / renders | 514 / 62,512 | 494 / 34,314 |
| Card-only stream, main-thread ms / commits / renders | 375 / 111 / 15,323 | 361 / 113 / 11,523 |
| Idle, script ms / commits | 1 / 0 | 1 / 0 |
| Q5 churn main-thread ms | 2,334 | 2,327 |
| Q5 churn commits | 147 | 147 |
| Q5 reset main-thread ms | 174 | 174 |
| Q5 reset commits | 12 | 12 |
| 186-card first mount renders | 7,259 | 6,008 |
| Cold timeline paint ms | 258 | 279 |
| Warm timeline paint ms | 136 | 131 |
| Scroll task ms | 2,391 | 2,238 |
| Scroll frame p50 ms | 17 | 17 |
| Scroll frame p95 ms | 20 | 19 |
| Renders per appended turn at 2,000 loaded items | 1,148.6 | 596 |
| Main-thread ms per appended turn | 45.2 | 43.8 |

The 120-turn timing series used identical fixtures without CPU sampling and kept the independent source counters in a separate run. Final delivery was 3,745 → 3,751 ms on a 3,736 ms schedule; maximum sender lateness was 32 ms at both medians. The distinct Electron BrowserWindow run used an external WebSocket producer. Electron renderer task time fell from 1,235 to 1,096 ms and script from 967 to 829 ms. All six measured Electron runs consumed all 191 frames, showed partial Markdown before completion, and rendered the canonical final answer. Median p95 send-to-callback delay was 3 → 7 ms. Both Electron builds used the production renderer with desktop context and omitted the packaged app's preload.

The separate real mesh run reported 1.2/0.1 ms first interaction, 1/0/1/0/4 visible long tasks, and a 827.1 ms reset (731.6 ms to caught-up, then 95.5 ms to paint).

Three additional active-stream runs used a real Chromium wheel event during assistant text delivery and kept the user more than 20,000 pixels from the bottom through completion. At three sampled chunks after the wheel, each run had four, three and two off-viewport CSS transitions respectively. No off-viewport live-tool shimmer or spin animation appeared in those snapshots. A wheel delivered before the new turn or during its initial tool burst did not reliably leave the view away from the tail, so those early probes could not measure offscreen activity.

Slice 14 landed as `44026a5508d`. A subsequent three-run scroll control quantified a remaining source of parent updates. The fixture moved the viewport by identical increments for 120 frames and observed 121 scroll events. Holding the minimap's current-item and at-end state fixed in the measurement reduced ConversationTimeline renders from 71 to three and React commits from 218 to 146. Both revisions mounted or recycled 180 row contents and recorded zero updates to an existing TimelineRowContent with the same row ID. Script time fell from 273 to 249 ms but total Chromium task time rose from 659 to 680 ms; frame p50/p95 were 17.6/21.6 and 17.7/21.6 ms. The held control deliberately displayed stale minimap state and was never part of a production change.

A separate instrumented build timed full sidebar functions during actual mesh epoch delivery and stopped at the frame for the first complete sidebar commit after caught-up. Across three runs the median interval through caught-up was 732.3 ms and from caught-up through paint was 104.3 ms. The largest inclusive function times were 111.5 ms for partitioning and 95.3 ms for shell derivation across the partial lists during replay; the corresponding final-window costs were 25.6 and 18.0 ms. Card shell construction was inside shell derivation. Inbox projection, visible-list rebuilding and project sorting measured 5.3, 6.2 and 3.9 ms in the final window. Timers add overhead, and each reported value is its own median.

### Q21 slice 15 — ordering settled sidebar rows

The full settled sort computes each row's timestamp once. For direct card replacements, the partition removes the changed settled rows and reinserts them into the sorted section. Equal sort values retain the original root order. A non-finite timestamp in the old or new ordering triggers the full sort. The original GOAT 2 updated-at/created-at and ID rules remain intact, including its treatment of invalid dates.

A single settled-row change in a section of 10,000 triggered 239,700 parses of unchanged timestamps on the parent and three on the candidate. Sorting 5,000 rows went from 81,912 parses in the original regression to 5,000. The focused run passed 27 cases. A 400-step comparison against the actual parent partition implementation matched the full ordered result, holds and releases. GC released prior partitions and maps. The independent Terra review approved 7701358244. A follow-up test covered stable local/remote same-ID ties in a nonempty scope and retained the prior snapshot's ordering. Both project-scope browser flows passed.

| Production median of three, main-thread ms / commits | 44026a5508d | 7701358244 |
|---|---:|---:|
| Q5 churn | 2,310 / 147 | 2,280 / 147 |
| Q5 reset | 172 / 12 | 174 / 12 |
| Predominantly settled fixture, churn | 3,154 / 151 | 2,195 / 148 |
| Predominantly settled fixture, reset | 193 / 12 | 172 / 12 |

The supplemental fixture retained all needs-you cards and approximately one other active row per hundred so the full startup, churn and reset checks could run. At the median it processed 216 → 300 publications. The default reset's 2 ms increase was within its baseline range of 171–174 ms. With the same real-epoch instrumentation on each revision, median partition time fell from 111.5 to 77.1 ms across partial lists during replay and from 25.6 to 23.6 ms after caught-up. The instrumented full reset fell from 820.8 to 724.6 ms; the complete caught-up-to-paint interval rose from 104.3 to 123.7 ms. The independent normal mesh run took 689.8 ms, with return/focus interactions 3.0/0.1 ms and visible long tasks 1/0/1/0/4.

Slice 15 landed as `12d3f422813`. In the first minimap candidate, the minimap subscribed to the full {index, atEnd} snapshot independently of its parent. A three-run scroll comparison at 120 frames showed 219 → 204 commits and 11,736 → 11,669 renders. Median script time was 270 → 269 ms, total task time 665 → 663 ms, and p95 frame time 21.5 ms on both. Although the parent stayed quiet, every change of target still rendered the minimap. The initial candidate was held for a narrower subscription to the actual button states.

### Q21 slice 16 — minimap navigation during scrolling

The minimap now subscribes to whether Previous and Next are available. When someone clicks or focuses a navigation control, it reads the latest measured target for the current thread and rows. Replacing the row set disables unmeasured targets, and a new thread gets its own store. The strip geometry, direct scroll input and follow behavior still use the existing list measurements. The first closed-over implementation caused seven minimap renders while both buttons remained enabled. The final Chromium case observed zero such renders and navigation selected the newly current target. Another regression observed the prior thread's index and end flag on the first commit. The replacement store began unmeasured. Suspended navigation and abandonment were also exercised. Both lifted components passed reconstruction checks. Terra xhigh reviewed the first implementation and approved the final one at fae288f71f.

| Production median of three on lidge | 12d3f422813 | fae288f71f |
|---|---:|---:|
| 120-frame scroll, main-thread ms / script ms | 704 / 276 | 633 / 248 |
| 120-frame scroll, commits / renders | 219 / 11,736 | 145 / 10,710 |
| 120-frame scroll, p50 / p95 ms | 17.6 / 21.6 | 17.7 / 21.7 |
| Q5 240-frame scroll, main-thread ms / p50 / p95 | 2,227 / 17 / 20 | 2,097 / 17 / 18 |
| Q5 churn main-thread ms / commits | 2,279 / 147 | 2,266 / 147 |
| Q5 reset main-thread ms / commits | 175 / 12 | 175 / 12 |

Each 120-frame run delivered 121 scroll events and moved at least 29,000 pixels. The virtual list's measured heights varied across sessions. Three focused Chromium cases and three Playwright navigation cases passed. The separate real mesh run reported 2.1/0.2 ms first interaction, 1/0/1/0/4 visible long tasks and a 761.2 ms complete reset (675.7 ms to caught-up and 85.5 ms to paint).

Slice 16 landed as `a6eca13aa46`. The merge preserved the other lane's CommandOutputPanel lift update and the Q21 MessagesTimeline hash. The combined lift check reported zero problems, both reconstruction suites passed and the post-push compile check completed.

### Q21 slice 17 — computer-use completion lookup in a long thread

The thumbnail and history consumers previously built deduplication keys for every kind of completed item. They now share the latest completed screen cells and dynamic tools for an immutable line array. They still collapse corrections before filtering a dynamic tool by name. A replacement that changes a screen call into a different tool removes the earlier call. The generic full collector still returns an independent result for other callers. The cache uses weak history keys and its selected arrays are immutable.

The focused test counted 1,506 key constructions on the parent and two on the candidate across both consumers. In the mounted 120-turn fixture, card-only updates constructed 54,720 completion keys on the parent and zero after the change. Across the live turn the two methods constructed 242,672 and 2,280 keys respectively. The candidate visited 23,256 historical lines as new history arrays arrived, compared with 406,520 on the parent. The old generic helper accounted for 45 ms of inclusive sampled CPU on the parent; the new normal route bypasses that helper. Terra xhigh approved fc784f2f37. Forced GC released prior histories and nested payloads. A separate 1,500-step comparison checked history entries, image maps and screen-cell associations against both actual parent consumers.

| Production median of three on lidge | a6eca13aa46 | fc784f2f37 |
|---|---:|---:|
| 120-turn cards, main-thread ms / script ms | 409 / 275 | 397 / 267 |
| 120-turn stream, main-thread ms / script ms | 1,118 / 786 | 1,061 / 723 |
| Q5 churn, main-thread ms / commits | 2,314 / 147 | 2,269 / 147 |
| Q5 reset, main-thread ms / commits | 176 / 12 | 174 / 12 |

The separate real mesh run measured 1.8/2.6 ms first interaction, 1/0/1/0/4 visible long tasks, and 611.8 ms for the 10,000-card reset.

One paired stream run finished its timed phases but failed the separate held-completion viewport assertion. Its unchanged replacement run passed and supplied the third complete observation. Investigating the failure found that the test checked only the first matching text node, including a hidden or out-of-scroller copy. A dedicated browser regression reproduced that predicate error. Additional diagnostics also observed the correct complete text mounted below the viewport in a later fresh run, demonstrating why text presence alone cannot prove visibility.

The viewport-check correction and investigation are tracked separately from the completion lookup change. In an instrumented passing run without user input, the viewport classified a scroll adjustment as navigation away from the end and later rearmed follow. The earlier failing run did not capture its navigation transitions, so it does not establish the reason for its final scroll position.

Slice 17 landed as `3529b47710b`. On that squash a direct diagnostic fired the real no-status clock callback three times in a mounted 120-turn timeline. Each callback caused one React commit and 59 renders. The observed script time was 2, 1 and 1 ms. A separate 65-second wall-clock run with normal scheduling recorded three commits, 261 renders and 13 ms of script; a control with only the status clock disconnected recorded three commits, 193 renders and 11 ms of script. This isolates a small periodic cost in a thread with no visible time label.

### Q21 slice 18 — minute clock for timeline status

An active thread with no clock-dependent status now reads a stable clock snapshot. Snoozed and explicitly settled cards retain the minute subscription, including during snooze expiry. The existing status component still decides whether a footer or action is visible. Terra xhigh reviewed 027c7cb983 against the snooze, wake, visit and SSR paths. The fake-clock regression observed a second render of an active owner at the minute boundary before the change. Tests covered deadline passage, dismissal, settled labels, a mounted hidden view, shared subscribers and cleanup.

| Production median of three on lidge | 3529b47710b | 027c7cb983 |
|---|---:|---:|
| Status timer callbacks in 65 s | 1 | 0 |
| All React commits during 65 s | 5 | 3 |
| All component renders during 65 s | 252 | 193 |
| All script ms during 65 s | 13 | 12 |
| Q5 churn main-thread ms / commits | 2,284 / 147 | 2,318 / 147 |
| Q5 reset main-thread ms / commits | 173 / 12 | 173 / 12 |

Individually triggering the callback on the parent caused one commit and 59 renders on each of three trials. The candidate installed no status clock for this ordinary thread, with zero commits and renders in the same three measurement windows. These figures measure renderer work. The real mesh run rendered all 10,000 cards in 655.1 ms.

Both Playwright snooze and cancel flows passed, and the two actual-hook unit suites passed all six cases. The 34 ms churn increase was inside the parent's 2,265–2,322 ms range. The clock experiment establishes a minute-boundary render reduction. It does not measure battery consumption.
