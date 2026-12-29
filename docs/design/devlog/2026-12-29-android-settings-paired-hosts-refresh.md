# Android Settings Paired Hosts & Setup Checklist Reactive Refresh

## Goal
Fix Android Settings Hub (`SettingsHubScreen`) and Paired Hosts (`SettingsMachinesScreen`) so paired hosts, live fleet counts, computer sections (GOAT Bot, Channels, Connectors, Memory), and Setup Checklist progress (`Pair a computer`, `Verify live connection`, `Enable notifications`) update immediately after pairing, host connection/disconnection, cutover settlement, or notification permission changes — without requiring an app restart. Audit iOS Settings for the same class of stale-snapshot bug.

## Baseline & Audit Evidence
- Baseline commit: `52ab93e2ca` (`origin/goat2`, 2026-12-29).
- Reported (owner, 2026-12-29): A live paired Android device connected to a multi-machine fleet showed `0 of 3 complete` in Setup Checklist (`Pair a computer`, `Verify live connection`, `Enable notifications` all `Not set up`), `None` for `Paired hosts`, and missing computer-dependent rows until the app was restarted; restarting the app immediately showed the checklist complete and hosts populated.
- Code audit findings (observed on `52ab93e2ca`):
  1. **Unobserved workspace & one-shot `Idle`-only loading (primary root cause):** `SettingsSuiteViewModel` (`apps/mobile-android/app/src/main/java/si/goat/mobile/features/settings/SettingsSuiteViewModel.kt`) is activity-scoped via `SettingsSuiteViewModelHolder` (`SettingsSuiteDestinations.kt`), but observed only theme, locale, and lock-screen stores (`SettingsSuiteObservers.kt`) — never `coreClient.workspace` or `runtime.workspaceFlow`. Both `SettingsHubScreen.kt` and `SettingsSubScreens.kt` gated `viewModel.load()` on `loadState is SettingsSuiteLoadState.Idle`. Once an initial load ran pre-pairing, pre-cutover, or during the cold-start `startStartupDialing()` window, `SettingsSuiteViewModel` remained stuck on `Loaded(emptySnapshot)` or `Failed(...)` for the lifetime of the process.
  2. **Overlay cutover masking:** `HotShellOverlayGoatCoreClient` overlays L1 disk cache onto `coreClient.workspace`; when live client startup produces the same offline host list post-cutover, the outer flow does not emit a host-list change. `AttachedLiveSettings` also relied on a global `WeakReference` rather than unwrapping `GoatCoreClientWrapper`.
  3. **Missing re-entry / `ON_RESUME` refresh for Settings Hub, Paired Hosts, and local notifications:** `SettingsHubScreen` had no `ON_RESUME` refresh, and `rememberLocalNotifications()` in `SettingsSubScreens.kt` mutated `PhoneAlertPreferences` / OS permission without notifying `SettingsSuiteViewModel`.
  4. **Missing `contextProvider` fallback on `LiveGoatCoreClient`:** `LiveGoatCoreClient.kt` constructed `LiveSettingsSuiteService` without passing `contextProvider`, leaving `readOsNotificationPermission()` returning `NOT_ASKED` if called before `SettingsSuiteViewModelHolder.forClient(...)` attached `appContext`.
  5. **Snapshot host-list / paired-count consistency:** `LiveSettingsSuiteSnapshot.kt` built `environments` and `machines` strictly from `ws.hosts` (missing persisted hosts from `runtime.allHostsProvider()` before `rebuildHostList()` ran) and inflated `pairedCount` with `coerceAtLeast(ws.hosts.size)`, masking `"$paired · $fleet in fleet"`.
- **iOS Parity Audit (inferred from reading `52ab93e2ca`):**
  - `apps/mobile-ios/Sources/Features/Settings/SettingsHubView.swift` and `SettingsHubViewModel.swift` are **not** affected by the stale-forever 0-host bug: `SettingsHubView` observes `.goatLiveWorkspaceDidChange` (120 ms debounce) and `.goatLiveMemoryAccessDidChange` while active/foregrounded, and re-runs `.task(id: observesHostChanges) { await model.load() }` on tab activation and foreground resume (refreshing machines, notification permission, bot-home support, project groups, and memory reachability).
  - Two minor non-blocking iOS parity gaps were noted for a macOS follow-up lane: (a) `SettingsHubViewModel.refreshHosts()` does not re-probe `probeBotHome` during an in-place `.goatLiveWorkspaceDidChange` while Settings stays continuously mounted; (b) `SettingsMachinesPage.swift` loads via `.task` on appear and observes `.goatMachineDeviceOverridesDidChange`, but does not subscribe to `.goatLiveWorkspaceDidChange` while remaining continuously visible.

