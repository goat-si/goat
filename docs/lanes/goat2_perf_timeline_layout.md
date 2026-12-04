# Lane goat2_perf_timeline_layout

Follow-up to `docs/lanes/goat2_perf_workers.md` findings 1 and 2: while an answer streams, the desktop main thread was
saturated by forced style and layout attributed to the timeline's LegendList (`measureContainersInLayoutEffect`), and the
timeline DOM grew to about 12,000 elements over a long session. Measured on GOAT 2 at `8eb63cf47f` before any change; each
fix keeps a before/after number from the same test. TS/CSS only; self-lands after a light check.

## Root cause

LegendList's per-commit measurement was the trigger, not the cost. Every streamed update re-renders the streaming row's
container, whose layout effect reads `offsetHeight`; that forced style recalculation and layout took about 8 ms and 4 ms
each although only ~35 objects were dirty. A Chromium trace with invalidation tracking showed why: each DOM insertion in the
streamed markdown (text nodes, list items, table cells) scheduled a `:has()` invalidation on the timeline's ancestors
(plain divs, `legend-list-content-container`, `messages-timeline-scroll`, the row frames) with
`allDescendantsMightBeInvalid`, so Chromium restyled every mounted row: 24,347 style resolutions in a 2 s trace.

The source is one GOAT 2 shell rule in `apps/web/src/app.css` (DECISIONS 2143e084920, the P.Frame rail):
`[data-frame] > div > div:has(> [data-card=""]) > div:first-child`. Selectors match right to left, so Chromium tested the
`:has()` on the parent of every first-child div inside `[data-frame]`, i.e. the whole app, and flagged those divs as
non-subject `:has()` anchors. Chromium merges all `:has()` invalidation into one set, and Tailwind's `group-has-*`
utilities (`:where(.group/x):has(...) *`) make that set "whole subtree", so any insertion under a flagged div restyled
its subtree. GOAT 1 has no `[data-frame]` shell, so it never had this rule.

The fix keeps the rule's effect and moves the `:has()` onto the rail, looking only at later siblings:
`[data-frame] > div > div > div:first-child:has(~ [data-card=""])`, plus `[data-frame] > div > div > div[data-card=""]:first-child`
for the case the old rule also covered (no rail: the card is the first child). A subject `:has()` with a sibling argument
is never re-checked for changes deeper in the tree.

## Verdicts

| Item | Claim | Verdict | Numbers (same test, before → after) |
|---|---|---|---|
| 1 | Streaming saturates the main thread with long tasks | CONFIRMED, FIXED (app.css) | 20 s of streaming, production React: 143 long tasks / 9,580 ms → 4 / 444 ms (goat2_perf_workers measured 136 at `73f75dcf8f`). Dev build, 10 s: 54 / 3,088 ms → 3 / 339 ms |
| 2 | Main thread busy while streaming | CONFIRMED, FIXED | 5 s trace: busy 5,135 → 2,071 ms; text flushes delivered in 5 s 52 → 194 (the streamer sends one per 25 ms when the page keeps up, fewer and larger ones when it falls behind). What remains is React, markdown and LegendList script, 1-2 long tasks per 5 s |
| 3 | ~70% of it is forced style+layout from LegendList's `measureContainersInLayoutEffect` | CONFIRMED as the trigger; cost came from app.css `:has()`. FIXED without touching LegendList | style 801 → 157 ms, layout 3,708 → 263 ms, layout forced by LegendList 3,233 → 250 ms; style+layout share of busy time 88% → 20%, LegendList-forced share 63% → 12% |
| 3a | Measure only the streaming row / batch to one per frame / ResizeObserver instead of the layout-effect read | MEASURED, NOT DONE | Experiment (private copy of the patched LegendList, old CSS): measuring only when a container gets a new item and leaving size changes to LegendList's existing ResizeObserver moved the forced layout into the frame (1,012 ms) and a `MessagesTimeline` read (364 ms); total layout 1,577 → 1,532 ms, busy 4,332 → 4,182 ms. With the CSS fixed, the remaining forced layout is 12% of busy time. Not worth a GOAT 1 deviation in the shared LegendList patch (`patches/@legendapp__list@3.3.5.patch` stays byte-identical to GOAT 1) |
| 4 | Timeline DOM grows from ~1,900 to ~12,000 over a long session | MEASURED, BOUNDED, NOT CHANGED | The growth is LegendList's container pool, not a leak: `estimatedItemSize={90}` against a 748 px viewport allocates 14 containers, a new row takes an empty container before an off-screen one is reused, and each 7 KB answer row holds ~920 elements. 14 answers reach 12,012 elements, the plateau goat2_perf_workers saw after 72. The DOM only cost time through finding 3: before, a full pool made each layout ~112 ms (19 text flushes in 5 s, against 190 after); after, a full pool costs the same as a light one (style 159 ms, layout 323 ms per 5 s at 12,012 elements against 157 / 263 ms at 5,580; style+layout share 94% → 19%). Shrinking the pool needs a LegendList change for no measured per-update gain |
| 5 | Mobile timeline | N/A | Different list (out of scope); `[data-frame]` is the desktop/web shell only |

