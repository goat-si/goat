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

## Verification

- Pending final post-C-Gate re-run (filled in before push).
