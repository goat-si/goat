# Lane `goat2_mobile_perf_long_threads` — Mobile Long-Thread Performance & Thermal Relief

- **Branch**: `goat2_mobile_perf_long_threads` (base `fa370539a8d`)
- **Owner request (2026-12-06)**: Keep the phone app smooth and cool on coordinator-scale long threads (~28,000+ timeline lines, thousands of runs/items, many tool rows, images, live tool activity while streaming).
- **Host / Simulator**: `juns-MacBook-Pro` (Apple Silicon), shared iOS Simulator `GOAT Dev iPhone` (`GOAT2Dev.app` built once to `~/.cache/goat2/derived/goat2_mobile_perf_long_threads`, reused via `--no-install` thereafter). Physical iPhone checked via `xcrun devicectl list devices`: currently `unavailable`.
- **Lane boundaries (confirmed)**:
  - `goat2_chat_media_parity` (`thr_3e5a4b5bd4b142aa950d674032d15bd4`): owns chat image/video rendering (`ThreadMarkdownImage`, `ThreadMarkdownVideo`, attachments, lightbox, aspect-ratio placeholders, decode/lazy-loading).
  - `goat2_mobile_live_view` (`thr_41b0bedd97234f579e8abb3064032206`): owns phone live-view (browser + CUA); S1 landed at `f212607ef7c` (live snapshot ordering for `screen_cell`, `threadStreamCache.ts` unchanged).
  - `goat2_mobile_perf_long_threads` (this lane): owns thread stream/projection performance, list virtualization & streaming isolation, markdown JS-thread cost, scroll churn, idle/background timers, offscreen animations, and WebView LRU gaps.

## Synthetic Coordinator-Scale Replay Fixture (Zero Private Content)

- **Fixture**: `packages/v1/client-runtime/src/goat2/testing/longThreadFixture.ts`
- **Shape**: modeled structurally after coordinator thread scale (`28,281` log lines, `2,800` turns, checkpoints every 10 turns, reasoning + 3 tool rows per turn, rich markdown with fenced code blocks, inline file paths, HTML tags, GFM tables, image refs, and `20` active child cards).
- **Live streaming workload (1 coordinator turn)**: `15` tool start/output/complete cycles with realistic uncoalesced host `card_changed` frames per persisted line, `100` markdown `text_append` chunks at 25 ms intervals, `20` running child `card_changed` updates, and `4` `thread_usage` frames.
- **Reproducible benchmarks**:
  1. **JS / React / Jotai-Atom Pipeline Harness (3-run medians)**:
     `GOAT2_LONG_THREAD_PERF=1 pnpm --filter @goat/mobile exec vp test run src/features/threads/long-thread-perf.test.tsx`
     (replays `28,281`-line thread, cold open + 15 older pages = `1,530` lines / `1,060` turn items loaded + 1 full live turn + 100-chunk streaming markdown transform).
  2. **Real iOS Simulator (`GOAT Dev iPhone`, Hermes, 3-run medians)**:
     `bash ~/.cache/goat2/scratch/goat2_mobile_perf_long_threads/run-sim-bench.sh --no-install`
     (loads `120` turns / `~1,212` lines into real `GOAT2Dev.app` over local WebSocket replay server, then runs 3× 6 s Idle, 3× 1-turn Active Streaming with rAF FPS / long tasks / JS backlog drain / React commits & renders / native CPU% & RSS / Hermes heap, and 3× 6 s Backgrounded).

## Baseline Measurements (`fa370539a8d`, 3-Run Medians)

### A. Real iOS Simulator (`GOAT Dev iPhone`, Hermes)

