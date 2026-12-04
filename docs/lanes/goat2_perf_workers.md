# Lane goat2_perf_workers

Row PERF-P1-04 of `docs/backlog/P1.md` "Performance": diff/markdown worker pool, helper heap caps, protected PTY cap
(PRD Part 11). Every claim was measured on GOAT 2 at `73f75dcf8f` before any change; each fix keeps a before/after
number from the same test. TS slices self-land after a light check; the Rust slice (helper heap caps) goes to the crates desk
after a full review (process/helper change).

| Part | Claim | Verdict | Numbers (same test, before → after) |
|---|---|---|---|
| a | markdown parsing runs on the renderer main thread and causes long tasks while streaming | MEASURED, N/A for a worker | streaming is long-task bound (136 long tasks in 20 s), but markdown parsing is 59 ms and code highlighting 40 ms of 5 s; a worker would move about 2% of the busy time. The cost is the timeline list's forced layout (finding 1) |
| b | diff parsing/highlighting runs on the main thread; opening a 5k-line diff blocks | N/A (already lifted) | 5,000-line diff: load 143 ms with 1 long task (68 ms, patch parse and cache key); opening the file: first lines in 19 ms, 0 long tasks. GOAT 2 already carries GOAT 1's `DiffWorkerPoolProvider.tsx` (`@pierre/diffs` WorkerPoolManager, AST LRU 240) |
| c | renderer heap grows without bound while streaming | MEASURED, bounded | 10 minutes, 72 answers, 331 KB streamed: post-GC heap 63.8 → 77.2 MB in the first minute, then +1.2 MB a minute to 87.9 MB (about 36 bytes per streamed character: the thread log and the markdown element cache, capped at 500,000 characters, `markdownRenderer.ts:28`). No runaway; DOM growth is finding 2 |
| d | helper processes' V8 heap is uncapped | CONFIRMED, FIXED (Rust, crates desk) | engine-helper (one per Cursor/OpenCode/Muse thread), forge-helper, browser-helper started with V8's default ceiling: 2,144 MB for Node 26 here, 4,192 MB for Electron as Node. After: 1,024 / 512 / 512 MB through `--max-old-space-size` before the entry. Idle heaps: 9.1 / 9.6 / 29.6 MB |
| e | running/typing PTYs are evicted | Host: N/A. Renderer: CONFIRMED, FIXED | host evicts only ended terminals past 32 (`crates/goat2-host-terminal/src/terminal/service.rs:49`), as GOAT 1 (`Manager.ts:1441` skips running and agent-busy sessions). Renderer kept 3 drawers (GOAT 1: 10) and evicted a busy one like any other: coming back re-sends its whole history (512 KB demo host, up to 8 MiB real host) over a new subscription and loses the scroll place. After: drawers of threads whose terminal printed or took input in the last 2 minutes stay mounted up to GOAT 1's 10: 0 KB re-sent, no new subscription |

## How it is measured

All in the vitest `browser-perf` project (headless Chromium, Linux VM `cursor`, 4 cores), files in
`apps/web/src/v1/seam/goat2/perf/`:

- `mainThreadProbe.ts`: long tasks (PerformanceObserver `longtask`), a CDP CPU profile grouped by module (markdown,
  diffs, highlight, react, other deps), a Chromium trace of style recalculation and layout with what forced each layout,
  post-GC heap (`HeapProfiler.collectGarbage`, `Runtime.getHeapUsage`).
- `mainThreadStreaming.performance.browser.test.tsx`: the real `App` on the renderer lane's 140-card world
  (`demoPerfThreads.ts`), the open running thread streaming 7 KB markdown answers (prose, list, 40-line TypeScript block,
  table) at 600 characters a second in `text_append` flushes every 25 ms (the host's coalescing, `goat2-host-ws`
  `WsOptions.coalesce`), each answer ending as an `item.completed` assistant message. A screenshot confirmed the
  timeline follows the streamed text.
- `mainThreadDiff.performance.browser.test.tsx`: the Changes tab (lifted v1 DiffPanel over `vcs_diff`/`vcs_patch`)
  warmed with a small diff, then a 5,000-line patch: load until the header shows, then a click to open the file (files open
  collapsed: v1 `diffFilesCollapsed` defaults to true).
- `terminalReturn.performance.browser.test.tsx`: the real terminal drawer on the demo host with 512 KB of output, shown
  again after staying mounted against mounted again after eviction.

