# Android Threads Part A (Header, Inline Search, Filters, Persistence)

## Plan

- Replace the Threads header and filter controls with the RN Android behavior in
  `apps/mobile/src/features/workspace/ThreadsTabHeader.tsx:25-119`,
  `apps/mobile/src/features/workspace/WorkspaceSearchField.tsx`, and
  `apps/mobile/src/features/home/ThreadListFilters.tsx:40-482`, using the shared fleet controls.
- Retain machine (`FleetSelectionStore`) and project (`ThreadsFilterStore`) selection in device
  preferences and keep the Terminals toggle for the process lifetime only, following
  `apps/mobile/src/features/home/home-list-options.ts:50-71` and
  `apps/mobile/src/features/workspace/threadsTabFilter.ts:9-30`.
- Gate navigation controls on `LocalGoatNavigator.canOpen` (`SettingsEnvironments`,
  `SettingsEnvironmentNew`), hide tap targets or controls whose destinations are unregistered, and
  expose terminal summaries through a preview-only client seam (`ThreadsTerminalClient`).
- Scope boundary: Terminals roster body and RN empty states belong to the next task; Part B owns
  list shelves, flat rows, swipe/long-press actions, and undo.

## Audit

- `WorkspaceSnapshot` carries no project catalog and no across-environment terminal summaries
  (`apps/mobile-android/app/src/main/java/si/goat/mobile/core/GoatModels.kt:161`). Project filter
  options consume `GoatCoreClient.loadPaletteProjects()` (implemented by `PreviewGoatCoreClient`,
  unavailable on `UnboundGoatCoreClient`), and terminal counts consume the new preview-only
  `ThreadsTerminalClient` seam rather than inferring data from thread names.
- `FleetSelectionStore` previously lacked an observable `StateFlow` and relied on `org.json.JSONObject`
  (stubbed in plain JVM unit tests); adding `stateFlow` and pure-Kotlin JSON storage lets tabs
  observe shared machine selection reactively and test persistence without Robolectric.
- Headless visual inspection caught `MachinePill` collapsing its label to 0 width inside
  `horizontalScroll` due to `Modifier.weight(1f, false)`, and truncating `· 3/3` on long machine
  names; fixed with `Modifier.widthIn`, `compact` pill geometry matching `GoatCompactChip`, and a
  separate non-truncating count `Text`.
- Under Robolectric's default `ShadowPausedChoreographer`, Compose `Popup` (`DropdownMenu`) runs
  `withInfiniteAnimationFrameNanos`, causing unbounded `looper.idle()` calls to exhaust heap in
  `ShadowTrace`; `ThreadsRenderTest` drives `DropdownMenu` and `ThreadsProjectPickerSheet` with a
  deterministic `BroadcastFrameClock` + `Recomposer` while keeping `MainActivity` debug demo
  launches for resting, searching, persisted relaunch, and `recreate()`.

## Progress & Verification

- Red-first: `ThreadsSearchAndFilterPersistenceTest` compiled against missing `ThreadsFilterStore`,
  `ThreadsTabFilterState`, search/filter methods, `countRunningTerminals`, and
  `resolveThreadsConnectionPill`, failing `:app:compilePreviewDebugUnitTestKotlin` as expected
  before implementation.
- Commits on `goat2_nt_android_a2_threads_tab` (base `2306134e06`):
  - `462ff5a9ac`: persistence stores (`FleetSelectionStore.stateFlow`, `ThreadsFilterStore`),
    `ThreadsTerminalClient` seam, RN filter/search rules, `ThreadsViewModel` refactor, and unit tests.
  - `9c05b546c8`: shared controls (`GoatWorkspaceControls.kt`), `MachinePill` compact mode/fix,
    `FleetSwitcherSheet` nullable `onPair`, `ThreadsTabHeader`, `ThreadsFilterRow`,
    `ThreadsProjectPickerSheet`, `ic_goat_wordmark.xml`, 9-locale `threads_strings.xml`, and
    minimal shell hooks in `WorkspaceShell.kt` and `WorkspaceRailLayout.kt`.
  - `8da441c03d`: updated `Wave7CCoreTabsQualityTest` and `ContactSheetWalk` for deleted fabricated
    grouping/archived controls, plus `ThreadsRenderTest` behavior + Light/Dark capture suite.
- Final Gradle verification on `8da441c03d` via the shared Gradle lock wrapper:
  - `:app:testPreviewDebugUnitTest`: 672 tests, 0 failed, 0 errors, 1 skipped (pre-existing opt-in Wave 12G render).
  - `:app:testPreviewReleaseUnitTest`: 672 tests, 0 failed, 0 errors, 1 skipped.
  - `:app:assemblePreviewDebug`: green.
  - `:app:contactSheetPreviewDebug`: 14 tests, 0 failed, 0 errors, 0 skipped (7 suites).
- Discipline check: `node scripts/check-discipline.ts origin/goat2_native_android_trunk HEAD` -> 0 findings (exit 0).
- Headless PNGs inspected in Light and Dark (`apps/mobile-android/app/build/outputs/a2-threads/`):
  `01-header-resting-{light,dark}.png`, `02-header-searching-{light,dark}.png`,
  `03-filters-selected-{light,dark}.png`, `04-projects-sheet-{light,dark}.png`.
- Note: Terminals chip toggle is active and process-scoped; while Terminals is ON, the existing
  thread list stays visible unchanged until the next task adds the Terminals roster and RN empty states.
- NOT RUN: Android emulator/device UI (no emulator on this machine), live host integration
  (`UnboundGoatCoreClient` has no live project catalog or terminal summary RPC yet), independent
  code review (owned by lane lead), and the pre-existing opt-in Wave 12G render test.

