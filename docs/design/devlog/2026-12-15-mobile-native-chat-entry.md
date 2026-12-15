# Mobile Native iOS & Android Conversation Entry (Tap & Deep Links)

## Goal

Activate real native iOS and Android conversation entry on both tap and deep links with zero Labs flags or cosmetic placeholders:

- Keep the native thread feed active for GOAT Bot conversations on both iOS (`GoatThreadFeedView.swift`) and Android (`GoatThreadFeedView.kt`), including unread dividers on builds carrying revision-tagged post-layout visible ranges (`visibleRangeRevision: 1`).
- Resolve workspace detail selection, deep-link admission, committed preparation deduplication, and synchronous tab syncing cleanly on both iOS (`AdaptiveWorkspaceLayout` above `WorkspaceTabsProvider`) and Android (`AndroidWorkspaceTabsProvider` / `AndroidWorkspaceNavigation`).
- Revalidate delayed navigation taps against the current roster projection (`livePoolBots` / `keptBots` + `routeStillLive` + refusal/catalog checks) before navigation commits, covering single-chat, multi-chat/task routes, cross-computer members, `B -> C` remaps, `sessionThreadId` remaps, deleted/blocked bots, and home/pool owner drift.
- Preserve `#6074` permission-gated pending preview without speculative reads or unauthorized artifact/file opens, main vs. member identity, images/math/markdown RN fallback, draft ownership isolation, VoiceOver/TalkBack focus parity with v1 (`bd37d35b333b`), hardware/header Back gestures, and zero data cross-talk.

## Baseline & Audit Evidence

- **Branch base:** `b64506f7a36dc3e5165dfe8b71dc933d422a1bf6` (`#6074`, `goat2`).
- **v1 reference:** `bd37d35b333b06b79ef3de8c69716730300e1510` (`origin/dev`).
- **Scope exclusions preserved (verified 0 touched files):** roster UI/hooks (`BotsTabScreen.tsx`, `MobileBotList.tsx`, `useMobileBotRoster.ts`, `useKeptPerComputer.ts`, `kept*`), startup/boot (`index.ts`, `App.tsx`, `AppProviders.tsx`, `Stack.tsx`, `deferred-startup-coordinators.tsx`), transport (`modules/goat-pen*`, `connection/penSocket.ts`, `packages/client-runtime/**`), and cache bridges (`persistence/**`, `connection/*cache*`, `state/shell.ts`).
- **Overlap audit against concurrent lanes (observed via `git diff --name-only` + `comm -12`):**
  - `#6082` (`71cc3f7500`, native Pen relay startup): `0` overlapping files.
  - `#6083` (`09aa59ea84`, direct Hub reconnect profile/ownership wait): `0` overlapping files.
  - `#6085` (`goat2_native1215_roster`, native pinned Bot grid/member rows): `0` overlapping files.
- **Affected native module paths (5 files in existing `apps/mobile/modules/goat-thread-feed/` only; no new modules, no Gradle/Podspec/autolinking/manifest changes):**
  - Android:
    - `apps/mobile/modules/goat-thread-feed/android/src/main/java/expo/modules/goatthreadfeed/GoatThreadFeedModule.kt`
    - `apps/mobile/modules/goat-thread-feed/android/src/main/java/expo/modules/goatthreadfeed/GoatThreadFeedView.kt`
  - iOS:
    - `apps/mobile/modules/goat-thread-feed/ios/GoatThreadFeedModule.swift`
    - `apps/mobile/modules/goat-thread-feed/ios/GoatThreadFeedView.swift`
  - Shared contract:
    - `apps/mobile/modules/goat-thread-feed/src/contract.ts`

## Decisions

