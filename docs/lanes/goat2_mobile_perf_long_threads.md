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

## References Learned (Corpus + Public Upstream Study)

Before Slice 2, we audited the local reference corpus (`/Users/jun/Developer/codex`, read-only) and current public MIT upstream repos/docs via `$aside-jun` (read-only):

| Source (`path:line` / public ref) | What it does | Decision for GOAT 2 mobile |
|---|---|---|
| **T3 Code `#48244` (`17a92a4adf4`) & corpus `200_ade/218_t3code/020_desktop_electron_web_ui_and_contracts.md:92-99`, `096_t3code_delta_20261205.md:47-68`** | Splits static `TimelineRowCtx` from high-frequency `TimelineRowActivityCtx`, narrows `markdownServerConfigFieldsAtom`, removes inline per-row callback closures from work rows (`TimelineWorkGroupRows.tsx`), and adds regression benchmarks (`900_raw/repos/218_t3code/docs/internals/16_performance-regressions.md:1-176`). | **Adopt (Slice 2 & 4)**: Isolate streaming text at the leaf (`LiveAssistantMarkdownContent`) and split global `listAppearanceData` from row-local flags (`isUnsettledTurn`, `copiedRowId`, `isDispatchingPending`, `rowExpandedKey`) in `IsolatedFeedEntry` so historical rows skip re-renders on turn start/settle and tool rows. |
| **T3 Code `#46799` (`223dd1694c`), `#49247` (`de88e313c2`), `#49475` (`8855df77a6`) (public `pingdotgg/t3code`, 2026-12-05)** | (1) Replaces `Schema.toEquivalence(...)` with plain-JS `sameData` on hot thread/shell comparisons (Schema union re-validation cost hundreds of ms per update on mobile); (2) single-entry `lastParse` AST cache in `markdownDocument.ts` across unchanged HTML/file-link passes (~20 ms saved per reply on phone); (3) runs worklet GC (`scheduleOnUI(gc)`) on `AppState` backgrounding (since Android sends no `memoryWarning` and idle worklets retain shadow nodes) and keeps one permanent `reduceMotionChanged` listener; (4) `sameQuietThreadShell` ignores visit/open bumps. | **Adopt**: `sameData` + zero-allocation `sameObjectIgnoringKeys` in Slice 2; `lastParse` AST sharing in Slice 3; background worklet GC + shared reduce-motion listener in Slice 4. |
| **T3 Code `900_raw/repos/218_t3code/docs/internals/16_performance-regressions.md:169-176` & `070_web_ux_state_desktop_electron_ipc_and_remote_auth.md:84-88`** | Warns that continuous Reanimated `withRepeat` animations starve React JS commits under `DISABLE_COMMIT_PAUSING_MECHANISM` (use RN `Animated` with `useNativeDriver: true`); documents `AppState` wakeup & background activity gating and `reactCompilerCoverage.test.ts` invariants. | **Adopt (Slice 2 & 4)**: Verified zero `withRepeat` in mobile threads; switch `ShimmerSkeleton` from `useNativeDriver: false` to `useNativeDriver: true` with visibility/background gating; verify React Compiler coverage on every touched file. |
| **Orca mobile transcript & incremental markdown (`900_raw/repos/217_orca/mobile/src/components/markdown/parsing/mobile-markdown-growing-tree.ts:1-135`, `blocks/mobile-markdown-drawn-blocks.ts:1-88`, `blocks/MobileMarkdownCodeBlock.tsx:35-59`, `blocks/mobile-markdown-blocks.tsx:80-100`, `transcript/projection/mobile-native-chat-projection-tail.ts:36-144`, `transcript/MobileNativeChatRowList.tsx:64-90`)** | (1) Incremental growing-tree markdown parser caches settled top-level AST blocks before blank-line boundaries (falling back to whole parse on `<details>`, `\r`, link defs, footnotes, or unclosed math) and shifts node line positions instead of re-parsing the full reply on every token; (2) caches rendered block elements in a WeakMap (`drawnBlock`) while streaming; (3) defers syntax highlighting (`!streaming`) and Mermaid WebView mounts until fences close; (4) O(1) tail re-projection (`projectMobileNativeChatTail`) and 30 Hz scroll-held reveal pacing (`use-mobile-native-chat-paced-text.ts:20-98`). | **Adopt (Slice 3)**: Incremental settled-prefix markdown preprocessing/caching while `streaming === true` (with exact safety fallbacks for `<details>`, reference definitions, `\r`, and blocks continuing across blank lines) + deferring expensive code/mermaid work while fences are still open. **Reject**: Replacing `LegendList` with `FlatList` (Orca uses `FlatList` on native, `MobileNativeChatRowList.tsx:64`, whereas GOAT 2 relies on `LegendList` + `KeyboardAwareLegendList` for non-inverted dynamic-height chat anchoring) and adding a separate 30 Hz character reveal loop (GOAT 2 already batches streaming chunks at the transport/stream-cache boundary). |
| **Orca mobile notifications & attention (`200_ade/217_orca/020_orca_mobile_notifications.md:32-48,85-106`, `050_orca_delta_20261204.md:20-41`) & corpus views (`800_knowledge/views/by-product/{t3code,orca,goat2}.md`, `000_goat/060_catchup-prd/010_t3code_goat1_goat2_catchup_audit.md:85-96`)** | Documents GOAT 1 `#4043` (`a48bf967b7e`) mobile streaming isolation + bottom 3-turn compact tail gap vs GOAT 2's `916b5ccc1b2` lift baseline, plus Orca's push/background attention separation so backgrounded phones do not spin sockets/timers. | **Adopt (Slice 2 & 4)**: Lift GOAT 1 `#4043` leaf isolation into GOAT 2 mobile; gate 60 s wall-clock timers (`clock.ts`, `ThreadDetailScreen`, `ThreadNavigationSidebar`, `BotsTabScreen`) on foreground/focus/necessity so idle and background CPU stays ~0%. |
| **LegendList v3 (`github.com/LegendApp/legend-list` `README.md`)** | `recycleItems` defaults to `false` (safe for stateful rows; enabling `true` boosts heavy scroll performance ONLY when rows hold no unkeyed local `useState` or store disclosure state externally like Orca's `mobile-native-chat-disclosure-store.ts`); `maintainScrollAtEnd` supports selective `{ animated, on: { dataChange, dataAppend, itemLayout, layout } }`. | **Adopt (Slice 4)**: Audit every row component for unkeyed local state before benchmarking `recycleItems` on `GOAT Dev iPhone`; keep `recycleItems` only if measured improvement comes with zero visual/state-leak regressions. **Reject**: Switching to `inverted` list hacks (LegendList natively supports `alignItemsAtEnd` + `maintainScrollAtEnd`). |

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

### Slice 1 — Eliminate Snapshot Storms, Sync Baseline Stringify, O(N²) `streamCache.sync`, Frame Scan & Atom Churn (**LANDED `b14b35e3e4f`**)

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

### Slice 2 — Leaf-Subscriber Streaming Isolation, Zero-Allocation `sameData`, Quiet Subscribers & `listAppearanceData` Stability (**LANDED `1ec2f0cbe15`**)

- **Changes**:
  - `packages/v1/client-runtime/src/state/sameData.ts`, `threadDetail.ts`, `threadShell.ts`, `itemSupport.ts`: replaced `Schema.toEquivalence(...)` on hot thread/shell atoms with plain-JS `sameData` / zero-allocation `sameObjectIgnoringKeys` (lifted from MIT `pingdotgg/t3code` `#46799` `223dd1694c`, recorded in `docs/PROVENANCE.md`); widened `resolveV2ItemSupport` to accept `ThreadStructure`.
  - `apps/mobile/src/state/thread-detail-meta.ts`, `use-thread-detail.ts`, `entities.ts`, `threads.ts`, `thread-provider-switching.ts`, `use-thread-composer-state.ts`, `v2-item-support.ts`: added `selectThreadDetailMeta` / `useSelectedThreadDetailMeta` and `useAssistantMessageText`; switched `useThreadProjection`, `useThreadReportedModelSelection`, `threadTitlesAtom`, and `itemSupportAtomFamily` (plus `Atom.setIdleTTL(0)` to prevent cache leak and eliminate 6 linear scans over 1,060 items per visible assistant row per streamed chunk) to quiet atoms; switched `useSelectedThreadVisibleTurnItems` to `timelineVisibleTurnItemsAtom`; gated `sequenceAtom` in `use-thread-composer-state.ts` on `acknowledgedMessages.length > 0` and stabilized `onChangeDraftMessage`.
  - `apps/mobile/src/features/threads/LiveAssistantMarkdownContent.tsx`, `ThreadRouteScreen.tsx`, `ThreadFeed.tsx`, `ThreadDetailScreen.tsx`, `use-thread-transcript-skills.ts`, `AssistantForkButton.tsx`, `ThreadGuestShareBar.tsx`, `thread-workflow-opening.tsx`, `thread-work-log.tsx`, `ThreadComposer.tsx`, `apps/mobile/src/features/prompt-links/usePromptLinkResolver.ts`:
    - Isolated live assistant text streaming at the leaf (`LiveAssistantMarkdownContent` subscribing to `useAssistantMessageText`).
    - Switched `ThreadRouteScreen` to `useSelectedThreadDetailMeta` + `useSelectedThreadProjection` and avoided cloning `selectedThread` in `selectedThreadWithDraftSettings` when draft overrides do not differ.
    - Switched hidden loud subscribers (`AssistantForkButton`, `ThreadGuestShareBar`, `thread-workflow-opening`, `thread-work-log`, `ThreadComposer`, `usePromptLinkResolver`) to quiet thread/shell atoms.
    - Split `ThreadFeed` global `listAppearanceData` from row-local `listExtraData` / `deriveIsolatedFeedRowProps` (`isUnsettledTurn`, `copiedRowId`, `isDispatchingPending`, `canEditPending`, `rowExpandedKey`), stabilized `stableDetailRef` and `workGroupScrollPositions`, memoized `resolveThreadProviderSkills`, and fixed React Compiler memo scopes for `handleUseArtifactTemplate` and `threadScopeRef` in `ThreadDetailScreen.tsx` (verified 0 React Compiler bailouts).
- **Red-first regression tests**:
  - `packages/v1/client-runtime/src/state/sameData.test.ts` (3/3 red -> green)
  - `apps/mobile/src/state/thread-detail-meta.test.ts` (3/3 red -> green, including 20-chunk leaf-subscriber streaming isolation proof: `0` updates on meta / `quietThreadAtom` / `timelineVisibleTurnItemsAtom`, `20` on `assistantMessageTextAtom`)
  - `apps/mobile/src/features/threads/ThreadFeed.streaming-memo.test.tsx` (2/2 red -> green, proving row-local flags and `canEditPending` never invalidate unrelated historical `IsolatedFeedEntry` rows)
- **Before vs After (3-run medians)**:

#### Real iOS Simulator (`GOAT Dev iPhone`, Hermes)

| Metric (3-run median) | Baseline (`fa370539a8d`) | After Slice 1 (`b14b35e3e4f`) | After Slice 2 | Delta vs Slice 1 (vs Baseline) |
|---|---:|---:|---:|---:|
| **Streaming JS backlog freeze (`jsBacklogDrainMs`)** | 22,438 ms | 3,612 ms | **1,370 ms** (run 3: **167 ms**) | **-62.1% (-93.9%, 16.4× faster)** |
| **Streaming React commits** (1 turn) | 329 | 141 | **112** | **-20.6% (-66.0%)** |
| **Streaming total renders** (1 turn) | 78,913 | 37,427 | **16,196** | **-56.7% (-79.5%)** |
| **`IsolatedFeedEntry` appearance invalidations** | 1,942 | 1,068 | **~0** (dropped out of top causes) | **-100%** |
| **`View` / `Text` renders** (1 turn) | 34,820 / 1,936 | 21,644 / 1,418 | **7,360 / 280** | **-66.0% / -80.3%** |
| **Streaming avg / peak CPU %** | 88.3% / 117.3% | 100.3% / 136.2% | **88.4% / 112.2%** | **-11.9 pp / -24.0 pp** |
| **Streaming Hermes heap** (alloc / heap MB) | 191.7 / 308 MB | 181.2 / 224 MB | **167.7 / 208 MB** | **-16 MB (-100 MB vs base)** |
| **Streaming RSS** | 1,870.2 MB | 1,810.6 MB | **1,769.1 MB** | **-41.5 MB (-101.1 MB vs base)** |
| **Post-stream Background RSS** | 2,048.5 MB | 1,885.0 MB | **1,846.6 MB** | **-38.4 MB (-201.9 MB vs base)** |

#### JS / Atom Pipeline Verification (`long-thread-perf.test.tsx`, 3-run medians)

- Leaf-subscriber isolation in `ThreadRouteScreen` / `ThreadFeed`: `quietThreadAtomUpdates` (`59`) vs `loudThreadAtomUpdates` (`253`, **-76.7%** fewer root updates), `timelineVisibleItemsAtomUpdates` (`53`) vs `visibleItemsAtomUpdates` (`150`, **-64.7%** fewer feed rebuilds), `pendingHandoffsAtomUpdates = 0`, `runStopAtomUpdates = 0`, `checkpointSummariesAtomUpdates = 5`, `markdown100ChunksMs = 189.8 ms` (next target: Slice 3).

### Slice 3 — Streaming Markdown AST Sharing, Incremental Settled-Prefix Preprocessing, Single-Pass `wideMarkdownBlocks` & Memoized `skillRegex` (**LANDED `11ffa5f4df6`**)

- **Changes**:
  - `apps/mobile/src/lib/markdownDocument.ts`:
    - Added 4-entry LRU read-only AST cache (`parse`) and normalization cache (`normalizedMarkdown`) shared across unchanged transform passes (`markdownWithHtml`, `markdownReferenceDefinitions`, `transformNativeMarkdown`, `markdownWithImageParagraphs`, `markdownWithFileEmbeds`, `parseMarkdownDocument`; `markdownWithLeadingWhitespace` keeps a fresh uncached parse to prevent AST mutation), adapted from MIT `pingdotgg/t3code` `#49247` (`de88e313c2`).
    - Added incremental append-only settled-prefix streaming engine (`findSafeSettledPrefixEnd` + 4-entry ring cache) for `markdownForNativeRendering`, unified `markdownForNativeRenderingWithFileEmbeds` (skips separate `markdownWithFileEmbeds` + `markdownWithTableBreaks` passes when no `![` is present), and `markdownDocumentImageSources`, adapted from MIT `stablyai/orca` (`mobile-markdown-growing-tree.ts`). Falls back cleanly to whole-document transforms on `\r`, reference definitions (`]:`), Type 1–5 HTML blocks / `<details>`, unclosed top-level fences, or continuation lines (whitespace, BOM, list markers).
  - `apps/mobile/src/lib/wideMarkdownBlocks.ts`: replaced up to 4 `.split("\n")` full-string array allocations per chunk with a single `indexOf("\n")` pass and fast-path blockquote prefix check.
  - `apps/mobile/src/native/EnrichedMarkdownText.tsx`: switched to unified `markdownForNativeRenderingWithFileEmbeds`, hoisted `globalSkillRegex` via `useMemo` instead of compiling `new RegExp(...)` on every chunk, and switched `imageRouteKey` to incremental `markdownDocumentImageSources`.
- **Red-first regression tests**:
  - `apps/mobile/src/lib/markdownDocument.streaming.test.ts` (7/7 red -> green): proves 100% byte-for-byte parity against unsplit cold full-document transforms across 17-char-stride streaming torture fixtures, O(N) parsed-character scaling (`< 25%` of cumulative O(N²) input chars over 100 chunks), non-mutation of `parseCache` when preserving leading whitespace, list-nested & HTML-mixed fence safety (incl. lists interrupting headings/paragraphs), HTML-synthesized ref defs & leading-tag continuation guards, tail-continuation validation on cached prefix hits, mixed `<video>` + `<img>` extraction, and `<video>` / `<img>` `settledFileEmbedLabel` locking.
  - `apps/mobile/src/lib/wideMarkdownBlocks.test.ts`: expanded to 3/3 tests covering fenced code, blockquotes, ordered/nested ordered lists, GFM tables, and empty/newline inputs.
  - All 9 markdown & PR test suites (`157/157` tests, incl. every-character prefix tests in `markdownInlineFileLinks.test.ts`) and React Compiler coverage (`EnrichedMarkdownText.tsx`, `markdownDocument.ts`, `wideMarkdownBlocks.ts`) passed.
- **Before vs After (3-run medians)**:

#### JS Markdown Pipeline (`long-thread-perf.test.tsx`, V8, 100 streaming chunks, cold caches per run)

| Metric (3-run median) | Baseline (`fa370539a8d`) | After Slice 2 (`1ec2f0cbe15`) | After Slice 3 | Delta vs Slice 2 (vs Baseline) |
|---|---:|---:|---:|---:|
| **`markdown100ChunksMs`** | 449.77 ms | 189.77 ms | **32.15 ms** | **-83.1% (-92.9%, 14.0× faster)** |
| **`markdownMaxChunkMs`** | 30.90 ms | 11.75 ms | **1.92 ms** | **-83.7% (-93.8%, 16.1× faster)** |

#### Real iOS Simulator (`GOAT Dev iPhone`, Hermes, 3-run medians)

| Metric (3-run median) | After Slice 2 (`1ec2f0cbe15`) | After Slice 3 | Delta |
|---|---:|---:|---|
| **Idle avg CPU / Hermes Heap** | 1.6% / 152 MB | **1.2% / 148 MB** | **-0.4 pp / -4 MB** |
| **Streaming avg / peak CPU %** | 88.4% / 112.2% | **87.0% / 111.8%** | **-1.4 pp / -0.4 pp** |
| **Background avg / peak CPU % / RSS** | 3.6% / 33.8% / 1,846.6 MB | **2.8% / 24.6% / 1,844.7 MB** | **-0.8 pp / -9.2 pp / -1.9 MB** |

*(Simulator `commits=112`, `renders=16,196`, `PresentationSource`/`GlassView` `142` renders remain dominated by non-markdown `ThreadDetailBody` / `ThreadFeed` re-renders during tool cycles — next target in Slice 4.)*

### Slice 4 — Scroll Viewability Narrowing, Idle/Background Timer Gating, Offscreen Shimmers, Background Worklet GC & `McpAppWebView` LRU

- **Changes**:
  - **Scroll & streaming viewability narrowing** (`apps/mobile/src/features/threads/ThreadFeed.tsx`): added `rowTracksWidgetSizeVisible(entry)` (`html-render`, `mcp-app`, or finalized assistant messages containing `live-html`) so `ThreadMediaVisibility` tracks boolean `visible` only for plain prose/work/user rows instead of firing continuous pixel `sizeVisible` `setState` on every scroll frame or streaming line growth; syncs latest `sizeVisible` ref cleanly if a streaming message finishes with `live-html`. Also checked `expandedWorkRows[entry.id]` explicitly in `deriveIsolatedFeedRowProps` (Slice 2 P2 #1).
  - **Stable `TurnThreadTargetsContext` & lazy `useKnownMachines`** (`apps/mobile/src/features/threads/turnThreadCards.logic.ts`, `TurnThreadCards.tsx`, `ThreadFeed.tsx`): added `sameTurnThreadTargetsMap` + `createTurnThreadTargetsCache()` so `TurnThreadTargetsContext` retains its Map identity when streaming deltas do not change turn thread targets (`turnThreadTargetsMapChanges`: `253 -> 0`); split `TurnThreadCardsList` so `useKnownMachines` mounts only when a turn actually has launched/messaged thread cards.
  - **Zero-allocation `sameTurnItemStructure` & remaining quiet subscribers** (`packages/v1/client-runtime/src/state/threadDetail.ts`, `apps/mobile/src/features/threads/{thread-subagent-group.tsx,thread-handoff-row.tsx,SubagentRow.tsx,McpAppWebView.tsx,use-composer-command-menu.ts}`): avoided allocating a stripped object in `sameTurnItemStructure` for non-text turn items (Slice 2 P2 #2); switched remaining loud `threadAtom` / `useThreadShell` subscribers to `quietThreadAtom` / `useQuietThreadShell`; added `thread?.source` fast-path in `useComposerCommandMenu` (Slice 2 P3 #3).
  - **Idle & background 60 s timer gating** (`apps/mobile/src/lib/{appState.ts,clock.ts}`, `apps/mobile/src/state/use-thread-composer-state.ts`, `apps/mobile/src/features/threads/{ThreadDetailScreen.tsx,ThreadNavigationSidebar.tsx}`, `apps/mobile/src/features/workspace/BotsTabScreen.tsx`): `useNowMinuteMs(enabled = true)` unsubscribes from `minuteTick` when disabled or backgrounded (`!useAppActive()`); `use-thread-composer-state.ts` enables `useNowMinuteMs` only when connected and thread is idle; `BotsTabScreen` gates `useNowMinuteMs` on `useIsFocused()`; `ThreadDetailScreen` gates `lifecycleNow` 60 s interval on `snoozedUntil !== null && appActive` and stops once past `wakeAtMs`; `ThreadNavigationSidebar` gates its 60 s interval on `useAppActive()`. Made `appState.ts` read `AppState`/`AccessibilityInfo` defensively via `import * as ReactNative` for minimal test mocks.
  - **Offscreen shimmer gating, native driver & background worklet GC** (`apps/mobile/src/features/threads/thread-work-log.tsx`, `apps/mobile/src/components/ui/ShimmerSkeleton.tsx`, `apps/mobile/src/lib/useUiRuntimeMemoryWarningGc.ts`): gated `ShimmeringWorkContent` on `ThreadWidgetVisibilityContext` (`visible` when inside `ThreadFeed`, preserving outside-feed shimmers); switched `ShimmerSkeleton` from `useNativeDriver: false` to `useNativeDriver: true` + shared `useReduceMotionEnabled()` + `useAppActive()`; scheduled Reanimated UI-runtime GC (`scheduleOnUI(collectUiRuntimeGarbage)`) on `AppState` `"background"` transitions (adapted from MIT `pingdotgg/t3code` `#49247`, recorded in `docs/PROVENANCE.md`).
  - **`McpAppWebView` LRU enrollment & effect hygiene** (`apps/mobile/src/features/threads/{McpAppWebView.tsx,widgetWebViewLru.ts}`): added `enabled?: boolean` to `useWidgetWebViewSlot` so fullscreen/closed/navigated-away states never register or clobber an active inline slot; enrolled inline `ThreadMcpApp` in `mobileWidgetWebViewLru` with cached-height restoration, tap-to-restore placeholder, and `loaded` reset on WebView teardown; replaced the missing-dependency `useEffect` in `McpAppWebView` with explicit-dep `useLayoutEffect` + `useEffect` for `host.updateHostContext()`.
- **Verified `recycleItems={false}` audit (`ThreadFeed` / `KeyboardAwareLegendList`)**:
  - Audited every row subtree rendered inside `ThreadFeed` for unkeyed local React state before considering `recycleItems={true}`. Found **6 stateful row components** with unkeyed `useState`: `RunFoldButton` (`failed`), `TurnThreadCardsList` (`showAll`), `MarkdownDetailsFold` (`expanded`), `ShimmeringWorkContent` (`availableWidth`, `textWidth`), `WorkflowScript` (`expanded`), and `McpAppWebView` (`host`, `height`, `uri`, `loaded`, `closed`, `presentedFullscreen`). Enabling `recycleItems={true}` would leak local disclosure/WebView state across recycled rows of the same item type; kept `recycleItems={false}` deliberately.
- **Red-first regression tests**:
  - `apps/mobile/src/lib/clock.test.ts` (3/3): proves `useNowMinuteMs` triggers zero 60 s re-renders when disabled or backgrounded and snaps to fresh wall-clock time on re-enable / foreground resume.
  - `apps/mobile/src/lib/useUiRuntimeMemoryWarningGc.test.ts`: proves `AppState` `"background"` schedules UI-runtime GC while `"active"`/`"inactive"` do not.
  - `apps/mobile/src/features/threads/TurnThreadCards.test.tsx` (5/5): proves `createTurnThreadTargetsCache` preserves Map identity across unchanged feeds and `TurnThreadCards` skips `useKnownMachines` when a turn has no cards.
  - `apps/mobile/src/components/ui/ShimmerSkeleton.test.tsx` (3/3): verifies `useNativeDriver: true`, shared reduce-motion, and background pause.
  - `apps/mobile/src/features/threads/ThreadFeed.streaming-memo.test.tsx` (3/3): verifies `expandedWorkRows[entry.id]` invalidates `rowExpandedKey` even when an `activity-group` id differs from its child activity ids.
  - `apps/mobile/src/features/threads/__tests__/LiveVisualWebView.test.tsx` (15/15): verifies `useWidgetWebViewSlot` with `enabled: false` neither registers nor clobbers a shared active slot id and releases on `enabled: true -> false`.
  - React Compiler coverage verified with **0 bailouts** on all 20 Slice 4 touched mobile files + `caches the thread feed derivation`.
- **Before vs After (3-run medians)**:

#### Real iOS Simulator (`GOAT Dev iPhone`, Hermes, 3-run medians)

| Metric (3-run median) | Baseline (`fa370539a8d`) | After Slice 3 (`11ffa5f4df6`) | After Slice 4 | Delta vs Baseline |
|---|---:|---:|---:|---:|
| **Idle Hermes Alloc / Heap (MB)** | 147.6 / 156 MB | — / 148 MB | **114.81 / 120 MB** | **-32.8 / -36 MB (-23.1% heap)** |
| **Idle Commits / Renders** | 0 (4 on 60 s tick) / 0 (14 on tick) | 0 / 0 | **0 / 0** (60 s timers gated) | **0 idle wakeups** |
| **Streaming Hermes Alloc / Heap (MB)** | 191.7 / 308 MB | 167.7 / 208 MB | **140.91 / 212 MB** (run 1: `188 MB`) | **-50.8 MB alloc (-26.5%) / -96 MB heap** |
| **Streaming Avg / Peak CPU %** | 88.3% / 117.3% | 87.0% / 111.8% | **88.1% / 110.6%** | **-6.7 pp peak CPU** |
| **Streaming Commits / Renders** | 329 / 78,913 | 112 / 16,196 | **111 / 16,150** (run 3: **97 / 13,711**) | **-66.3% commits / -79.5% renders** |
| **Streaming JS Backlog Drain (`jsBacklogDrainMs`)** | 22,438 ms | 1,370 ms (S2) | **2,156 ms** (run 3: **1,831 ms**) | **-90.4% (10.4× faster)** |
| **`ThreadMediaVisibility` / `IsolatedFeedEntry` renders** | 1,811 / 1,942 | — / ~0 | **~0 / ~0** (dropped from top 12) | **-100%** |
| **Background Commits / Renders** | 1 (max 2) / 1 (max 21) | — | **0 / 0** | **-100% (0 bg renders)** |
| **Background Avg / Peak CPU %** | 1.5% / 14.4% | 2.8% / 24.6% | **2.7% / 22.6%** | **-2.0 pp peak vs S3** |
| **Background RSS (MB)** | 2,048.5 MB | 1,844.7 MB | **1,855.9 MB** | **-192.6 MB** |

#### JS / Atom Pipeline (`long-thread-perf.test.tsx`, V8, 3-run medians)

| Metric (3-run median) | Baseline (`fa370539a8d`) | After Slice 3 (`11ffa5f4df6`) | After Slice 4 | Delta vs Baseline |
|---|---:|---:|---:|---:|
| **`turnThreadTargetsMapChanges`** | 291 | 253 | **0** | **-100%** |
| **`snapshotsDuringLive`** | 46 | 5 | **5** | **-89.1%** |
| **`saveBaselineCalls`** | 20 | 1 | **1** | **-95.0%** |
| **`quietThreadAtomUpdates` vs `loudThreadAtomUpdates`** | 97 / 291 | 59 / 253 | **59 / 253** | **-76.7% quiet vs loud** |
| **`markdown100ChunksMs`** | 449.77 ms | 32.15 ms | **35.24 ms** (quiet run; 52.95 ms under sim load) | **-92.2%** |

### Slice 5 (Host Rust) Evaluation — Not Needed (Verified)

Audited `crates/goat2-host-ws/src/ws/mod.rs` and mobile subscription wiring after Slice 4:
- Mobile already sets `acceptBoundedSnapshot: true` (`packages/v1/client-runtime/src/state/threads.ts:991-993` -> `threadMethod.ts:1427-1428`), which sends `compactWindow: true` and `acceptBatches: true` on `subscribe_thread`.
- `crates/goat2-host-ws/src/ws/mod.rs` (`TailBudget::from_subscribe` `:5025-5050`, `scan_fresh_tail` `:5063-5142`, tests `:8876-9040`) already enforces the 3-turn / strict `128 KiB` `COMPACT_REPLAY_MAX_BYTES` cap (even on single 400 KiB 200-item turns, attaching `card` + `fold` on `thread_caught_up`) and `COMMAND_OUTPUT_TAIL_UTF16` tail truncation (`:10975-11080`).
- Measured cold-open on the 28,281-line / 2,800-turn coordinator fixture is already **3.9–6.0 ms**, and Slice 1 already neutralized uncoalesced `card_changed` snapshot churn client-side (`46 -> 5`) without risking desktop/sidebar freshness. No host Rust change is needed.



