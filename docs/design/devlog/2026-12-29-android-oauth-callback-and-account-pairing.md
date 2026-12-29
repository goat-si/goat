# Android OAuth Callback, State Machine, Delivery, Recovery, and Account-Computer Pairing Fixes

## Goal
Resolve all P0 and P1 Android OAuth callback, lifecycle recovery, and account-computer pairing bugs so that:
- Invalid OAuth callbacks never trap the user on a frozen `"Opening browser…"` / `"브라우저 여는 중…"` spinner (`P0-1`).
- Account computers returned by Rust `OfferedMember` without an `"online"` field appear online and offer an enabled **Connect** action (`P0-2`).
- Account-computer approval completes 1:1 with iOS via `fetchAccountRoomKey` and `pairReadFirstFrame` (`P0-3`).
- Benign bare `#` fragments and `/callback/` trailing slashes canonicalize cleanly before Rust FFI, and `goat2-native://` normalizes to `BuildConfig.RN_APP_SCHEME` (`P1-1`).
- Stale OAuth callback intents from Recents/recreation do not replay, and Activity recreation does not cancel in-flight callbacks (`P1-2`).
- Device token polling retries boundedly on `pending`/`slowDown`, `ensureHydrated` restores active `pendingFlow` on recoverable keystore errors while keeping `SIGNED_IN` fail-closed, and startup cutover queues incoming OAuth callbacks until settled (`P1-3`).

## Baseline & Audit Evidence
- Baseline commit on `origin/goat2`: `2123945b07` (2026-12-29).
- Observed in `apps/mobile-android/app/src/main/java/si/goat/mobile/core/auth/LiveCloudAuthAndQrController.kt`:
  - `InvalidCallback` left `status = AccountSessionStatus.SIGNING_IN` while clearing `browserFlow = AccountBrowserFlow.NONE`, trapping `MobileAccountSignInCard.kt` in a disabled spinner button.
  - `parseAccountMembers` defaulted `online` to `false` when Rust `crates/goat2-mobile-transport/src/svc/login.rs` (`OfferedMember`) omits `online`.
  - `connectAccountMachine` waited for `"admitted": true` which Rust `crates/goat2-client-ffi/src/pen_pairing_ffi_errors.rs` never sends, without wiring `fetchAccountRoomKey` or `pairReadFirstFrame`.
  - `completeOAuthCallback` failed on the first `pending: true` response from `pollDeviceToken`, caught `CancellationException` and wiped `pendingFlow`, and `ensureHydrated` returned before reading `PENDING_OAUTH_FLOW_SECRET_KEY` on recoverable `FfiCloudAuthException`.
- Observed in `apps/mobile-android/app/src/main/java/si/goat/mobile/app/MainActivity.kt` & `CutoverGatedGoatCoreClientDelegates.kt`:
  - `deliverLink` launched `handleOAuthCallback` on Activity `lifecycleScope`, `onCreate` did not guard against replaying OAuth callbacks on `savedInstanceState != null` / `FLAG_ACTIVITY_LAUNCHED_FROM_HISTORY`, `normalizeNativeDeepLinkUrl` hardcoded `goat2://` for `goat2-native://`, and `CutoverGatedGoatCoreClientDelegates.handleOAuthCallback` dropped callbacks arriving while cutover was `Pending`/`Running`.

