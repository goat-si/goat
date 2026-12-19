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

- `node scripts/check-discipline.ts origin/goat2_native_ios_trunk HEAD`: 0 findings (observed).
- NOT RUN: `swift test`, `swift build --build-tests -Xswiftc -warnings-as-errors`, iOS Simulator
  build. The lane machine has Command Line Tools only; runs go to a Mac with Xcode through
  `task.create`. An early run on a shared review checkout is not counted: another review moved that
  checkout during the run.
- NOT RUN: simulator captures. The trunk keeper captures after merge.
