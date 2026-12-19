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
