# iOS TF3-A: Live Preview Relay, Standalone Notes & Fullscreen Inspector, and Settings Project Overview

- Branch: `goat2_ios_tf3_a_live_preview_notes`
- Base: `origin/goat2_ios_tf2_base` (`b6437486fd2`)
- Reference: `origin/goat2_nt_ios_s9_project_overview` (PR #6801), `origin/goat2_android_tf2_b_unwired_sweep`

## Scope Delivered

1. **`LiveSurfaceClients` live preview relay (`ThreadBrowserPreview` & `ThreadDevicePreview`)**:
   - Added `GoatCoreLivePreviewProviding` + `GoatCoreLivePreviewCalling` and cutover-safe `LiveRemoteBrowserService` / `LiveDevicePreviewClient` adapters across `LiveGoatCoreClient`, `CutoverGatedGoatCoreClient`, and `DeferredLiveGoatCoreClient` with zero pre-cutover SQLite/Keychain I/O (`apps/mobile-ios/Sources/Protocols/GoatCoreClientProtocol+LivePreview.swift`, `apps/mobile-ios/Sources/Protocols/LiveGoatCoreClient+LivePreview.swift`).
   - Added `LivePreviewRelayBroker` on `LiveGoatCoreClientFrames` handling `phone_hello` capabilities, `settings.remoteLiveAccess`, `computer_use_state`, `browser_tab_owner` / `browser_tab_owners_caught_up`, `preview_frame`, `live_view_control_changed`, `error` (`subId`), and disconnect cleanup.
   - Wired canonical `subscribe_preview_frames` + `unsubscribe`, `live_view_take_control`, `live_view_release_control`, `live_view_input` (without `clientRequestId` per schema + session generation fencing), `live_view_navigate`, `stop_computer_use`, and Pen HTTP `/api/device/*` + `device_settings` (`state`, `list`, `phoneFrame`, `phoneInput`) device preview relay.
   - Wired `WorkspaceViewModel.liveSurfaceClients` into `GoatAppDestinations`, `WorkspaceRouteRegistrations`, `NewTaskDestinations`, `LiveSurfaceRouteViews`, and `ThreadFloatingControl` with per-environment scoping.
2. **Standalone `.note*` & `.threadInspectorFullscreen` views and routes**:
   - Added `GoatCoreNotesCalling` (`loadNotesFeed`, `readNote`, `writeNote`, `deleteNote`, `loadNoteWorkTargets`, `startWorkFromNote`) + `GoatNotesOutboxStore` across `LiveGoatCoreClient`, `CutoverGatedGoatCoreClient`, `DeferredLiveGoatCoreClient`, and `PreviewGoatCoreClient` (`apps/mobile-ios/Sources/Protocols/GoatCoreClientProtocol+Notes.swift`).
   - Added `NoteDetailView` (`.note`), `NoteConflictView` (`.noteConflict` with LCS line diff + `"Use theirs"` / `"Keep mine"`), `NoteStartWorkView` (`.noteStartWork` with idempotent `clientRequestId`), upgraded `NotesRouteScreen` (`.notes`), and added `ThreadInspectorFullscreenView` (`.threadInspectorFullscreen`), all registered in `GoatAppDestinations`.
3. **Settings > Project Overview parity**:
   - Ported `SettingsProjectOverview` views, models, builders, hub scope integration, and test suites from `origin/goat2_nt_ios_s9_project_overview`, plus live `LiveGoatCoreClient+ProjectOverview.swift`, `DeferredLiveGoatCoreClient+ProjectOverview.swift`, and lazy post-cutover registration `registerLiveProjectOverview`.
4. **Pager untouched**: `ThreadListPager.swift` and `ThreadsViewModel+Paging.swift` were not modified.

## C-Gate Independent Review Log

- **Round 1 (`d834153763b`, FAIL — 1 P0, 5 P1):**
  - Fixed P0 (`writeNote` hijacking an unrelated thread's `threadId` for `workspace_write_file`): `LiveGoatCoreClient.canEditNotes = false`, `loadNotesFeed` reports `canEdit: false`, and `writeNote` fails closed honestly until the host exposes a standalone notes-write frame (`apps/mobile-ios/Sources/Protocols/GoatCoreClientProtocol+Notes.swift`).
  - Fixed P1 (`fetchRelayDeviceFrame` missing `PhoneRelayImage.dataBase64` and `PhoneRelayFrame.reason`, plus silent no-op on unsupported `PhoneRelayInput` buttons/keys): decoded `dataBase64` first, surfaced `reason` / `secureScreen`, and threw honest refusals for unsupported inputs (`apps/mobile-ios/Sources/Protocols/LiveGoatCoreClient+LivePreview.swift`).
  - Fixed P1 (`SettingsTabRootView` capturing `canLoadProjectOverview` synchronously at init): replaced with an unconditional async `projectGroupsLoader` refreshed under `hostGeneration` fencing (`apps/mobile-ios/Sources/Features/SettingsSuite/SettingsTabRootView.swift`, `SettingsHubViewModel.swift`).
  - Fixed P1 (`liveViewSubscribePreviewFrames` dropping initial `.connected` when subscribed before `phone_hello`): tracked `attachedGeneration` on `ActivePreviewSubBox`.
  - Fixed P1 (`SettingsProjectOverview` unpaired fleet peers & `repositoryActionsEnabled: false` persistence): kept unpaired fleet peers read-only, tracked `hasCustomTitle` and `repositoryActionsEnabled` on `LiveProjectDetail`, and projected `repositoryActionsEnabled == false` as `.override([])`.
  - Fixed P2 findings: ignored cross-host `machine` frames in `browser_tab_owner`/`live_view_control_changed`, removed fabricated UUID fallback in `startWorkFromNote`, enforced strict per-host model/project lookups in Notes, and added `.onAppear` refresh on `NoteDetailView` and `NotesRouteScreen`.
- **Round 2 (`607bfaec042`, FAIL — 0 P0, 1 P1):**
  - Fixed P1 (real-device thread-ordering race where `LiveGoatCoreClientFrames.handleInboundFrame` recorded `CommandError.reason` *after* `UniFFINativeClientBridge` called `ingestRawFrame`): extracted structured `(reason, message)` synchronously inside `UniFFINativeClientBridge.extractRpcErrorDetail(from:)` / `recordInboundRpcErrorIfPresent` *before* `ingestRawFrame`, carried `resolvedCode` on `NativeClientChange.rpcResponseReceived`, and propagated `LiveStructuredRPCError` directly in `LiveGoatCoreClient+Transport.swift` (`performCanonicalRPCWithStructuredError` preserves it; `performCanonicalRPC` unwraps to `GoatCoreError.rpcFailure`). Removed the racy side-table in `LiveGoatCoreClientFrames.swift`.
  - Fixed P2 (`goat.json` legacy refusal): classified `deleted_on_disk` / `"deleted on disk"` as `.missing` and `exists: true` with omitted `contents` as `.unreadable`.
  - Added end-to-end async drain-loop refusal and legacy `deleted_on_disk` tests in `apps/mobile-ios/Tests/GoatMobileiOSTests/LiveTF3APreviewNotesOverviewTests.swift`.
- **Round 3 (`197420361fa`, PASS — 0 P0, 0 P1):** Verified Round 2 P1/P2 fixes, end-to-end drain-loop tests, and zero diff on `ThreadListPager.swift` / `ThreadsViewModel+Paging.swift`.

## Verification

- `cd apps/mobile-ios && swift test -j 2 -Xswiftc -warnings-as-errors --filter 'LiveTF3APreviewNotesOverviewTests|M3IntiOSBotSettingsDeviceFixesTests|SettingsProjectOverview|S13aLiveSurfaceWiringTests|S13aDevicePreview|NewTaskMemoryBotParityTests|CutoverGatePreCutoverSafetyTests|GoatNavigationTests|LiveTF2UnwiredSweepTests|SettingsHub|NativeDesignGateTests|RemoteBrowser|DevicePreview|ThreadFloatingControl'` (on code SHA `197420361fab59d7b65005076efdb9738aa104ce`):
  - PASS (0 warnings, 0 failures): `LiveTF3APreviewNotesOverviewTests` 7/7 passed; XCTest 181 tests executed (0 failures, 5 existing macOS/UIKit-conditional skips in unrelated suites); Swift Testing 44 tests in 6 suites passed.
- `git diff --check`: PASS (exit 0).
- `node --experimental-strip-types scripts/check-discipline.ts origin/goat2_ios_tf2_base HEAD`: PASS (`discipline: 0 finding(s)`).
- Verified untouched: `ThreadListPager.swift` and `ThreadsViewModel+Paging.swift`.
- `NOT RUN: xcodebuild / iOS Simulator runtime / TestFlight archive / full workspace Rust cargo test` (per lane brief: SPM Swift tests + discipline + Neon C-Gate only; no Simulator/Xcode build).
