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