1. **Direct native activation with capability probe, zero Labs flags:** Export `visibleRangeRevision: 1` from `GoatThreadFeedModule.swift` and `GoatThreadFeedModule.kt`, probed via `goatThreadFeedVisibleRangeAvailable()` (`apps/mobile/src/native/goatThreadFeedView.ts`). Older OTA binaries without `visibleRangeRevision` conservatively fall back to RN for opening and late unread dividers; VoiceOver/TalkBack (`AccessibilityInfo.isScreenReaderEnabled`) switches to RN on unread pill tap to preserve v1 `AccessibilityInfo.setAccessibilityFocus` (`GoatBotUnreadMarker.tsx:112-131` at `bd37d35b333b`).
2. **Effect 4.1.3 strictly passive reads & fail-closed preparation (`apps/mobile/src/state/threads.ts`, `apps/mobile/src/state/goatBotHomeEnvironment.ts`):** `readValidObservedAtom` checks `node.currentState() === "valid" && hasActiveListener(node)` to reject both stale `Success` nodes and valid-but-unobserved parent nodes after derived child unsubscribe. `canOperateBot` rejects `waiting` catalog/session `Success` results and requires positive `ensureBot` + `ingest` permissions. Cold registries never evaluate `environmentPresentations.presentationsAtom` or per-computer config atoms (`0` cold evaluations verified).
3. **Delayed-transition target guard independent of lease eligibility (`apps/mobile/src/state/prepare-conversation.ts`, `apps/mobile/src/features/workspace/useSelectWorkspaceDetail.ts`, `apps/mobile/src/state/threads.ts`):** Added `resolveGoatBotTarget` / `resolvePassiveBotTarget` separately from `goatBotConversation` (which skips multi-chat/task leases), preferring live observed non-waiting `listBots` over `keptAtom` before persistence effects run. `captureWorkspaceDetailTapSnapshot` / `isWorkspaceDetailTapStillValid` re-resolves `{ environmentId, threadId }` and checks `poolRouteLive`, home/pool owner drift, `B -> C` remaps, `sessionThreadId` remaps (including task routes), deletions/removals, and destination refusal before delayed navigation executes.
4. **Unified deep-link & tap selection with synchronous tab sync (`apps/mobile/src/features/workspace/workspace-detail-selection.ts`, `WorkspaceTabsContext.tsx`, `AdaptiveWorkspaceLayout.tsx`, `createWorkspaceStackNavigator.ios.tsx`, `AndroidWorkspaceTabsProvider.tsx`, `AndroidWorkspaceNavigation.android.tsx`, `WorkspaceMuseDock.tsx`):** Admitted single `GoatBot` deep links in `workspaceDetailLinkAction` with `source: "link"`, invalidated/cleared stale prep tokens at intent before no-op/Home/rail reset, scoped prep deduplication to conversation identity (`workspaceDetailPrepKey` / `prepToken`) so inspector-only param updates do not re-prepare a Thread, and resolved active workspace tabs synchronously inside `WorkspaceTabsProvider` ahead of retained tab snapshots while preserving `Decisions -> inbox`.
5. **View-generation and drain-ID isolation for native visible-range barriers (`apps/mobile/src/features/goat-bot/GoatBotNativeFeed.tsx`):** `GoatBotNativeRangeTracker` requires `event.revision >= requiredDividerRevision && event.revision <= acceptedRevision` on matching `viewGen`, never allowing an older in-flight no-divider ack or refused batch (`onBatchAbandoned`) to clear a newer unread-divider barrier. `GoatBotFeedSender` tracks monotonic `#drainId` and `#inFlight` so empty/refill view replacement, React `<Activity>` hide/reveal (`NativeColumnContent.ios.tsx:43`), and `StrictMode` hung-initial-batch cleanup discard stale completions/timeouts and resync cleanly on revival.

## Measurable Structural / Count Delta

Separated explicitly from real-device wall-clock latency (device measurements owned by parent coordinator on exact head):

- **Code footprint (`b64506f7a3..20c1dd8600`):** 37 files changed (23 production files: 5 in `modules/goat-thread-feed/`, 18 in `apps/mobile/src/`; 14 test files), 0 excluded files touched, 0 new Labs flags.
- **Startup module graph (`apps/mobile/src/startupModuleGraph.test.ts`):** 0 new startup modules or native-feed imports added on iOS or Android (103/103 startup-graph checks pass).
- **Frontend layer & code-budget ratchets (`scripts/check-frontend-layers.py`, `pnpm check:ratchets`):** `0` new layer violations, `0` allowlist site increases (`835` allowlisted unchanged), `mobile-file-lines-over-1000` `26/26`, `non-null-assertions` `0/0`, `casts-to-any` `0/0`, `android-expoview-missing-layout` `0/0`.
- **Speculative RPC / cold-registry evaluations:** `0` cold evaluations of `presentationsAtom` or per-computer config atoms when reading `createAppGoatBotReads`, `readPassiveGoatBotTargetContext`, or `resolvePassiveBotTarget`.
- **Native feed activation coverage:** Opening/late unread divider chats now remain native on builds with `visibleRangeRevision: 1` (eliminating an unnecessary native -> RN remount on unread arrival), while preserving conservative RN fallback for older binaries, VoiceOver/TalkBack unread jump focus, and RN-only rich rows.