## Decisions
- **Reset `SIGNING_IN` and preserve mismatched-state pending flow (`P0-1`)**: On `InvalidCallback`, `LiveCloudAuthAndQrController` resets `status` to `SIGNED_IN` (if `accountId != null`) or `SIGNED_OUT`, sets `browserFlow = AccountBrowserFlow.NONE`, and clears `pendingFlow` when the failure is terminal (`providerError != null` or matching active `state`), while preserving a newer `pendingFlow` if an unrelated/mismatched callback arrives. Both `MobileAccountSignInCard` and `GoatAccountCard` suppress the spinner whenever `error != null` and always expose **Cancel** / retry actions.
- **1:1 `OfferedMember` default (`P0-2`)**: `parseAccountMembers` treats missing/null `"online"` as `true` unless `revoked` is set, matching `apps/mobile-ios/Sources/Core/Auth/LiveCloudAccountClient.swift`.
- **1:1 Account Approval Completion (`P0-3`)**: Exposed `fetchAccountRoomKey` and `pairReadFirstFrame` on `NativeClientBridge` / `NativeClientFfiSession` / `UniFFINativeClientBridge` / `DirectNativeClientUniFfi` / `RustPenPairingServiceAdapter`, added `completeApprovedMachineConnection` and bounded background polling on `controllerScope`, validated `status == 200`, matching `accountId`, non-empty `roomKey`, and `phone_hello` with `trustLevel == "owner"`, then upserted the admitted host and reconnected. Preserved the `admitted: true` fast path for existing test/server compatibility.
- **Canonicalization & Scheme Mapping (`P1-1`)**: Added `MobileOAuthContract.canonicalizeCallbackUrl` stripping bare empty `#` and normalizing `/callback/` to `/callback` before calling Rust `verifyOAuthCallback`, while strictly rejecting non-empty fragments and `/callback/extra`. Updated `MainActivity.normalizeNativeDeepLinkUrl` to map `goat2-native://` via `BuildConfig.RN_APP_SCHEME`.
- **Scope & Replay Safety (`P1-2`, `P1-3`)**: Dispatched `handleOAuthCallback` on `GoatNativeApplication.appScope` (with process fallback), guarded `isRepeatedOAuthCallback` on `restored || FLAG_ACTIVITY_LAUNCHED_FROM_HISTORY`, rethrew `CancellationException`, implemented bounded `pollDeviceToken` retry with `slowDown` backoff up to the server deadline, restored `pendingFlow` on recoverable `restoreSession` errors, and awaited cutover settlement in `CutoverGatedGoatCoreClientDelegates.handleOAuthCallback`.
- **Pre-PR Review Round 1 Hardening (`P1-A`, `P1-B`, `P2`, `P3`)**: Added a monotonic `flowGeneration` fence checked after every await in `beginAccountSignIn` and `completeOAuthCallback`, added a `sessionGeneration` fence on account-machine approval publication, bumped persisted account metadata to `schemaVersion = 2` so previously hydrated `online = false` records heal to `!revoked`, added **Cancel** / expiry recovery on both `PendingApprovalSection` and `GoatAccountCard`'s approval panel plus a 2.5 s active refresh loop in `CloudWorkspacesScreen`, wrapped `verifyOAuthCallback` inside `completeOAuthCallback`'s `try` block, and removed unused `goat2-native-preview` from Kotlin's OAuth allowlist to match Rust.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `fix/android-oauth-callback-and-account-pairing` | Android C4 `$cxc-loop` lane | `apps/mobile-android/**` + this devlog | Commit on top of `2123945b07` (2026-12-29) |

## Verification Proofs
- RED-first run (`AndroidOAuthCallbackAndAccountPairingTest` before fixes): 11 tests run, 11 failed (observed).
- Targeted Gradle unit + Robolectric verification (after Round 1 review fixes):
  - `./gradlew :app:testPreviewDebugUnitTest` across 14 suites (`AndroidOAuthCallbackAndAccountPairingTest`, `AndroidOAuthCallbackFenceAndHydrationTest`, `LiveTF4AndroidTermPreviewAuthPushTest`, `WaveArchAndroidMig09Test`, `M3IntAndroidRound4FixesTest`, `M3IntAndroidRound5Session2FixesTest`, `Beta33PairingAndPlayBlockersTest`, `Beta23NewTaskPushTerminalChromeTest`, `GoatDeepLinkTest`, `Wave12GFinalReviewFixesTest`, `Beta19FfiWire5CloudAuthPushPairingTest`, `Beta25SettingsMemoryRoutinesTest`, `Beta11RealPoolBotsP0FixesTest`, `AndroidTF5EWireAndWave11FTest`) -> 182 tests, 0 failures, 0 errors, 0 skipped.
  - `./gradlew :app:contactSheetPreviewDebug --tests "si.goat.mobile.contactsheet.PairingContactSheetTest"` -> `BUILD SUCCESSFUL` (32 Light/Dark headless screenshots rendered including `account-signin-error-recovery` and `account-machines-online`).
- Ratchets (`pnpm check:ratchets`): PASS (`android-kotlin-file-lines-over-800: 0 / 0`, `android-prod-java-util-base64: 0 / 0`, `android-prod-reflection: 0 / 0`).
- `NOT RUN:` Full APK instrumentation / physical device E2E (headless Robolectric + JVM Compose contact sheet renders used instead; `devDebug` / `productionDebug` full Gradle test sweeps deferred to CI train).

## Open Gaps
- Independent C4 Pre-PR review round 2 and PR creation/evidence upload pending on exact pushed HEAD.