Run (production React, as the app ships):
`cd apps/web && NODE_ENV=production pnpm exec vitest run --mode production --project browser-perf --silent=false src/v1/seam/goat2/perf/`.
The heap run: add `VITE_GOAT2_PERF_HEAP_MINUTES=10`. Without `--mode production` React's dev build adds about 600 ms of
element creation per 5 s of streaming.

## Streaming numbers (73f75dcf8f, production React, 25 ms flushes)

| Probe | Result |
|---|---|
| 20 s of streaming | 136 long tasks, 9.0 s in long tasks, p50 63 ms, max 151 ms |
| 5 s trace | main thread busy 4,313 ms; 193 layouts 1,582 ms (1,529 ms forced by LegendList `measureContainersInLayoutEffect`); 343 style recalculations 1,406 ms |
| 5 s CPU profile | `measureContainersInLayoutEffect` 2,884 ms self (forced style and layout), React 258 ms, markdown 59 ms, highlight 40 ms |
| flush every 50 ms (GOAT 1's `CODEX_ASSISTANT_DELTA_FLUSH_INTERVAL_MS`, `CodexAdapterV2.ts:305`) | 181 long tasks against 189 at 25 ms (dev build): the page is saturated either way, so the per-update cost matters, not the rate |

## Findings for other lanes (not built here)

1. **Timeline list forced layout while streaming.** Each streamed update re-renders the streaming row and LegendList's
   `ContainerLayoutCoordinator` measures containers in a layout effect (`offsetHeight`), forcing a style recalculation and
   layout of the page: about 70% of the main thread while an answer streams. GOAT 1 has the same code: the LegendList patch is
   byte-identical (`patches/@legendapp__list@3.3.5.patch`, SHA-256 `48de131f…`). Proposal: measure the streaming row
   with a ResizeObserver (fires only when its size changes, after layout) instead of a forced read per commit, or skip the
   layout-effect measure when the row's text changed without a line wrap. Owner: the timeline/renderer lane; the harness
   above gives the before/after.
2. **Timeline DOM grows with answers.** After 72 completed answers the page held 12,011 elements (1,909 at start), so each
   forced layout gets dearer over a long session. Worth checking LegendList's draw distance and container pool for the
   timeline.
3. **Host text coalescing is 25 ms; GOAT 1 used 50 ms for assistant text and 400 ms for plan text**
   (`CodexAdapterV2.ts:305-308`). Measured above: not the bottleneck while finding 1 stands.

## Changes

- Rust (branch `goat2_perf_workers_heap`, crates desk): `goat2-engine-api::process::node_heap_limit_arg`; engine-helper
  `ENGINE_HELPER_HEAP_MB = 1024` (`HelperLaunch.node_args`, set by the shipped/desktop launch), forge-helper
  `FORGE_HELPER_HEAP_MB = 512`, browser-helper `BROWSER_HELPER_HEAP_MB = 512`. The flag rides on the command line
  because the desktop app's Electron fuses turn `NODE_OPTIONS` off (`set-electron-fuses.ts`); Electron 45 as Node reads it
  (heap limit 396 MB with `--max-old-space-size=300`, 4,192 MB without). Tests: the three production builders put the flag
  before the entry (red on the flagless build: `helper.rs:2127`, `host.rs:2981`, `browser_helper.rs:3037`), and a
  real `node` reads the flag (heap limit between 256 and 512 MB with 256).
- TS (branch `goat2_perf_workers`): `state/terminal.ts` records live terminal output and keystrokes per thread
  (`TERMINAL_ACTIVITY_WINDOW_MS` 2 minutes; a replay on attach does not count); `ChatView.logic.ts`
  `reconcileMountedTerminalThreadIds` keeps those threads' hidden drawers past the 3 up to
  `MAX_HIDDEN_MOUNTED_ACTIVE_TERMINAL_THREADS = 10` (v1's value); `ChatTerminalDrawers.tsx` passes them (adapted lift,
  hash and PROVENANCE updated). `ChatView.terminalRetention.test.ts` red before (3 failures), green after. The perf harness
  above.
- GOAT 1 comparison: v1 ran SDK engines inside its server process and capped only its document-text child
  (`DocumentText.ts:84`, `--max-old-space-size=192` via `NODE_OPTIONS`); GOAT 2's separate helpers get their own ceiling.

## Checks

See the READY/LANDED reports. NOT RUN: macOS numbers (Electron renderer on a Mac, GPU compositing), a live Cursor/OpenCode
session's helper heap under load (no engine credentials on this VM), a Dev app build.