## Active Branches/SHAs

| Branch | Scope | Commit SHA (2026-12-15) | Notes |
|---|---|---|---|
| `goat2_native1215_chat` | Base (`#6074`) | `b64506f7a36dc3e5165dfe8b71dc933d422a1bf6` | Branch base |
| `goat2_native1215_chat` | Phase B Commit 1 (RED tests first) | `da7a0bd7e5` | 9/9 test files verified failing RED before production edits |
| `goat2_native1215_chat` | Phase B Commit 2 (GREEN impl) | `1b60dbce81` | Initial implementation across all 23 production files |
| `goat2_native1215_chat` | Phase C Commit 3 (Astra R1 fixes) | `49039bf06f0518a5214dd48192cc4b1e6f59fa8b` | Effect 4.1.3 active listener + waiting catalog + passive reads, divider barrier, test mocks, 4 P2s |
| `goat2_native1215_chat` | Phase C Commit 4 (Astra R2 fixes) | `b208113601a72da35bb9c0e7ceeeb2bfa5637e32` | `viewGen` reset-race isolation, `resolveGoatBotTarget` remap/multi-chat guard, exact `toEqual` |
| `goat2_native1215_chat` | Phase C Commit 5 (Astra final fixes) | `20c1dd86003706da0e6ea40641a988c011040576` | `<Activity>`/`StrictMode` `#drainId` + `onBatchAbandoned` resync, live `listBots` precedence, task-route `sessionThreadId`; **Independent Astra Phase C PASS** |

## Independent Review Trail (Codex `gpt-6.3-astra`, `reasoningEffort: xhigh`)

