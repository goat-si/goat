# Wave 2 Batch 1 Mobile P0 Fixes (#1–#5)

## Goal
Resolve R2-5 P0 #1–#5 across native iOS (`apps/mobile-ios/`) and native Android (`apps/mobile-android/`) with strict file exclusivity (`crates/goat2-host-core/src` = `+0L`), RED → GREEN regression coverage, and Independent Code C-Gate review PASS:

1. **P0 #1 (iOS `needs_you` push routing):** Preserve `requestID` in `NormalizedPushRoute.decision` and route `needs_you` pushes with `threadID` directly to the thread instead of unfiltered Inbox (threadless `requestID`-only routes to `.route(.decisions)`; bare `needs_you` falls back to `.tab(.inbox)`).
2. **P0 #2 (Cold/quiesced lock-screen Approve/Deny/Reply & Live Activity):**
   - **iOS #2a:** Validate single-use `ApprovalAlertReceipt` non-consuming before dialing; dial cold/quiesced target explicitly (`ensureConnectedForExplicitTarget`); refresh fresh inbox on cold start (`refreshFreshInboxIfNeeded`); atomically consume single-use receipt immediately before `resolveDecision`.
   - **iOS #2b:** Resolve thread AI provider from thread-specific `lifecycleRecord`, `detail.composerConfig` (guarded against placeholder `"default"`), and hot-shell `composerConfigBaseline` on cold wakes, remaining strictly fail-closed (`nil`) when unknown (no project-default fallback).
   - **iOS #2c:** Initialize the live client post-cutover off `@MainActor` inside `LiveActivityActionCenter.install(bootstrap:)` before dispatching Live Activity intents.
   - **Android #2d:** Await cutover migration settlement fail-closed (`awaitLiveCoreClient` / `awaitResolvedClient`) in `NotificationReplyActionReceiver` before re-checking `takesAnswer` and dispatching `respondInboxApproval` (resolving listed inbox item `id`) or reply.
3. **P0 #3 (Explicit dial for non-home paired machines):** Explicitly dial disconnected paired machines (and hub-relayed fleet peers) on push tap and thread open on both iOS (`LiveGoatCoreClient+ThreadOpen.swift`) and Android (`LiveGoatCoreClientRuntimeRouting.kt`).
4. **P0 #4 (iOS Share Extension HEIC & 48MP downscale):** Detect HEIC/HEIF/AVIF across ISO BMFF `ftyp` major and compatible brands (`ShareSourceFile.swift`, bounded strictly by `boxSize`); validate regular files (rejecting symlinks and >50 MB on-disk files) in `IncomingShareContent.swift`; downscale/transcode HEIC off `@MainActor` via ImageIO thumbnail ladder with single-slot bitmap retention (`LiveGoatCoreClient+NewTaskAttachments.swift`) so 48MP photos stay vision `"image"` uploads `<= 10 MB`.
5. **P0 #5 (iOS streaming hot-path perf):** Remove all per-delta redaction calls from `LiveStreamDiagnosticsStore.recordThreadStreamEvent` when Diagnostics is closed and redact lazily with a bounded 256-entry cache on read; replace O(N²) `utf16.count` scans in `ThreadDetailViewModel+Feed.swift` with O(1) `StreamingTailUTF16Tracker` validated against O(1) `String.utf8.count` without retaining `text`.

## Baseline & Audit Evidence
- **Base commit:** `origin/goat2` (`fc119ed77b1`).
- **Observed pre-fix RED failures:**
  - iOS `Wave2Batch1P0RegressionTests` failed on P0 #1 (`needs_you` with `threadId` routed to `.tab(.inbox)` instead of `.detail(.thread(.existing(...)))`), P0 #2c (`LiveActivityActionCenter.install` skipped live client init), P0 #3 (non-home paired machine not dialed on `loadThread`), and P0 #4 (HEIC rejected / not downscaled off `@MainActor`).
  - Android `Wave2Batch1P0RegressionTest` failed on P0 #2d (`NotificationReplyActionReceiver` dropped actions while cutover was still `Pending`) and P0 #3 (`ensureThreadSubscribed` did not explicitly dial disconnected non-home paired host).
