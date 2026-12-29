# Mobile Pairing, Offline-Host Reliability, and iOS/Android 1:1 Parity

- **Date:** 2026-12-29
- **Base:** `origin/goat2` (`2123945b075ace082fb868b45d768a415a0eab23`)
- **Class:** C3 (Cross-Surface Rust + iOS + Android)
- **Code C-Gate:** Independent review (`thr_224299477877635ece1f4c6724241ea7`), Round 1 `REQUEST_CHANGES` (4 P1, 5 P2, 1 P3) -> Round 2 `REQUEST_CHANGES` (1 P1, 1 P2) -> Round 3 **`APPROVE`** (0 P0/P1/P2/P3)

## Summary of Changes

### 1. Offline Paired-Host Reconnect Storm & Redundant Thread-List Refetch Suppression (#7768 follow-up #1)
- **Rust (`crates/goat2-client-core/src/supervisor/governor.rs`, `tests_governor.rs`):**
  - Added bounded `compute_circuit_cooldown_ms` (`1x -> 2x -> 4x` escalation capped at `4x` base cooldown with deterministic `0..25%` jitter; resets on healthy reconnect), preserving `backoff.rs` golden-vector parity (`pnpm check:parity` = 0 findings).
- **Android (`LiveGoatCoreClientReconnect.kt`, `LiveGoatCoreClientRuntimeSocketLifecycle.kt`, `LiveFastRecovery.kt`, `ThreadsViewModel.kt`):**
  - Raised default circuit cooldown to `60_000 ms` and foreground retry cap to `30_000 ms`.
  - Wired `explicitDemand = requested` in runtime socket lifecycle so passive offline ticks do not masquerade as manual demand.
  - Guarded `LiveFastRecovery.onDialStalled` so `forgetPaths` runs only when `rt.attachedSockets.isEmpty()`.
  - Updated `ThreadsSeamReloadKey` in `ThreadsViewModel.kt` to ignore `Disconnected <-> Connecting` churn while offline, preventing ~180 KB full thread-list refetches every ~8 s while preserving instant manual retry, foreground wake, and network recovery.
- **iOS (`LiveGoatCoreClient+Reconnect.swift`, `LiveGoatCoreClient+ConnectionRecovery.swift`, `LiveMobileSocketGovernor.swift`):**
  - Evicted stalled pending dials first in `runForegroundReconnectWatchdogTick` and scheduled exponential backoff immediately before checking `strandedOffline` (guarded by `evicted.isEmpty`), preventing hung offline hosts from triggering backoff-resetting reconnect storms.
  - Preserved instant manual retry (`forceReconnectAndRefresh`), foreground recovery, and network-path recovery.

### 2. Offline-Host Perpetual "Working" Spinner & 1 Hz Idle Tick Suppression (#7768 follow-up #2 + handed-over `ThreadsRowMetaComponents.kt:101`)
- **Android (`ThreadsListV2Models.kt`, `ThreadsListV2Partition.kt`, `ThreadsViewModelProjection.kt`, `ThreadsVisibleTickClock.kt`, `ThreadsComponents.kt`, `ThreadsRowMetaComponents.kt`, `ThreadSheetModel.kt`, `ThreadsLaunchedGroups.kt`):**
  - Added fail-closed `ThreadMachineReachability` (`ONLINE` / `OFFLINE` / `UNKNOWN`) and `resolveThreadMachineReachability`.
  - Suppressed the spinning working indicator and 1 Hz elapsed tick clock whenever a thread's host is offline or unknown, showing an offline `CloudOff` + `common_offline` badge instead.
- **iOS (`ThreadRowView.swift`, `ThreadRowTrailing.swift`, `ThreadsTabView.swift`, `LaunchedSheetsMount.swift`):**
  - Added fail-closed `ThreadRowMachineReachability` matching Android semantics and VoiceOver accessibility labels, stopping spinner/timer work when the host is offline.

### 3. Handed-Over Android Pairing Stability Fixes
- **`LivePairingHost.kt`:** Projected `workspaceFlow` onto `PairingWorkspaceSignal` with `distinctUntilChanged()` on host/connection fields only instead of recomputing and arming 1 s timers on unrelated workspace ticks.
- **`PairingScanCard.kt` & `QrCameraSession.kt`:** Offloaded Camera2 discovery, `ImageReader`, and `openCamera` off the main thread onto a dedicated background `HandlerThread` with generation fencing (`CameraSessionCoordinator`), and added recovery from `cameraRuntimeUnavailable` on `ON_RESUME`, `!cameraActive`, and explicit "Try again" tap.

### 4. 1:1 iOS <-> Android Pairing Flow & Paired Hosts / Settings Parity
- **Pairing schemes & direct-endpoint preservation:**
  - Accepted `goat2-native` / `goat2-native-dev` / `goat2-native-preview` across iOS (`PairingLinkParser.swift`) and Android (`PairingInput.kt`).
  - Unified Tailscale IPv4 (`100.x`), IPv6 (`fd7a:115c:a1e0:*`), and MagicDNS (`.ts.net`) route inference on both platforms (`PairingHostPersistence.kt`, `GoatCoreModels.swift`).
  - Preserved direct LAN/Tailnet endpoints on re-pair via relay-only QR, recomputing `mergedRouteKind`/`mergedHostAddress` and dialing/returning the committed merged record on iOS (`LiveGoatCoreClient+MachinesAndPairing.swift`), and matched `penNodeID || nodeId` for `isReplacing` (`GoatCorePenPairingService.swift`).