- **Phase A (Plan Audit):** R1 `BLOCKED` (4 P1s) -> R2 `BLOCKED` (3 P1s refined, #3 cleared) -> R3 `BLOCKED` (1 remaining P1: single `GoatBot` link admission) -> Gate closure **PASS**.
- **Phase C (Diff Audit):**
  - R1 (`1b60dbce81`): `BLOCKED` (3 P1s, 4 P2s) — all fixed in `49039bf06f`.
  - R2 (`49039bf06f`): `BLOCKED` (1 P1 empty/refill reset race, 1 P2 remap/multi-chat target capture, 1 P3 partial assertion) — all fixed in `b208113601`.
  - Confirmation (`b208113601`): `BLOCKED` (1 P1 React `<Activity>`/`StrictMode` cleanup leaving `#busy`, 2 P2s live `listBots` precedence & task-route `sessionThreadId`) — all fixed in `20c1dd8600`.
  - Final Gate Closure (`20c1dd8600`): **PASS** (`0` P0, `0` P1; 1 nonblocking fix-forward P2 recorded below).

## Verification Proofs

Observed on `20c1dd86003706da0e6ea40641a988c011040576` (and re-run on the final devlog head commit before push):

- `pnpm --filter @goat/mobile typecheck` (`tsc --noEmit`): exit `0`.
- `bash apps/mobile/modules/goat-thread-feed/tests/run-ios.sh`: exit `0` (`iOS simulator SDK compile: ok`, `goat-thread-feed: 306/306 checks passed`, `streaming append on a 22100-unit message: p50 0.600 ms, p95 0.946 ms (main thread, 200 samples)`, `catch-up batch (3000 held rows, 937 ops): 76.2 ms on the main thread`; includes `checkVisibleRangeDeltaCoalescing` verifying 0 extra visible-range events on 5 consecutive text-only `appendText` deltas and fresh revision-tagged emission on structural unread-divider insert).
- `bash apps/mobile/modules/goat-thread-feed/ios/Tests/run-interactions.sh`: exit `0` (`Feed interactions 57/57 passed`).
- `swiftc -parse apps/mobile/modules/goat-thread-feed/ios/GoatThreadFeedModule.swift apps/mobile/modules/goat-thread-feed/ios/GoatThreadFeedView.swift`: exit `0`.
- `python3 scripts/check-frontend-layers.py`: exit `0` (`6577 files`, `0 new`, `0 with more sites`, `0 stale`, `0 added to the allowlist`).
- `pnpm check:ratchets`: exit `0` (`mobile-file-lines-over-1000` `26/26`, `non-null-assertions` `0/0`, `casts-to-any` `0/0`, `android-expoview-missing-layout` `0/0`).
- `pnpm --filter @goat/mobile exec vp test run ...` (`GoatBotNativeFeed.test.tsx` 41/41 including `<Activity>` reveal update/revocation + StrictMode tests, `modules/goat-thread-feed/contract.test.ts` 23/23, `modules/goat-thread-feed/src/GoatThreadFeedView.test.tsx` 2/2, `src/reactCompilerCoverage.test.ts` 2053/2053): `4 passed (4)`, `2119 passed (2119)`.
- Core suite on `864009ec29` (`18` files including all 14 changed test files + `threads.test.ts`, `threads.goat2Pagination.test.ts`, `startupModuleGraph.test.ts`, `reactCompilerCoverage.test.ts`): `18 passed (18)`, `2338 passed (2338)`.
- Broad mobile domain suite on `49039bf06f`: `308 passed (308)`, `4688 passed (4688)`.
- Native stub audit: `tests/ios/ExpoStubs.swift`, `tests/android/stubs/ReactBridgeStubs.kt`, and `tests/android/stubs/expo/modules/kotlin/views/ExpoView.kt` require zero entry-method updates (`GoatThreadFeedModule.{swift,kt}` are excluded from the harnesses and `EventDispatcher` already accepts arbitrary `[String: Any]` / `Map<String, Any>` payloads).
- `git diff --check b64506f7a3..HEAD`: exit `0`.

`NOT RUN:` `apps/mobile/modules/goat-thread-feed/tests/run-kotlin.sh` and `tests/compile-android.sh` (`kotlinc not found` on host PATH or standard Android/Homebrew paths; toolchains are owner-only per `AGENTS.md` §9), iOS Simulator / Android Emulator / physical device builds and PR screenshots (owned by parent coordinator on exact pushed head), full workspace Rust/web test suites, GitHub CI (`ci:mobile`).

## Open Gaps

- **Closed post-Astra P2 (`#wanted` pre-hide drain + text-only delta coalescing):** Closed in follow-up commit on `goat2_native1215_chat` (verified RED before fix, GREEN after): `GoatBotFeedSender.dispose()` clears `#wanted` / `#wantedHasUnread`, `revive()` defers draining to the immediately following `send()`/`viewGone()` effect, `dividerIndex` is memoized on `[items]` (eliminating per-token `items.some`/`findIndex` and `wanted.some`), and `lastVisibleRange` in both `GoatThreadFeedView.swift` and `GoatThreadFeedView.kt` keys on `(firstRowId, lastRowId)` only (cleared on structural `reset`/`insert`/`remove`) while still tagging `revision: model.revision`.
- **Exact-head device proof & PR evidence (owned by parent coordinator):** Boot iOS and Android builds from exact pushed head of `goat2_native1215_chat`, verify native tap + deep-link conversation entry to first populated native message and unread divider behavior, and attach PR evidence.

## Integration with the live roster

The Android event checks at `0d25d604704` capture the Expo view callback. The original implementation missed the revision and the first revision-aware implementation emitted on every text append. The clean Android module run passed 28 tests with the revised implementation, including a held layout and a divider insertion.

On `94f95797cae`, a delayed tap originally blocked could execute after a same-ID replacement. Two more tests rejected a restored standalone member before its computer supplied capabilities. The route now rejects an initially blocked tap and permits a display-only wait on a known source or the sole paired source. No lease is acquired from a summary. The 17-file integration run passed 212 tests including both restore paths and refusal. The file preview regression exposed an eager import of preference storage through navigation. The route now builds its comparison key from the existing owner fields without importing the store.
