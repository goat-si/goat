# Mobile Optimization Track #1: render isolation, stream frame coalescing, idle discipline

## Goal

GOAT Mobile keeps 60 fps while agents stream: a streamed delta re-renders only the leaf it changes, deltas that
arrive in separate JS tasks within one frame reach React in one commit, Home and timeline rows that did not change
do not re-render, and clocks, polls and loops stop while the app is not active. Every win is proven with
deterministic render or call counts (no wall clock), red first. Scope: `apps/mobile/src` only; `packages/v1/**`,
`apps/mobile/index.ts`, `deferredAppRoot.tsx` (PR #5142) and the Pool cards (PR #5145) untouched.

## Baseline & Audit Evidence

Baseline `f847896944` (`origin/goat2`, 2026-12-11). Prior lanes already landed quiet shells, held reasoning
text, composer compiler bailouts and work-log `extraData` (`2026-12-10-iphone-120fps-whole-app-perf.md`) and outbox
and Bot Home selectors (`2026-12-10-mobile-overnight-perf-hygiene.md`); this track starts from what they left.

Ingestion path (inferred from code): native Pen batches inbound frames per socket in 2 ms windows and delivers each
batch in one JS task (`apps/mobile/modules/goat-pen/ios/InboundBatcher.swift`, `modules/goat-pen/index.ts`
`onSocketMessages`); the client runtime flushes streamed text per open thread every 100 ms
(`TEXT_APPEND_BATCH_MS`, `packages/v1/client-runtime/src/goat2/threadMethod.ts`); the host coalesces card pushes
per connection every 300 ms (`PHONE_PUSH_COALESCE_MS`, `packages/goat2-client/src/cardSync.ts`). React already
batches updates made in one task, so the remaining waste was several tasks (socket batches of different sockets,
per-thread text flushes, card pushes, Effect scheduler hops) each committing within one frame.

React Compiler compiles every mobile module (`src/reactCompilerCoverage.test.ts`), so hand memoizing inline
callbacks and styles brought nothing measurable; the wins below are subscription and identity changes.

## Changes and measured counts (observed, deterministic tests)

| Area | Change | Before -> after | Proof (red commit -> fix) |
|---|---|---|---|
| Stream coalescing | `useFrameAtomValue` (`src/state/use-frame-atom-value.ts`) for the streamed render leaves `useAssistantMessageText`, `useReasoningText`, `useQuietThreadShells`, `useQuietThreadShell` (`src/state/entities.ts`) and the visible turn items (`src/state/use-thread-detail.ts`): on the app registry an atom's own changes reach those components once per animation frame | 3 assistant rows streamed by 3 tasks: 3 commits -> 1 per frame; a reasoning delta plus a Home shell update: 2 -> 1 | `src/state/streaming-frame-commits.test.tsx`: `dd9f8d1616` -> `4fb3266360` |
| Writes stay immediate | `appAtomRegistry` (`src/state/frame-aware-registry.ts`): an explicit set/update/modify/refresh/reset first delivers the waiting leaf updates, then notifies at once | typed write with a streamed delta waiting: 2 commits -> 1, no frame wait | same test file; `src/state/frame-aware-registry.test.ts` (order, latest value, unsubscribe, errors, dispose) |
| Markdown | completed folds of a streaming reply memoized (`AssistantMarkdownBlocks.tsx`, `AssistantMarkdownContent.tsx`); a late reference definition still updates the prefix | completed fold renders over 2 tail updates: 3 -> 1 | `AssistantMarkdownBlocks.render-isolation.test.tsx`: `2abddfced6`, `87599f7c09` -> `cafa0c1f6c` |
| Timeline rows | `thread-feed/useStableFeedRows.ts` reuses a message row whose complete data is unchanged when tool progress rebuilds the visible items | 30 historical messages, inner row output per update: 1 each -> 0; a changed message still re-renders | `ThreadFeed.render-isolation.test.tsx`: `e30cfbf1cb` -> `45ef70433e` |
| Composer | `memo(ThreadComposer)` with latest-ref callbacks (`useStableComposerEvent.ts`) in `ThreadDetailScreen.tsx` | composer renders per tool-progress update: 1 -> 0; latest handler still called | `ThreadDetailScreen.render-isolation.test.tsx`: `c2743f5899` -> `0ad1783a16`, `573a6c4af9` |
| Home rows | characterization: one running thread's preview/updatedAt change | 1 of 20 rows renders, 19 render 0 times (already optimal) | `src/features/home/HomeList.render-isolation.test.tsx` (`2491ed12ec`) |
| Idle: widget | usage widget refresh interval stops while backgrounded or disabled | background timers: 1 -> 0 | `widgets/useSubscriptionUsage.test.tsx`: `daaf653d36` -> `d0d5dad8c6` |
| Idle: relative times | `components/RelativeTime.tsx` stops its timer while inactive, refreshes on return | inactive timers: 1 -> 0 | `RelativeTime.idle.test.tsx`: `2c001ed992` -> `68821251c5` |
| Idle: offline age | `features/connection/useOfflineSnapshotAge.ts` | inactive timers: 2 -> 0 | `useOfflineSnapshotAge.idle.test.tsx`: `f1da785030` -> `56a3972316` |
| Idle: Hub clock | `SettingsHubNodesRouteScreen.tsx` minute clock moved to `useFocusedForegroundInterval` | backgrounded clock cleared: 0 clears -> cleared | `SettingsHubNodesRouteScreen.idle.test.tsx`: `cbd8107a6d` -> `2c82b5bfa9` |

Idle inventory (observed by reading code at `f847896944`; tests named above where changed):

| Item | Decision |
|---|---|
| `components/ui/ShimmerSkeleton.tsx` pulse loop | already correct: stops when inactive or reduce motion |
| work shimmer (`thread-work-log.tsx`), `use-visible-second-clock.ts` | already correct: active, focus and row visibility |
| video playback (`lib/useMediaVideoPlayback.ts`) | already correct: focus, visibility and AppState pause |
| GOAT Bot loops (`MobileBotActiveWorkPill`, `MobileBotLiveStatusFooter`, `GoatBotConnectionSweep`) | already gated on app active, motion and in-view; `GoatBotFace.tsx` left to PR #5085 |
| widget WebViews (`widgetWebViewLru.ts`) | background active limit 0 |
| `WorkspaceRootScreen.tsx` 300 ms showcase poll | preview/demo builds only (`isMobilePreviewDemoAllowed`) |
| `SettingsScheduledTasksRouteScreen.tsx` minute clock | already focus scoped and refreshed on return; left (touched by PRs #5149, #5118) |
| Home and sidebar minute clocks | focus scoped; the per-row minute tick is kept, see Decisions |

## Decisions

- Coalesce at the render leaves, not the whole React tree. A first version gave React a frame-deferred registry
  through `RegistryContext`; review round 1 found that background services read the registry from that context
  (`features/agent-awareness/notificationNavigation.ts` -> `startMobileBotAttention`,
  `startMobileNotificationDismissSync`; `executeAtomQuery` through `AtomRegistry.getResult`) and would stall while
  rAF is paused in the background, and could miss intermediate values. `AppProviders` keeps the synchronous registry;
  only `useFrameAtomValue` subscribes through the frame view (`f130a55c88`).
- Latency bound: a streamed update reaches the screen at most one frame later than before; writes made through the
  registry (typing, taps, optimistic state) render at once. While backgrounded no frame fires, so streamed leaves do not
  render until return; services and non-React subscribers are unaffected.
- The Home minute tick still re-renders mounted snoozable rows (measured 20 of 20, once a minute): every row menu is a
  prebuilt native `MenuView` and duration snooze presets show minute-resolution wake times
  (`packages/v1/client-runtime/src/state/threadSettled.ts` `resolveSnoozePresets`), so skipping the tick would show
  stale times. About 20 row renders per minute is outside the frame budget concern.
- No LegendList prop changes: no measurement showed a win.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat/04276f24` | Mobile Opt #1 lead (Opus 5.5) with gpt-6.1-terra high workers S1-S3 | `apps/mobile/src`, this devlog | see the PR head (2026-12-11), not merged |

## Verification Proofs

Observed on `219821f015` (code head; this devlog commit adds only this file):

- `pnpm --dir apps/mobile test`: 910 of 910 files, 8524 tests passed, 1 skipped (includes `reactCompilerCoverage`
  and `hermesRuntimeSafety`).
- `pnpm --filter @goat2/client test`: 142 files, 1476 tests passed.
- `pnpm -r --workspace-concurrency=1 typecheck`: exit 0.
- `pnpm check:ratchets`: exit 0. `pnpm check:parity`: 0 findings. `pnpm check:i18n`: 9 languages, 0 problems.
- `node scripts/check-discipline.ts f847896944 HEAD`: 0 findings.
- Red runs (observed before each fix): stream leaves 3 vs 0, 2 vs 0, 2 vs 1 commits; the other red counts are in the table.
- Review: gpt-6.1-terra high. Round 1 on `a4261b7cac`: NO-GO, P1 services behind `RegistryContext` stall while
  backgrounded, P2 a throwing waiting subscriber cost a write; both fixed in `f130a55c88`. Round 2 on `219821f015`:
  GO, 0 P0/P1; one P2 (below).

NOT RUN: physical iPhone frame-time trace (Instruments); Android emulator pass; goat2-host-device tests and cargo (no
Rust change; not allowed on this machine); CPU cost of `useStableFeedRows` value comparison on Hermes.

## Open Gaps

1. P2 (review round 2): the Hub settings clock uses `useFocusedForegroundInterval`, which by design counts the iOS
   transient inactive state as foreground (`src/lib/appState.ts`), so Control Center keeps its minute tick. Next step:
   decide app-wide whether minute clocks should follow `useAppActive`, then switch the helper once.
2. P3: tool progress still rebuilds `timelineVisibleTurnItemsAtom` in `packages/v1` (only streamed text is held);
   mobile now reuses unchanged rows, but the derivation runs per update. Moving the hold upstream belongs to the
   `packages/v1` owners or the @goat2/client cut.
3. P3: measure `useStableFeedRows` on a 1,000-message thread on device before extending it beyond message rows.
