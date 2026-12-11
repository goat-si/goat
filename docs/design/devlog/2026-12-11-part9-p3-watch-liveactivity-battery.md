# Part 9 · Slice P9-3: Live Activity & Dynamic Island Polish, Apple Watch Companion Bridge, Background Quiesce & Battery Ergonomics, Notification Fatigue Policy

## Goal
Deliver the Phase 3 daily native UX slice for GOAT 2 Mobile under strict parallel file ownership (zero Rust/Go edits, zero overlap with concurrent P9-1/P9-2 lanes):
1. Polish iOS Live Activity & Dynamic Island states (`AgentActivity.tsx`) with semantic `PlatformColor` tints (zero raw hex literals), explicit priority ordering (`waiting_for_approval > waiting_for_input > failed > running > completed/stale`), stale/reduced-luminance handling, and expanded trailing urgency indicator; add `penLiveActivityBridge.ts` with `>= 2s` progress coalescing (5s in Low Power Mode) and `0ms` immediate flush for approval/input/fail/complete.
2. Add Apple Watch companion bridge (`modules/goat-watch-bridge/`, opt-in `plugins/withAppleWatchCompanion.cjs`, `src/features/watch/`) enforcing `<= 4096` UTF-8 bytes on `WCSession.updateApplicationContext`, idempotent at-most-once `actionToken` handling for approval replies, deferred `sendMessage` reply settlement (`acknowledgeApprovalReply`), and cold-launch `transferUserInfo` buffering.
3. Add iOS `GoatBackgroundQuiesceModule` (10s/30s quiesce marks + Low Power Mode observer), iOS `GoatWidgetPresenceModule`, Android `WidgetPresenceGate` in `GoatWidgetExpiryModule`, and cross-platform `background-ergonomics.ts` + live wiring in `background-activity.ts` (`layerReporter`).
4. Add shared `NotificationFatigueConfig` in `packages/goat2-client/src/appState/notifications.ts` and bounded `notificationFatiguePolicy.ts` (event deduplication, per-thread coalescing, burst caps with `needs_you` exemption, host quiet hours, and one-shot quiet escalation).

## Decisions & Review Disposition
- **Strict parallel isolation**: Zero files under `crates/**`, `Cargo.toml`, `Cargo.lock`, `pen/**`, or `apps/mobile/modules/goat-pen/**` were touched. The only shared test file updated is `apps/mobile/src/freezeGuard.test.ts` to register the 8 new native module entry points (all async functions run on dedicated serial module queues, zero shared-queue entries, zero blocking primitives).
- **Round 1 independent review** (high reasoning) identified 4 P1s and 3 P2s:
  - Fixed `penLiveActivityBridge.ts` out-of-order and `clear()` races with a single serialized `opQueue` + monotonic `generation` counter.
  - Fixed `GoatWatchBridgeModule.swift` premature `accepted: true` ACK by deferring `sendMessage` `replyHandler` on `watchQueue` until JS settles via `acknowledgeApprovalReply` (12s timeout + immediate retryable `no_listener` fallback + cold-launch `transferUserInfo` buffer) and serializing all `WCSessionDelegate` callbacks onto `watchQueue`.
  - Fixed `watchApprovalHook.ts` deduplication key to key strictly on `actionToken` (at-most-once even across varying nonces) and added trailing throttle scheduling in `watchCompanionBridge.ts`.
  - Wired `GoatBackgroundQuiesce` into `BackgroundActivity.layerReporter` (`mobileSocketGovernor.onBackgroundQuiesce()`) + `sharedWidgetPresenceGate.invalidate()` on foreground return + `clearPenLiveActivity` in `liveActivityPreferences.ts`.
  - Removed an external model name from `penLiveActivityBridge.test.ts` (clean-room scan: 0 hits).
- **Round 2 re-review** (same independent reviewer via `continueFrom`) caught two remaining subtle async edge cases and noted the cross-slice app-wiring boundary:
  - Fixed `watchApprovalHook.ts` so concurrent waiters for an in-flight `actionToken` await the in-flight execution and propagate `"failed"` (retryable `accepted: false`) if the first attempt fails, rather than returning a premature `"duplicate"` success ACK.
  - Fixed `penLiveActivityBridge.ts` `A -> slow B -> A` race by tracking `inFlightCount` so return-to-A is never dropped against an outdated `lastFlushedSignature` while B is still in flight.
  - App-level wiring into unowned host-app files (`App.tsx`, `remoteRegistration.ts`, `foregroundNotificationBehavior.ts`, `publishSubscriptionUsage.*.ts`) remains an explicit follow-up integration seam to avoid merge conflicts with concurrent P9-1/P9-2 slices.

## Verification Proofs
Verified on the final branch tip:
- Targeted mobile unit suites (26 files, including `AgentActivity.test.ts`, `penLiveActivityBridge.test.ts`, `capabilities.test.ts`, `liveActivityPreferences.test.ts`, `notificationFatiguePolicy.test.ts`, `watchBridge.test.ts`, `background-ergonomics.test.ts`, `background-activity.test.ts`, `withAppleWatchCompanion.test.mjs`, `goat-watch-bridge/native-queue.test.ts`, `goat-widget-expiry/native-queue.test.ts`, `colorClassCoverage.test.ts`, `freezeGuard.test.ts`): PASS.
- `@goat2/client` vitest suite (204 files, 1,961 tests including `src/appState/notifications.test.ts`): PASS.
- `pnpm -r --workspace-concurrency 2 typecheck`: exit 0.
- `pnpm check:ratchets`: PASS (0 regressions).
- `pnpm run check:i18n`: 9 languages, 0 missing keys, 0 problems.
- `python3 scripts/check-layers.py --manifests`: 54 crates, 0 violations.
- `node scripts/check-discipline.ts origin/goat2 HEAD`: 0 findings.

NOT RUN: live iOS/Watch simulator build, Xcode/Gradle native compilation, and physical Apple Watch WatchConnectivity transfer test.

## Open Gaps
1. Wire `publishPenLiveActivitySnapshot`, `sharedNotificationFatiguePolicy`, `createWatchCompanionBridge`, and `sharedWidgetPresenceGate` into the top-level mobile app runtime (`App.tsx`, `foregroundNotificationBehavior.ts`, `publishSubscriptionUsage.*.ts`) in the post-P9 integration slice once parallel P9-1/P9-2 branches land.
2. Live iOS simulator + Watch simulator verification and PR Evidence screenshot capture on a build host.
