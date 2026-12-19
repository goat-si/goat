# Native iOS shell and navigation (lane S1)

Opened 2026-12-19. Lane S1 of the native iOS port: the workspace shell, the RN route table and the
navigator every other lane mounts its screens through. Truth is the React Native app at
`origin/goat2` 65516bca12 (`apps/mobile/src/**`). Base `goat2_native_ios_trunk` e7a04deceb.

## Work

- PR 1 (#6525, branch `goat2_nt_ios_s1_shell_nav`): `apps/mobile-ios/Sources/Navigation/`.
  - `GoatRouteName`: every RN root route; presentation, title and linking path from `Stack.tsx`.
  - `GoatRoute`, `GoatDestinationRegistry`, `GoatNavigator`, deep links.
  - Shell wiring: retained tab slots, hidden Settings tab, default tab Bots.
- PR 2 (branch `goat2_nt_ios_s1_shell_ux`):
  - layout rule and iPad shell (primary column = selected tab + bottom tab bar, per-tab empty detail,
    `sidebar.left` toggle);
  - dock actions (GoatBot, new task, New terminal), dock hidden with the keyboard, no root banner;
  - RN account popover rows and Media Studio machine list;
  - Threads status pill as a button to Environments.

## Decisions

- Route names keep RN's spelling as raw values. `Home` is the workspace itself, not a route.
  `ComponentCatalog` and `NotFound` are not ported.
- An unregistered route is refused at `navigate`/`selectDetail` time: a fault log plus
  `assertionFailure`, and no navigation. Account-menu rows and the status pill show or enable only
  when their route is registered, matching RN, which hides rows without a working screen.
- iOS detents: RN `formSheetDetents(x, y)` is `[x, 1]` on iOS (`native/sheet-surface.ts:8-11`), so
  `y` is ignored.
- Split rule (`lib/layout.ts:126-160`): iPad splits on a regular size class with usable width >= 600.
  Other devices split only at 720 x 600, which no iPhone reaches. The audit acceptance "large iPhone
  keeps the dock in landscape" holds.
- `openThread` keeps the current tab. RN's `selectWorkspaceDetail` switches to the page's tab
  (`workspace-tabs-state.ts:45-50`); the tab lanes choose `navigator.selectDetail` where RN uses it.

## Audit rows (checked against the trunk at e7a04deceb)

- TICKET-01 dock shadow row: already 16 / 8 / 0.08-0.36 on the trunk (`WorkspaceGlassChrome.swift`). No change.
- U1-14: RN's Bots empty detail also says "Select a thread" with New thread
  (`WorkspaceEmptyDetail.tsx:19-72`); only Inbox and Library are blank.

## Proof

- PR 1 at 8c2afd4412 (observed, Xcode 27.3):
  - `swift build --build-tests -Xswiftc -warnings-as-errors`: exit 0.
  - `swift test`: 416 executed, 0 failures, 4 skipped. `GoatNavigationTests`: 16/16.
  - iOS Simulator build with warnings as errors: BUILD SUCCEEDED.
  - check-discipline: 0 findings.
  - Review: round 1 FAIL with 7 P1, all fixed; round 2 PASS.
- PR 2 at 60d7d295f5 (observed):
  - warnings-as-errors build: exit 0.
  - `swift test`: 426 executed, 0 failures, 5 skipped. `S1WorkspaceShellTests`: 9/9.
  - iOS Simulator build: BUILD SUCCEEDED.
  - check-discipline: 0 findings.
- An early run on a shared review checkout does not count: another review moved that checkout
  during the run.
- Headless renders: `S1ShellEvidenceRenderTests` (`GOAT_SNAPSHOT_DIR`).
  - On the iOS Simulator, `CALayer.render` draws no glass or material, so the phone dock and the
    popover come out without their backgrounds. Phone evidence therefore uses the macOS-host renders.
  - iPad evidence uses the Simulator renders.
- NOT RUN: simulator captures of the running app. This machine has no XcodeGen; the trunk keeper
  captures after merge.

## Pass-3 rows (trunk 9066f3fcd5)

- P3A-01, -02, -04, -06: the account-menu rows open RN's routes through the navigator.
- P3A-07: the "Open PR in browser" card is deleted.
- P3A-03: no Pull requests badge outside demo mode.
- P3A-09: avatar and card both show "G".
- P3A-12: the fallback shadow is kept on the header circle and the machine pill.
- Not done:
  - P3A-08 (fleet subtitle): the native workspace snapshot carries no relayed-fleet counts.
  - P3A-12 for the Library machine chip: that chip is in `LibraryTabView.swift` (lane S5).

## Files inspector follow-up, pass-10 rows (trunk d4f7bd0934, branch `goat2_nt_ios_s1_inspector_followup`)

- P10O2-03: Toggle sidebar closes the files inspector and shows the sidebar while the inspector suppresses
  the sidebar (RN `AdaptiveWorkspaceLayout.tsx:401-411`). Test `S1FilesInspectorTests`.
- P10O2-05: `goatRouteDestinations` keys each screen by its route, so a second file picked from the
  column draws its own screen. Hosted test `S1RouteIdentityTests` (real `NavigationStack`).
- P10O2-06, disproved: RN `ProjectFiles` has no thread, so it draws its own browser and no column
  (`ThreadFilesRouteScreen.tsx:366`). A project file (RN `NewTaskFile`, the file screen) keeps the
  column, which native already did. Pinned by a test.
- Found while reading RN: `ThreadFiles` with the column is the thread with the tree in the column, and a
  picked file replaces the page (`ThreadFilesRouteScreen.tsx:366,421-423,445-476`). Native drew a
  second tree. Fixed with `WorkspaceThreadFilesScreen`.
- P10T1-03: thread screens get a board service from `GoatThreadBoardProviding`; the Preview client has
  one, the live client has no board transport yet.
- #6669 known gap closed: the inspector is applied to the `NavigationSplitView`, so a file pushed in
  the detail column keeps the column beside it (checked on GOAT Dev iPad).
- With the inspector at the split-view level the measured sidebar width (window minus detail width)
  stopped meaning anything, and the sidebar stayed squeezed beside the column. The rule now uses RN's
  list column width (32% of the window, 280-380 points, `lib/layout.ts:24-25,193-216`), which the split
  view also gets as its column width (`createWorkspaceStackNavigator.ios.tsx:314,373-377`).
- P10O2-04: the shell passes the Files lane's `FileInspectorControls` (#6666) to file screens when it
  has the column: Return to chat and Show/Hide file navigator.
- P10CD-03: not reproduced. iPhone 17e and GOAT Dev iPhone (both iOS 27.3; this Mac has no 27.0
  runtime), Inbox, codesign approval expanded: Phone Use listed the four dock buttons in both states.
  On iPhone 17e it reported 56 elements both collapsed and expanded, which points at the bridge's
  element limit seen earlier on Inbox.