- **Observed path & Settings reactive hydration:**
  - Plumbed observed transport path (`DIRECT` vs `RELAY`) through `NativeClientBridge` / `UniFFINativeClientBridge+SocketsAndPairing.swift` (with non-FFI default returning `nil`) and included user-added `customDirectAddressesByEnv` in `canTryDirect` / `zeroDirectExplanation`.
  - Distinguished direct-paired count from total fleet count (`"N · M in fleet"`) on iOS Settings Hub (`SettingsHubModel.swift`) and Checklist (`SettingsHubViewModel.swift`), and deduplicated `probeBotHome()`/`loadProjectGroups()` in `SettingsHubViewModel.load()`.
  - Added passive signature-gated refresh (`loadMachines(includeRemoteProbes: false)` local-only first, `.throttle(250ms, latest: true)`) to iOS `SettingsMachinesViewModel` and `SettingsMachineDetailViewModel` so streaming deltas never cause `computer_use_permissions` RPC storms, provider flicker, or `observeProviders()` cancellation.
  - Added `dependentFleetLabelsForHub` / `computeDependentFleetLabelsForHub` (`LiveSettingsSuiteTasksAndDetail.kt`) and `appCopy()` localization in `SettingsEnvironmentDetailScreen.kt` (matching iOS `dependentFleetPeerLabels` and `LiveGoatCoreClientHostConnector.dependentPeerLabelsForHub`), and updated `localEnvironmentCount` to use `effectiveHosts.size`.
  - Aligned all 9 Android `strings_b29_l10n.xml` locale arrays at 1,103 items with native translations (`de`, `es`, `fr`, `ja`, `ko`, `pt-rBR`, `ru`, `zh`, default `en`).

## Exclusions Respected (0 Touched)
- `crates/goat2-host-core/src`: `+0L`.
- OAuth callback files (`cloud_auth/validator.rs`, `MainActivity`, `LiveCloudAuthAndQrController`, `MobileOAuthContract`, `RustCloudAuthBindings`, `MobileAccountSignInCard`, `CutoverGatedGoatCoreClientDelegates`): untouched.
- Sibling Android lanes (`LiveGoatCoreClientHostConnector`, `GoatBackgroundSyncWorker`, `GoatAndroidLifecycleDriver`, `ThreadScreenSession`, `ThreadFeedController`, `ThreadViewModel`, `ThreadFeedState`, `ThreadMessageRows`, `RichMarkdownDocument*`, `ThreadDetailScreen`, `SettingsDiagnosticsViewModel`, `LiveTurnText`, `LiveTurnWriter`, `LiveGoatCoreClientFrames`, `GoatBotFull*`, `BotFaceMotion`, `ThreadFeedList`, `adaptive/`): untouched.
- **Deferred follow-up:** Android active-host cleanup inside `LiveGoatCoreClientHostConnector.removeHost()` was intentionally left to the sibling lane owning `LiveGoatCoreClientHostConnector.kt` (iOS `removeMachine` active-host cleanup is included here).

## Verification Proofs (Fresh Runs on Final Tree)
- **Rust:**
  - `cargo fmt --all -- --check`: pass (exit 0)
  - `cargo clippy -p goat2-client-core --all-targets -- -D warnings`: pass (exit 0)
  - `cargo test -p goat2-client-core --lib supervisor`: **113 passed; 0 failed**
- **Android:**
  - `./gradlew :app:testPreviewDebugUnitTest` (16 targeted pairing, reconnect, spinner, camera, and settings suites including `OfflineHostReconnectStormRegressionTest`, `OfflineHostWorkingSpinnerRegressionTest`, `PairingAndHostsParityRegressionTest`, `PairingHostAndCameraRecoveryTest`, `Wave8EMediaViewerAndQRTest`, `GoatSpinnerRestTest`): **BUILD SUCCESSFUL, 0 failures**
  - `./gradlew :app:contactSheetPreviewDebug --tests "si.goat.mobile.contactsheet.PairingContactSheetTest"`: **BUILD SUCCESSFUL**, 28 Light/Dark PNG renders verified before & after
  - XML alignment check across all 9 `values*/strings_b29_l10n.xml` catalogs: **1,103 items aligned**
- **iOS:**
  - `swift test --filter "PairingAndHostsParityTests|Build33FastRecoveryTests|BatteryIdleWorkTests|SettingsHub|SettingsMachine|PairingLinkParser|LiveMobileSocketGovernor|LiveGoatCoreClientPairing|ThreadRow"`: **44 XCTest (0 failed, 1 skipped) + 43 Swift Testing in 7 suites (0 failed), 0 warnings**
  - Headless SwiftUI `ImageRenderer` Light/Dark PNGs (8 screens) rendered and visually inspected
- **Repo Gates:**
  - `pnpm check:parity`: **0 findings** (81 client parity pairs, 66 golden vectors)
  - `pnpm check:ratchets`: **PASS** (`ios-swift-file-lines-over-800: 0/0`, `android-kotlin-file-lines-over-800: 0/0`, `android-prod-java-util-base64: 0/0`, `android-prod-reflection: 0/0`)
  - `node scripts/check-discipline.ts origin/goat2 HEAD`: **0 findings**

## NOT RUN
- `NOT RUN: Live iOS Simulator / Android Emulator paired E2E (scripts/mobile-paired-e2e.ts)` — logic and headless UI renders verified via unit tests, Robolectric contact sheets, and SwiftUI `ImageRenderer`; live simulator/emulator paired E2E remains for release QA or PR head capture when opened.
- `NOT RUN: Full workspace cargo test --workspace / full Android testPreviewDebugUnitTest / full iOS swift test` — ran all affected crate/module/parity/ratchet suites; broader suites covered by train CI.