## Harness changes (`apps/web/src/v1/seam/goat2/perf/`)

- `mainThreadStreaming.performance.browser.test.tsx`: item ids are unique across the file. Each test restarted at
  `perf-answer-0` and streamed into an already completed message, which the timeline ignores, so every test after the first
  measured an idle page (this lane's first full-file baseline showed 586 ms busy in the trace test for that reason; the
  goat2_perf_workers numbers match single-test runs).
- Budget tests, red-first: the trace test and a new long-session test (14 answers streamed fast to fill the pool, then the
  same 5 s trace) assert style+layout < 40% and LegendList-forced layout < 20% of busy main-thread time. Shares, not
  milliseconds, so they hold on CI runners and in React's dev build (CI runs `test:browser-perf` in dev mode).
  Old CSS: 0.88 / 0.94 (production), 0.80 / 0.92 (dev): both fail. New: 0.20 / 0.19 (production), 0.13 / 0.13 (dev).
  Both trace tests also assert that the streamed answer reached the timeline, and LegendList-forced layout is summed over
  every layout whose forcing stack runs through LegendList (light-check P2s). When the CI headless shell records no
  main-thread trace they skip (goat2_perf_trace_skip), so the long-task test carries a trace-free budget too: time in
  long tasks < 15% of the streaming window. Old CSS: 0.47 (production, 20 s) / 0.30 (dev, 10 s), fails; new: 0.02 / 0.03.
- `frameRail.browser.test.tsx`: the P.Frame rail rule still applies where the old one did (rail gets `min-height: 0` and the
  row's height, the top bar's first child keeps its height, a rail-less frame's card gets the rule). Passes with the old and
  the new rule, fails with the rule removed.

Run (production React): `cd apps/web && NODE_ENV=production VITE_GOAT2_PERF_STREAM_SECONDS=20 pnpm exec vitest run --mode production --project browser-perf --silent=false src/v1/seam/goat2/perf/mainThreadStreaming.performance.browser.test.tsx`.

## Residual (not built)

- `[data-v1-body][data-desktop-client]:is(macos-glass, windows-mica) :is([data-native-material-band], :has(> [data-chat-column] > [data-chat-header]), :has(> [data-workspace-page-header]))`
  (app CSS) tests a subject `:has()` on every element when the desktop window material is glass or mica. Subject `:has()`
  invalidates only the element itself, so it should be cheap, but it was not measured: the test page has no desktop
  material. Worth a trace on macOS.

## Checks

See the LANDED report. NOT RUN: macOS numbers (Electron renderer, GPU compositing), a Dev app build.