| Scenario (3-run median) | Avg CPU % | Peak CPU % | RSS (MB) | Hermes Alloc / Heap (MB) | JS FPS | JS Backlog Drain (ms) | React Commits | Total Renders |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| **Idle** (6 s, open long thread) | 1.5% | 1.6% | 1,728.3 | 147.6 / 156 | — (no rAF) | — | 0 (4 on 60 s tick) | 0 (14 on 60 s tick) |
| **Streaming** (1 turn: 15 tools + 100 text chunks + 20 child cards + 4 usage) | **88.3%** | **117.3%** | **1,870.2** | **191.7 / 308** | **0.0** | **22,438 ms** | **329** | **78,913** |
| **Background** (6 s, app in background) | 1.5% | 14.4% | 2,048.5 | — | — | — | 1 (max 2) | 1 (max 21) |

- **Top rendered components during 1 streaming turn (run 2)**: `View` (34,820; 7,120 mounts), `AnimatedComponent(View)` (4,607), `Pressable` (2,086), `PositionViewState2` (1,969), `IsolatedFeedEntry` (1,942), `Text` (1,936), `Container2` (1,812), `ThreadMediaVisibility` (1,811), `DisclosureRow` (1,783), `MessageImageGalleryScope` (1,783), `ThreadFeedMessageFrame` (1,783).
- **Diagnosis**: A single 3-second streaming turn freezes the Hermes JS thread solid for **22.4 seconds** (`0.0 FPS`, `88.3%–117.3%` CPU, `329` commits, `78,913` renders, heap surging `+152 MB` to `308–356 MB`).

### B. JS / Atom / Markdown Pipeline Benchmark (V8, 3-Run Medians)

| Metric | Baseline (`fa370539a8d`) |
|---|---:|
| `coldOpenMs` | 8.83 ms |
| `pageBackMs` (15 pages -> 1,530 lines / 1,060 items) | 501.71 ms |
| `liveStreamMs` (1 coordinator turn) | **3,927.1 ms** |
| `snapshotsDuringLive` | **46** |
| `directEventsDuringLive` | 245 |
| `saveBaselineCalls` / `saveBaselineMs` | 20 / **50.7 ms** |
| `loudThreadAtomUpdates` / `quietThreadAtomUpdates` | **291** / **97** |
| `visibleItemsAtomUpdates` / `timelineVisibleItemsAtomUpdates` | **191** / **94** |
| `checkpointSummariesAtomUpdates` / `sequenceAtomUpdates` | **46** / **291** |
| `feedDerivationMs` | **491.4 ms** |
| `turnThreadTargetsMapChanges` | **291** |
| `markdown100ChunksMs` / `markdownMaxChunkMs` | **449.77 ms** / **30.9 ms** |

## Ranked Root Causes & Slice Plan

1. **Slice 1 (TS-only, self-land) — Eliminate Snapshot Storms, Sync Baseline Stringify, O(N²) `streamCache.sync`, Frame Scan, & Atom Churn**:
   - `threadRegistry.ts` / `threadMethod.ts`: ignore own-thread `appliedSeq`/`latestAnswerExcerpt` churn when overlays and active-run status are unchanged; ignore `latestAnswerExcerpt` churn on running child cards (only read on terminal subagents); project `thread_usage` incrementally via O(1) `provider-thread.updated`.
   - `threadMethod.ts` / `apps/mobile/src/connection/runtime.ts`: throttle `saveBaseline` via `makePersistThrottle(2_000)` + fast lower-bound size check before `JSON.stringify`.
   - `threadStreamCache.ts`: replace O(N×M) `findProjectedMessage` inside `sync` with O(N+M) Map lookup; avoid re-running full `Schema.decodeUnknownSync(OrchestrationV2DomainEvent)` on already-validated items/messages in `threadMethod.ts`.
   - `wire.ts`: fast-path `data.length * 3 <= MAX_BYTES` before char-by-char `utf8ByteLength`.
   - `orchestrationV2Projection.ts` / `threadDetail.ts`: use `replaceProjectionArrayItem` for `message.updated` (O(1) `sameProjectionArray`); move `queueWorkflow`, `runStop`, `queuedCount`, `checkpointSummaries`, `pendingRequests`, and `pendingHandoffs` atoms onto `quietThreadAtomFamily`.
