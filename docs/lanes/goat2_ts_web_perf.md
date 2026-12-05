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
| 1 | Long thread: every new log line decodes every loaded item again with v1's Schema | FIXED (slice 1) | Schema time over 5 appended turns at 2,000 items 186 → 5 ms (dev build 211 → 16, the budget is 30); append 118 → 69-78 ms a turn; page-back to 2,000 items 987 → 827-863 ms |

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

## Open (measured, next slices)

- Sidebar quiet rule: GOAT 1's sidebar reads quiet shells (`Sidebar.tsx:918` `useQuietThreadShells`;
  `packages/client-runtime/src/state/threadShell.ts:117-142,302-313` @ 916b5ccc1b2): while a run is active, a change that
  only moves timestamps, item counts and the latest message keeps the previous shell. GOAT 2 re-renders the row on every
  routine card frame of a running thread (51 renders, local or relayed).
- Timeline rows still re-render on every log line through row contexts (lifted v1 MessagesTimeline): ~900 renders per
  appended turn even with only the tail loaded; remaining per-line work: `useTallEnoughToFold` measure, LegendList
  measure, `deriveMessagesTimelineRows`, `latestCompletedItems` (a `JSON.stringify` key per item).
- Scrolling the long thread: style recalculation is half the time.
- Fleet idle: the graph's flow animations (lifted v1 `FleetGraph.tsx`, paused while the window is hidden:
  v1 `apps/web/src/components/fleet/FleetGraph.tsx:258-264,558,755` @ 916b5ccc1b2). GOAT 1 parity, not changed.
- Still to measure: 30 minutes of streaming (memory), desktop renderer idle CPU with no work running.