## Decisions
- **Dual-stream host-topology observation (`SettingsSuiteObservers`):** Observe both `coreClient.workspace` and (once unwrapped behind `CutoverGatedGoatCoreClient` / `HotShellOverlayGoatCoreClient`) `LiveSettingsSuiteService.workspaceChanges`, projected through `SettingsWorkspaceHostSignal` with `distinctUntilChanged()`. Unrelated thread/streaming/inbox updates trigger zero reloads.
- **Zero-RPC background updates + visibility-gated remote reload:** Workspace host changes immediately update local Settings state in memory (`syncLocalSnapshot()`), while debounced (150 ms) remote host RPC reloads run only when a Settings screen is mounted (`setScreenVisible`), recovering from `Failed`, or backed by a non-local service.
- **No `loadGeneration` bump on local sync:** `launchSettingsLoadOp` reads `source.localSnapshot()` on completion whenever `source != null`, so local syncs never need to invalidate in-flight remote reloads (preventing sub-screen navigation and `NOTIFICATIONS` `ON_RESUME` cancellation races caught in C-Gate Round 1).
- **Exact wrapper unwrapping & fail-closed cutover notification:** `AttachedLiveSettings` unwraps `GoatCoreClientWrapper` directly and `CutoverGatedGoatCoreClient` calls `AttachedLiveSettings.notifyResolved()` after publishing `resolvedFlow.value`.
- **Consistent host deduplication & paired-vs-fleet counts:** `effectiveWorkspaceHosts()` deduplicates via `knownIds` (matching `rebuildHostList`) and `pairedCount` uses `runtime.pairedHostIds().size` when non-empty (preserving `"$paired · $fleet in fleet"`).
- **iOS left untouched in this Linux lane:** iOS is not affected by the stale 0-host Settings Hub bug, and modifying `.swift` files on a Linux host without `swift`/`xcodebuild` would violate the fresh-proof gate.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat/2b10f069` | Android Settings refresh lane | Android Settings reactive host/pairing/checklist refresh + tests | Committed on `origin/goat2` (`52ab93e2ca`) (2026-12-29) |

## Verification Proofs
- **Failing-first RED baseline (before production edits, on `52ab93e2ca`):**
  - `./gradlew :app:testPreviewDebugUnitTest --tests "si.goat.mobile.SettingsPairedHostsRefreshRegressionTest"` -> **4 tests completed, 4 failed** (confirming stale 0-host snapshot after pairing, pre-cutover `Failed` lockup behind `HotShellOverlayGoatCoreClient`, null `contextProvider`, and empty `environments`/`machines` before `rebuildHostList`).
- **Post-fix GREEN verification (after Round 1 & Round 2 C-Gate fixes):**
  - `./gradlew :app:testPreviewDebugUnitTest` across 16 Android Settings test classes (including all 10 tests in `SettingsPairedHostsRefreshRegressionTest`, `Beta23PrPerfSettingsTest`, `Beta22SettingsFleetPairingTest`, `Beta16SettingsHandoffTest`, `Beta18PushAuthCreditsTest`, `Beta19ProdOverridesSettingsTest`, `Beta20SettingsAccountMediaMaskTest`, `Beta21ChannelsP0AndSettingsTest`, `Beta21SettingsUsageWorktreesTest`, `Beta24SettingsConnectorsTest`, `Beta25SettingsMemoryRoutinesTest`, `Beta25SettingsScreensTest`, `Wave12FSettingsSuiteTest`, `Wave12FSettingsSuiteFlowsTest`, `Wave12FSettingsSuiteAndBotFullTest`, `Wave12F2SettingsNavigationTest`) -> **248 tests completed, 0 failed**.
  - `./gradlew :app:contactSheetPreviewDebug --tests "si.goat.mobile.contactsheet.SettingsPairedHostsEvidenceRenderTest"` -> **PASS** (8 Light/Dark Korean PNGs rendered and visually inspected).
  - `node scripts/check-native-mobile-ratchets.ts` -> **PASS (`0 / 0`)**.
  - `pnpm check:parity` -> **PASS (`0 finding(s)`)**.
  - `node scripts/check-discipline.ts origin/goat2 HEAD` -> verified on final committed `HEAD` (`0 findings`).
  - `git diff origin/goat2 HEAD -- crates/goat2-host-core/src` -> `+0L` (untouched).
  - Independent Code C-Gate review (Round 1 -> 3 P1 + 1 P2 fixed -> Round 2 **APPROVE, 0 P0/P1**).
- `NOT RUN:` iOS `swift test` / `xcodebuild` (Linux host without Swift toolchain; `apps/mobile-ios/` untouched), full Android workspace unit test suite beyond the 16 Settings classes + contact-sheet render test, live physical Android emulator/device pairing run.

## Open Gaps
- **P2 (iOS follow-up on macOS):** Have a macOS lane add `probeBotHome` refresh inside `SettingsHubViewModel.refreshHosts()` and `.goatLiveWorkspaceDidChange` observation on `SettingsMachinesPage.swift` with Swift unit tests.
- **P3 (Android cleanup):** Remove the now-unused `AttachedLiveSettings.live` weak reference in `LiveSettingsSuiteConnectorsAndBots.kt`, and optionally scope `setScreenVisible` to `ON_START`/`ON_STOP` if skipping remote reloads while backgrounded on a Settings screen is desired.