2. **Slice 2 (TS-only, self-land) — Lift GOAT 1 (`a48bf967b7e`, #4043) Leaf-Subscriber Streaming Isolation + Settle Overlay to Mobile**:
   - Wire `selectThreadDetailMeta` / `useSelectedThreadDetailMeta`, `quietThreadAtom`, `timelineVisibleTurnItemsAtom`, `useAssistantMessageText` + `LiveAssistantMarkdownContent`, quiet `useThreadReportedModelSelection` / `threadTitlesAtom`, gated `sequenceAtom` in `use-thread-composer-state.ts`, and `ThreadFeedStatusOverlay`.
3. **Slice 3 (TS-only, self-land) — Eliminate O(L²) Multi-Pass `remark-parse` on Streaming Markdown**:
   - Share parsed AST across unchanged transforms in `markdownDocument.ts`; cache completed top-level markdown blocks while streaming so each 100 ms chunk parses only the active trailing block; optimize `wideMarkdownBlocks.ts` single-pass scan and memoize `skillRegex`.
4. **Slice 4 (TS-only, self-land) — Scroll Viewability Churn, Idle/Background Timers, Offscreen Shimmers, `McpAppWebView` LRU & `recycleItems` Evaluation**:
   - Narrow `ThreadMediaVisibility` so plain rows don't `setState` at 60 Hz on pixel scroll; hoist `workGroupScrollPositions` to `useRef`; stabilize `TurnThreadTargetsContext`; move `useKnownMachines` behind non-empty targets; isolate `unsettledTurnId`/`copiedRowId` out of `listAppearanceData`.
   - Gate `ThreadDetailScreen` `lifecycleNow` timer, `use-thread-composer-state` `useNowMinuteMs`, and `ThreadNavigationSidebar` 60 s clock on necessity / foreground focus.
   - Gate `ShimmeringWorkContent` on viewport visibility (`ThreadMediaVisibleContext`); switch `ShimmerSkeleton` to native driver + visibility gating + shared reduce-motion; wire `McpAppWebView` into `widgetWebViewLru.ts` and fix missing `useEffect` deps; benchmark `recycleItems`.
5. **Slice 5 (Host Rust, full review -> Desk B if still needed)**:
   - Bound compact mobile replay by item count / server-side deferred-work folding in `crates/goat2-host-ws/src/ws/mod.rs`.

## Slice Results

### Slice 1 — Eliminate Snapshot Storms, Sync Baseline Stringify, O(N²) `streamCache.sync`, Frame Scan & Atom Churn

- **Changes**:
  - `packages/v1/client-runtime/src/goat2/threadRegistry.ts`: ignore `latestAnswerExcerpt` churn on running child cards (only read on terminal subagents); narrow `ownCardViewEqual` to projection-relevant fields with fast `goalEqual`.
  - `packages/v1/client-runtime/src/goat2/threadMethod.ts`: filter `onGoat2ThreadCardChange` via `ownCardAffectsProjection(lastProjectedOwnCard, nextCard, state)` so routine `appliedSeq`/excerpt updates during an active run trigger zero snapshots while overlays (`fenced`, `startHold`, `runStop`, `goal`, card-ahead-of-log `activeRunId` when idle) still emit immediately; project `thread_usage` via O(1) `provider-thread.updated`; construct direct `OrchestrationV2DomainEvent` payloads without redundant `Schema.decodeUnknownSync` on already-validated items/messages; throttle persisted cursor+baseline writes with `makePersistThrottle(2_000)` + flush on close.
  - `packages/v1/client-runtime/src/goat2/threadStreamCache.ts`: replace O(N×M) `findProjectedMessage` scan inside `sync` with an O(N+M) Map lookup; add `projectThreadUsage` for O(1) usage updates.
  - `packages/v1/client-runtime/src/goat2/wire.ts`: O(1) `data.length * 3 <= MAX_BYTES` fast-path before char-by-char `utf8ByteLength` on inbound/outbound frames.
  - `packages/v1/client-runtime/src/state/orchestrationV2Projection.ts` & `threadDetail.ts`: use `replaceProjectionArrayItem` for `message.updated` (O(1) `sameProjectionArray`); move `queueWorkflow`, `runStop`, `startHold`, `queuedCount`, `turnSubagents`, `checkpointSummaries`, `pendingRequests`, and `pendingHandoffs` atoms onto `quietThreadAtomFamily`.
  - `apps/mobile/src/connection/runtime.ts`: conservative lower-bound byte check skips synchronous `JSON.stringify` + `utf8ByteLength` + LRU index re-parses for oversized thread baselines (`> 256 KiB`) while still clearing stale cursor/baseline keys.
- **Red-first regression tests**: `packages/v1/client-runtime/src/goat2/threadStreamPerf.test.ts` (3/3 red -> green) and `apps/mobile/src/connection/runtime.test.ts` (red -> green).
- **Before vs After (3-run medians)**:

#### Real iOS Simulator (`GOAT Dev iPhone`, Hermes)

| Metric (3-run median) | Baseline (`fa370539a8d`) | After Slice 1 | Delta |
|---|---:|---:|---:|
| **Streaming JS backlog freeze (`jsBacklogDrainMs`)** | 22,438 ms | **3,612 ms** | **-83.9% (6.2× faster)** |
| **Streaming React commits** (1 turn) | 329 | **141** | **-57.1%** |
| **Streaming total renders** (1 turn) | 78,913 | **37,427** | **-52.6%** |
| **Streaming Hermes heap** (alloc / heap MB) | 191.7 / 308 MB | **181.2 / 224 MB** | **-84 MB heap (-27.3%)** |
| **Streaming RSS** | 1,870.2 MB | **1,810.6 MB** | **-59.6 MB** |
| **Post-stream Background RSS** | 2,048.5 MB | **1,885.0 MB** | **-163.5 MB** |
| **Idle avg CPU / RSS / Heap** | 1.5% / 1,728.3 MB / 156 MB | **1.2% / 1,697.7 MB / 144 MB** | **improved** |

*(Note: during the 3 s active streaming window itself, CPU remains ~99% and FPS ~0 because `apps/mobile` still cascades ~100 streamed markdown chunks through `ThreadRouteScreen` -> `ThreadDetailScreen` -> `ThreadFeed` -> `IsolatedFeedEntry` (`appearanceKey` invalidated 1,068 times) — the exact target of Slice 2.)*

#### JS / Atom Pipeline Benchmark (V8, 3-run medians)

| Metric | Baseline (`fa370539a8d`) | After Slice 1 | Delta |
|---|---:|---:|---:|
| `coldOpenMs` | 8.83 ms | **3.94 ms** | **-55.4%** |
| `pageBackMs` (15 pages -> 1,530 lines) | 501.71 ms | **190.09 ms** | **-62.1% (2.6×)** |
| `liveStreamMs` (1 coordinator turn) | 3,927.1 ms | **776.6 ms** | **-80.2% (5.1×)** |
| `snapshotsDuringLive` | 46 | **5** | **-89.1%** |
| `saveBaselineCalls` / `saveBaselineMs` | 20 / 50.7 ms | **1 / 2.0 ms** | **-96.1%** |
| `quietThreadAtomUpdates` | 97 | **59** | **-39.2%** |
| `timelineVisibleItemsAtomUpdates` | 94 | **53** | **-43.6%** |
| `checkpointSummariesAtomUpdates` | 46 | **5** | **-89.1%** |
| `feedDerivationMs` | 491.4 ms | **144.6 ms** | **-70.6% (3.4×)** |

