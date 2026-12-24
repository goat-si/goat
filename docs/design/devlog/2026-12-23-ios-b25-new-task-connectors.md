# iOS Build 25, lanes I3 and I7: New Task defaults, large photos and connector truth

## Goal

On the native iOS app:

- A new task starts in a new worktree when its project says so (GP-14).
- New thread opens on the "Default machine" the person set (ST-02).
- A photo over 10 MB is made smaller and attached (NQ-05).
- Settings > Connectors shows each bot's real access (GP-01), a connector's real state (GP-02), what a held action is
  (GP-03) and which computer the page is about (GP-17).
- "Start from remote" (NQ-01, fixed in Build 24) stays fixed.

## Baseline & Audit Evidence

Baseline `489e0e1c2d`. The findings come from the Build 25 audit of unimplemented features. Read in the source:

- The project's `defaultThreadEnvMode` was parsed and never used. Every draft began in Local.
- `isDefault` followed the active machine. The project picker also preferred the machine of a draft opened earlier.
- The host stores the workspace default per project only (`crates/goat2-contracts/src/project.rs:630`). There is no
  machine-wide value to fall back to, so a project without one starts in Local, as on Web.
- A bot without bindings is unrestricted (`crates/goat2-host-ws/src/connectors_http.rs:545-550`). Bindings without
  `defaultAccess` are Off, the default of `ConnectorAccessLevel`.

## Decisions

- **Who chose the workspace**: a draft records whether it still follows its project (`workspaceFollowsProject`). A change by the
  person ends that. Moving the draft to another project starts it again. An automatically picked branch is not a choice. Drafts
  saved by earlier builds have no record and keep the workspace they show.
- **Late branch answers**: a branch list requested for Local could arrive after the project's default and put the draft back in
  Local. The answer is now dropped when the mode or project changed.
- **No branch yet**: a New worktree draft on an offline machine cannot be sent until a branch is known. The screen says so, and
  the person can switch to Local.
- **Default machine**: read from the computer that Settings saves it on, the first one online. "Last used" shares its memory with
  the New terminal sheet and is updated when a thread starts. A machine that is unknown leaves the active one, and so does a last
  used one that is offline.
- **Last project**: New thread moves the remembered project to the Default machine, as React Native does
  (`initialDraftMachine.ts`). Without exactly one copy of the project there it starts with No project, never in another checkout.
  A machine reached through a paired computer is opened first. A first version of this branch left the draft on the project's old
  machine and called that React Native's behaviour. The independent review found the mistake.
- **"Last used" counts too**: it is the default setting, so opening a thread on one machine and tapping New thread can start on the
  machine used last. React Native does the same.
- **The person's choice wins**: choosing a project or machine, even the one already shown, cancels a move to a Default machine that is
  still being opened. The second review found that the move could overwrite such a choice.
- **Away or slow**: a Default machine that is not connected leaves the draft where it is, with a notice (React Native blocks the screen). A send
  tapped while the machine is still being opened does not start the task. It says where the task moved and asks to send again.
- **Picked files**: a send now waits for photos and files from the moment they are picked. Resizing had made that gap longer.
- **Photos**: at most 2,000 pixels on the longer side, JPEG at 0.85, up to three smaller attempts. An image with transparency stays
  a PNG. Animations and files that cannot be decoded are still refused with the 10 MB message.
- **Connector state**: only `connected` with `healthy` reads "Connected". Failed and Expired have their own labels, where Web shows
  "Installing" with a colour. An unknown health reads "Status unknown".
- **Held actions** have their own type, card and scopes. The scope travels in a new action case, because an existing test matches
  the three values of `decideApproval`.
- **Computer choice**: each load and change names the computer the page shows. A chosen computer that goes offline is not replaced
  by another one.

## Active Branches/SHAs

| Branch | Owner | Scope | Tip |
|---|---|---|---|
| `goat2_ios_b25_i3i7_newtask_connectors` | iOS-B25-I3I7 | this entry | see the branch, based on `489e0e1c2d` |

## Verification Proofs

Observed on 2026-12-23 on the source of this branch:

- Tests first: 7 tests for GP-14, ST-02, NQ-05, GP-01 and GP-03 all failed on the baseline sources. The two NQ-01 tests passed there.
- After the first review: 7 more tests, all failing on the reviewed commit `ec3855975c`, for the default machine of a remembered
  project, files still being added, a picked branch and a removed computer.
- After the second review: the three ways to choose while the machine opens, and a link that names no machine, failed on `98f778c9f0`.
- Independent review: round 1 on `ec3855975c` and round 2 on `98f778c9f0` each found one P1. Both are fixed. Two rounds are the limit, so the
  fixes for round 2 have tests and no third review.
- GP-02, GP-17 and the late branch answer: the tests failed with the old logic put back into the finished code.
- `swift build --build-tests` in `apps/mobile-ios`: passed, 0 warnings.
- `swift test`: 5,131 XCTest tests, 86 skipped, 0 failures, and 867 Swift Testing tests, 0 failures.
- `GOAT2Native`, Debug, for the simulator: passed.
- iOS Simulator: `Build25NewTaskConnectorsTests`, `SettingsRowButtonIsolationTests`, `LiveBlindSpot3MediaPreviewConnTests`,
  `S8cNewTaskIntegrationTests` (61 tests, the snapshot test skipped) and `SettingsConnectorActionsTests` (18 tests) passed.
- The Connectors page was rendered headless in Light and Dark from test data and looked at.
- `scripts/check-native-mobile-ratchets.ts --ios`: `ios-swift-file-lines-over-800` 0 / 0.
- One existing assertion changed with the coordinator's approval: `LiveBlindSpot3MediaPreviewConnTests` expected a held action to
  become an email draft.

NOT RUN: the app paired to a live host. The project default, machine setting and connector calls were tested against a fake bridge.
NOT RUN: a camera photo on a device. The large images in the tests are generated.

## Open Gaps

1. The share sheet still refuses images over 10 MB (`IncomingShareContent.swift`), which is outside these lanes.
2. A pasted image over 20 MB is still refused by the clipboard limit.
3. The preview client gives its sample connector the health `ok`, which no host sends, so the demo shows "Status unknown".
4. A draft that opens before the first projects and machines are loaded is not moved to the Default machine later.
