# iOS Build 26, lane I6: projects, routines, memory and Add route

## Goal

On the native iOS app:

- Settings > Project overview edits a project: its actions, default model, workspace mode, auto-pull, folder, member folders and icon
  (BT-11, GP-16, RP-07, TH-10).
- Memory can create USER.md and a new page (DM-02).
- A scheduled task opens its last run (DM-03), chooses where its runs go (RP-06) and can be given to a bot (DM-04). Tasks an app event
  starts are listed, and can pause and resume (DM-09).
- Add route for one computer refuses the QR code of another one (D3-NEW-05).
- The machine page shows the GOAT version (DM-06) and opens the worktrees of the computer (DM-10).

## Baseline & Audit Evidence

Baseline `2f3c2e15df`. Read in the source:

- The project catalog of the app keeps only what lists need. Icon, auto-pull, member folders and most action fields were dropped, so an edit
  built from it would have lost them. The host has no call that reads one project. It sends full records in a `projects` frame.
- `update_project` replaces the whole action list and the whole folder list. The host asks for `settings:write` for both
  (`crates/goat2-host-ws/src/ws/phone_policy.rs`).
- `repositoryActionsEnabled` covers only the actions of `goat.json`. The page hid the project's own actions when it was off.
- A phone may not bind or unbind a saved task (`phone_policy.rs`), but it may bind a new one and change `freshSession` on both.
- One task with an unknown trigger made the whole list fail to load.
- Add route dialled any valid invite. React Native checks the node ID first (`apps/mobile/src/features/connection/penHubPairing.ts`).

## Decisions

- **Reading a project**: the page subscribes to the projects, takes the first frame and unsubscribes.
- **Lists are read again before each edit**: an action or folder added on the computer in the meantime is kept. Fields this app does not know are
  sent back as they came.
- **One role, one action**: only one action can set up worktrees, run on settle or be the check. The form names the action that loses the role.
- **Moving a task folder project** sends its folders in the same edit, because its own folder is also the first member. That member brings its own
  actions, secret references, ID and chosen name along. When the new folder already is a member, the
  old one stays a member too, and both keep their own settings.
- **Only the changed fields of an action are saved**, so a form left open does not undo a change made on the computer.
- **Icon**: letters or an emoji, saved on every checkout shown. A symbol chosen on the computer stays, and only its color can be changed here.
- **Saved tasks**: the picker offers only what the host accepts. The bot and conversation of a saved task are shown, and a note says to change them on
  the computer. Important updates fall back to all runs when no thread stays.
- **No Run now for app event tasks**: the lane brief asked for it, but the host refuses to run one by hand
  (crates/goat2-host-ports/src/scheduled_tasks/service.rs, load_manual_task) and keeps test events on the computer
  (phone_policy.rs). The button would always fail, so it is not shown. The first review found this.
- **App event tasks** stay out of the bot pages, because those pages edit every row they show.
- **New memory pages** are sent with an empty base revision. The host refuses to replace a file that appeared in the meantime, and the editor shows
  it as a conflict. A name that is too long or reserved on Windows is refused in the form. Web shortens or renames it.
- **Add route** also checks an attempt that is resumed. A computer known only through the hub is compared by its node ID. When the computer cannot
  be identified, nothing is dialled.
- **GOAT version** comes from the computer's own row of its update check, without forcing a new check. Without an answer the row stays out.

## Active Branches/SHAs

| Branch | Owner | Scope | Tip |
|---|---|---|---|
| `goat2_ios_b26_i6_projects_routines_memory` | iOS-B26-I6 | this entry | see the branch, based on `2f3c2e15df` |

## Verification Proofs

Observed on 2026-12-23 on the source of commit 145dcbdfe3:

- Tests first: 29 tests for the seven goals, 86 failures against empty scaffolds. After each review the new and changed tests failed on the
  reviewed code before the fix (11 failures in 34 tests, then 4 in 35).
- swift build --build-tests in apps/mobile-ios: passed, 0 warnings.
- swift test: 5,379 XCTest tests, 86 skipped, 0 failures, and 871 Swift Testing tests, 0 failures.
- Runs on the busy build Mac (load up to 105) failed one or two existing timing tests, different ones each time:
  Build24ConversationBranchingTests (also on the baseline), Build20FfiWire1CoreSupervisorTests, LiveTF5iOSPerfOptTests,
  M3IntiOSRealHubTests and Build25PairingNotesRemoteBranchTests. Those five suites pass on their own (76 tests), and the last
  full run had no failure.
- GOAT2Native, Debug, for the simulator: passed, 0 warnings.
- The changed screens were rendered headless on the iOS Simulator from test data in Light and Dark, and looked at.
- scripts/check-native-mobile-ratchets.ts --ios: 0 / 0. scripts/check-discipline.ts: 0 findings.
- Localization: 130 new keys in 9 locales. No existing key changed.
- Independent review (Claude Sonnet 5.6, high): round 1 on 7326eabdaa failed with one P1, round 2 on cd7e2f4e23 passed. One P2 and
  four P3 of round 2 were handled in 145dcbdfe3, which has tests and no third review. A typed path that starts with ~ or goes through a
  symlink can still be refused by the host as listed twice. Nothing is lost then.

NOT RUN: the app paired to a live host. Every host call was tested against a fake bridge.
NOT RUN: scanning a real QR code on a device.

## Open Gaps

1. The secret references of a project are kept but cannot be edited on the phone.
2. A project with its own actions and repository actions turned off has no control on the phone to turn them on again.
3. Run now for app event tasks needs a change on the host. Web shows the button too, and gets the same refusal.
4. A task with an MCP event trigger is not listed on the phone.