- **Security invariants audited & preserved:**
  - `SealedPushContent.unsealed(...)` continues to strip `requestId` (`Vuln7SecurityRedFirstTests`).
  - `ApprovalAlertReceipt` remains single-use and fail-closed on forged/expired/replayed alerts.
  - `ThreadAIProvider.find` remains fail-closed (`nil`) when the thread's own provider is unknown (App Review 5.1.2(i)).
  - `IncomingShareContent` rejects symlinks, non-regular files, and files `> 50 MB` on disk before ImageIO decoding.

## Decisions
- **Keep `crates/goat2-host-core/src` at `+0L`:** Lane brief exclusivity rule; all fixes live strictly in the assigned iOS and Android files.
- **C-Gate R1 → R2 hardening:** Resolved all 2 P1 findings (removed `ofProject` fail-open fallbacks and guarded `"default"` placeholder in `ThreadAIProvider.swift`; closed HEIC symlink, raw-path, and on-disk size-cap gaps in `IncomingShareContent.swift`) and all 4 P2 findings (single-slot `lastRendered` CGImage cache, immediate return when explicit dial neither attached nor pending, `ftyp` `boxSize` upper-bound fix, Android `runCatching` exception safety preserving `CancellationException`).
- **Headless Light/Dark evidence PNGs:** Because production files under `apps/mobile-ios/` and `apps/mobile-android/` changed, `.github/scripts/pr-evidence.cjs` requires Light and Dark renders for the PR head; headless Light/Dark PNGs are rendered from the final head and delivered with the bundle (never committed to git).

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat/5c8b6020` | Wave 2 Batch 1 P0 lane | iOS + Android P0 #1–#5 (exclusive scope) | Local commit on `fc119ed77b1` (2026-12-29) |

## Verification Proofs
All commands observed directly on the post-R2 working tree:
- `cd apps/mobile-ios && swift test --filter "Wave2Batch1P0RegressionTests|Vuln7Security|SealedPushTests|LiveActivityActionTests|BatteryIdleWorkTests|Build21ExtensionsPushLinksBgSyncTests|Wave12CIncomingShareContentTests|LiveTF4iOSInboxDevApnsTests|Build26InAppLinksTests|Build33StoreConsentTests"` → **129/129 passed, 0 failures** (incl. 12/12 in `Wave2Batch1P0RegressionTests`).
- `./apps/mobile-android/gradlew -p apps/mobile-android :app:testPreviewDebugUnitTest --tests "si.goat.mobile.Wave2Batch1P0RegressionTest" --tests "si.goat.mobile.WaveParityAndroid2Test" --tests "si.goat.mobile.NotificationQuestionReplyTest" --tests "si.goat.mobile.M3IntAndroidCutoverDialTest" --tests "si.goat.mobile.GoatCutoverConfigAndAppTest" --tests "si.goat.mobile.SealedPushTest" --tests "si.goat.mobile.Beta28InboxCoreTest" --tests "si.goat.mobile.Beta33PairingAndPlayBlockersTest" --build-cache` → **BUILD SUCCESSFUL, 0 failures**.
- `pnpm check:parity` → **0 findings** (surface parity + 81 client parity pairs).
- `pnpm check:ratchets` → **ALL PASS** (`ios-swift-file-lines-over-800: 0/0`, `android-kotlin-file-lines-over-800: 0/0`).
- `node scripts/check-discipline.ts origin/goat2 HEAD` → **0 findings**.
- `git diff --stat -- crates/goat2-host-core/src` → **empty (+0L)**.
- Independent Code C-Gate Review (`antigravity` / `gemini-4-neon`, `thought_level: high`, `full-access`, read-only): R1 `CHANGES_REQUESTED` (2 P1, 4 P2) → all 6 fixed → **R2 `PASS` (0 P0, 0 P1, 0 remaining findings)**.

`NOT RUN:`
- `cargo test` / `cargo clippy` / `cargo fmt` (0 Rust files modified; `crates/goat2-host-core/src` = `+0L`).
- Full `pnpm -r typecheck` (0 TypeScript/web/desktop files modified).
- Live APNs / FCM push delivery on physical iOS/Android hardware (covered by unit/integration harness with fake bridge, receipt ledger, and cutover gate).

## Open Gaps
None blocking. PR creation, `git push`, and `scripts/pr-evidence-upload.sh` remain with the coordinator per lane handoff rules.