## Part A Continuation (Terminals Roster, RN Empty States, Offline Hub Banner)

### Plan & Audit

- Terminals roster (RN `features/workspace/ThreadsTerminalsView.tsx`, `threadsTerminalsModel.ts`,
  `HomeScreen.tsx:245-272`, `threadsTabFilter.ts:33-41`; visual reference native iOS
  `ThreadsTerminalsView.swift`): swap the thread list for `ThreadsTerminalsView` when the Terminals
  chip is ON, with connected machines header card, All / Needs you / Running / Exited count chips,
  strict RN `terminalMatchesMachine` (`decodeRemoteMachineThreadId` + `remoteMachineKey` +
  `machineTransportId`), machine-grouped rows, "No terminals" empty copy, and navigator gating
  (`ThreadTerminal` for row taps and new-terminal action; hidden/non-interactive when unregistered).
- RN empty states (`features/home/home-empty-state.ts:18-114`, `HomeScreen.tsx:829-990`): port all
  catalog states (`Loading environments`, `Connect your hub`, `Client not supported`,
  `Environment unavailable`, `Loading threads`, `Connecting to environment`, `No projects found`,
  `No threads yet`) and filtered states (`Searching thread messages…`, `Search failed`,
  `No results`, `No threads in {scope}`, `No threads yet`). Delete fabricated
  `ThreadsConnectionBanner`, `resolveThreadsConnectionBanner`, `ThreadsEmptyPresentation`,
  `resolveThreadsEmptyPresentation`, and `"No matching threads"` / `"Reset filters"` copy.
  Gate actions on `LocalGoatNavigator` (`Scan QR code` / `Change hub` -> `SettingsEnvironmentNew`
  with `intent="hub"` / `"change-hub"`; `Retry` -> `refreshWorkspace()`; `New thread` -> draft
  `Thread` or `NewTaskProject`, hidden when unregistered).
- Offline-Hub recovery banner: verified RN mounts `OfflineHubRecoveryBanner` on Android phones
  (`WorkspaceRootScreen.android.tsx:154` -> `HomeRouteScreen.tsx:379-396`); ported
  `evaluateMobileOfflineHubRecovery`, 5s quiet delay, `Use {name}`, `Set {name} as Hub` confirmation
  dialog with sleep-prone laptop warning, and gated `Manage machines` (`SettingsEnvironments`).
- Shared fleet files (`core/FleetSelectionStore.kt`, `ui/components/fleet/*`) were not touched.

### Progress & Verification

- Red-first: `ThreadsTerminalRosterAndEmptyStateTest` compiled against missing roster/empty/hub
  APIs and failed `:app:compilePreviewDebugUnitTestKotlin` before implementation.
- Commits on `goat2_nt_android_a2_threads_tab` (above `01ce0bd69d`):
  - `001401b8bb`: shared `GoatEmptyAndRosterComponents.kt`, enriched `ThreadsTerminalClient.kt`
    preview fixtures (running, needs-you, exited; unbound none), `ThreadsTerminalsModel.kt`, strict
    RN `terminalMatchesMachine` in `ThreadsFilterRules.kt`, `ThreadsTerminalsView.kt`, and 9-locale
    RN translations in `threads_strings.xml`.
  - `633b25f82a`: `ThreadsEmptyState.kt`, `ThreadsEmptyBody.kt`, `OfflineHubRecoveryBanner.kt`,
    message search pending/failure wiring in `ThreadsViewModel.kt`, deleted fabricated banners and
    empty copy in `ThreadsUiState.kt` and `ThreadsScreen.kt`.
  - `5a7fef4702`: `ThreadsTerminalRosterAndEmptyStateTest.kt`, updated `Wave7CCoreTabsQualityTest`,
    and `ThreadsRosterAndEmptyRenderTest.kt` (route gating + Light/Dark headless captures).
  - `675dc66c9c`: updated `AdaptiveWorkspaceRobolectricTest` line 221-223 for registered
    `SettingsEnvironmentNew` now exposed via RN's `"Connect your hub"` / `"Scan QR code"` in the
    split-view sidebar.
- Full Gradle verification on `675dc66c9c` via the shared lock wrapper (`BUILD SUCCESSFUL`):
  - `:app:testPreviewDebugUnitTest`: 678 tests, 0 failed, 0 errors, 1 skipped (90 suites; 1 pre-existing opt-in Wave 12G render).
  - `:app:testPreviewReleaseUnitTest`: 678 tests, 0 failed, 0 errors, 1 skipped (90 suites).
  - `:app:contactSheetPreviewDebug`: 15 tests, 0 failed, 0 errors, 0 skipped (8 suites).
  - `:app:assemblePreviewDebug`: green.
- Discipline check: `node scripts/check-discipline.ts origin/goat2_native_android_trunk HEAD` -> 0 findings (exit 0).
- Headless PNGs inspected in Light and Dark (`apps/mobile-android/app/build/outputs/a2-threads/`):
  `05-terminals-populated-{light,dark}.png`, `06-terminals-empty-{light,dark}.png`,
  `07-empty-connect-hub-{light,dark}.png`, `08-empty-unavailable-{light,dark}.png`,
  `09-empty-no-projects-{light,dark}.png`, `10-empty-no-threads-{light,dark}.png`,
  `11-empty-loading-skeleton-{light,dark}.png`, `12-empty-filtered-search-{light,dark}.png`.
- NOT RUN: Android emulator/device UI (no emulator on this machine), live host integration
  (`UnboundGoatCoreClient` lacks live terminal summary, failover state, and client-unsupported
  RPCs), `./gradlew --stop` after final run (shared lock script exited with a trailing syntax error
  on line 19 after Gradle exited 0), and independent code review (owned by lane lead).
