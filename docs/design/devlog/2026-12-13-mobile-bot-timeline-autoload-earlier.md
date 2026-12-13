# Mobile GOAT Bot timeline top-edge auto-load for earlier activity

## Goal
Reaching, overscrolling, or re-dragging the top edge of a mobile GOAT Bot chat (`apps/mobile`) automatically loads earlier activity (with deduplication, loading spinner, and scroll-position preservation via `maintainVisibleContentPosition`), instead of stalling on the `Load earlier activity` (`이전 활동 불러오기`) button until manually tapped.

## Baseline & Audit Evidence
- Baseline commit: `40f22ea4d87` (2026-12-13)
- Reported by owner on TestFlight `1.0.0` (build `29952223`): in a bot chat (`셔플`), scrolling up works normally, but reaching the top limit and continuing to drag/overscroll upward does not auto-load earlier activity; only tapping `이전 활동 불러오기` loads it.
- GitHub issue: `#5861` (`봇 타임라인 상단에서 이전 활동이 자동으로 로드되지 않음`).
- Code audit (`file:line` on `40f22ea4d87`):
  1. `apps/mobile/src/features/goat-bot/GoatBotScreen.tsx:194-197, 1040-1046`: `pullRefresh` was not gated with `conversationStartLoaded(historyControls)` (unlike `apps/mobile/src/features/threads/ThreadFeed.tsx:708`), leaving `UIRefreshControl` attached to steal top overscroll pulls while `hasMoreHistory` was true.
  2. `apps/mobile/src/features/goat-bot/useGoatBotEarlierHistory.ts:55-96` + `apps/mobile/src/features/threads/thread-feed-landing.ts:97-112` + `apps/mobile/src/features/goat-bot/goatBotListEnd.ts:13-21`: bot chats filter tool/task rows so initial tails often have `contentHeight <= viewportHeight` or `contentHeight <= viewportHeight * 1.1` (keeping `atEnd === true` even at `offsetY <= 0`). Both `followsEnd: atEnd` and `contentLength <= scrollLength` blocked `shouldAutoLoadEarlierHistory` even on intentional top overscroll.
  3. `apps/mobile/src/features/goat-bot/useGoatBotEarlierHistory.ts:44-115`:
     - `onScrollEndDrag` disarmed `armed = false` immediately before `onMomentumScrollBegin`, dropping upward flicks crossing the top threshold during drag-to-momentum handoff.
     - `lastPageKey` was never cleared when `controls.loading` transitioned `true -> false` without error, permanently locking out future drags if a load was interrupted/busy or returned without advancing `cursor`.
     - Triggering `loadEarlier()` or short-list top overscroll did not set `readingAboveEnd = true` (and guard it while loading), leaving `maintainScrollAtEnd` enabled and `maintainVisibleContentPosition` disabled during prepend.
     - `topInset` (`feedTopOverlayOffset`) was not added to `offsetY` when checking top distance/overscroll under transparent iOS headers.
  4. `apps/mobile/src/features/goat-bot/GoatBotNativeFeed.tsx:378-395` + `apps/mobile/src/features/goat-bot/GoatBotScreen.tsx:793-826`: when `mobile.feedBot = "native"`, `GoatBotNativeFeed` rendered `ThreadFeedLoadEarlierControl` as a static sibling above `GoatThreadFeedView` (pinned at the top even when scrolled to the bottom) with no scroll-up auto-load, unlike `apps/mobile/src/features/threads/ThreadFeedNativeAdapter.tsx:293-294`.

## Decisions
- Gate `GoatBotScreen` `pullRefresh` on `conversationStartLoaded(historyControls)` while keeping `alwaysBounceVertical` unconditionally enabled so short lists can still overscroll upward on iOS.
- Keep `ThreadFeedLoadEarlierControl` as the quiet fallback / Retry / loading spinner header (matching `ThreadFeed` and `ThreadFeedSyncAndPaging.test.tsx`).
- Bridge `onScrollEndDrag` -> `onMomentumScrollBegin` with a 160 ms settle window (`USER_SCROLL_SETTLE_MS`), allow intentional upward top pulls (`>= 16 pt` overscroll on short chats, or dragging to `effectiveOffsetY <= 0` on near-viewport chats), account for `topInset`, clear `lastPageKey` after clean `loading: true -> false` completion, and flip `readingAboveEnd = true` before dispatching any load-earlier request.
- Release `mobile.feedBot = "native"` to the RN `LegendList` (latched per `sweepStatusKey`) whenever `historyControls` reports `hasMoreHistory || loading || error !== null`, matching `ThreadFeedNativeAdapter`.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat/8238f256` | mobile bot timeline auto-load lane | `apps/mobile` (`useGoatBotEarlierHistory`, `GoatBotScreen`, tests) | pending commit (2026-12-13) |

## Verification Proofs
- Red-First (before fix on `40f22ea4d87`): `pnpm --filter @goat/mobile test src/features/goat-bot/useGoatBotEarlierHistory.test.tsx src/features/goat-bot/GoatBotScreen.pullRefresh.test.tsx src/features/goat-bot/GoatBotScreen.nativeFeed.test.tsx` -> 8/8 new regression tests failed (12 existing passed).
- Targeted Green: `pnpm --filter @goat/mobile test src/features/goat-bot/useGoatBotEarlierHistory.test.tsx src/features/goat-bot/GoatBotScreen.pullRefresh.test.tsx src/features/goat-bot/GoatBotScreen.nativeFeed.test.tsx src/features/goat-bot/GoatBotNativeFeed.test.tsx src/features/threads/ThreadBottomAsyncPerf.test.tsx` -> 5/5 files, 44/44 tests passed.
- Full `goat-bot` suite + typecheck: `pnpm --filter @goat/mobile typecheck` (0 errors) and `pnpm --filter @goat/mobile test src/features/goat-bot/` -> 153/153 files, 1,343/1,343 tests passed.
- Ratchets & lint: `pnpm check:ratchets` -> PASS; `pnpm exec vp lint` on changed files -> 0 errors.
- Tier 4 iOS Simulator Release Hermes paired E2E: built `GOAT2Dev` Release (`iphonesimulator`, dev-channel `GoatPen.xcframework`, ad-hoc signed), installed on shared `GOAT Dev iPhone`, paired to an isolated scratch GOAT Dev host (`scripts/mobile-paired-e2e.ts --platform ios --open-bot`, Replay (dev) seed), verified live GOAT Bot chat rendering and top-edge upward swipe with zero JS errors via GOAT Phone Use, captured screenshot for PR evidence, then shut down simulator and removed scratch host dir.
- NOT RUN: Android emulator E2E (no Android-specific native code changed; iOS simulator Release Hermes paired E2E covers mobile runtime).

## Open Gaps
- Native `GoatThreadFeedView` still lacks scrolling header / top-edge pagination / MVCP prepend support; until added, both `ThreadFeedNativeAdapter` and `GoatBotScreen` fall back to RN `LegendList` when earlier history exists.
