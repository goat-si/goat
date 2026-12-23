# Android Beta .23 A7: edit, fork and branch switching on a message

## Goal

A person edits an earlier message, forks before it, or moves between its versions from the message itself on native
Android, as on the web (PR #6159) and iOS build 23. A rewound thread shows the way back. A computer that serves it can
also restore files with the edit.

## Baseline & Audit Evidence

Baseline 40eb7a38b2 (`pr/android-native-beta22`, one docs commit above 336e49edc6). Read in code:

- Android never read `host_status.conversationBranching`. Edit & resend and Switch branch were offered on every computer.
- `input.accepted {mode: "steer", startsRun: true}` counted as a steer while the phone still held an open turn.
- A page from the middle of a thread treated its first turn as the thread's first, which invented versions after a rewind.
- A rewound thread whose active branch was not loaded hid every row of the page.
- The Switch branch sheet never opened in the thread: choosing it closed the menu, which dropped the list of versions.
- A failed Edit & resend lost the typed text, because the dialog closed before the request.
- `crates/goat2-host-ports/src/checkpoint_restore.rs:252-266`: a restore needs `expectedPlanHash`. A refused restore comes
  back inside a successful `rewind_branch` answer.

## Decisions

- Edit, the switcher and Return need `conversationBranching` on a paired computer, or `remoteConversationBranching` on
  the computer that relays the thread. Unknown, absent and false all hide them (coordinator, 2026-12-22).
- Files can be restored only where `remoteConversationBranching` is true. The phone asks for a dry-run plan, shows its
  counts, and sends the turn with that plan's hash. A refused plan keeps the text and allows sending without files.
- Fork is not tied to those flags. It makes a new thread, as on the web, and older computers serve it.
- The texts are in `strings_beta23_branch.xml` for all nine languages. `Wave8FLocalizationCompletenessTest` requires every
  key of `strings.xml` in every language and in the iOS catalog.
- `ThreadMessageRows.kt` belongs to lane A6. The two lines that mount the footer controls are an integration patch.

## Active Branches/SHAs

| Branch | Owner | Scope | Tip |
|---|---|---|---|
| `goat2_android_b23_a7_branch_edit_fork_parity` | AND-B23-A7 | this entry | see the lane report |

## Verification Proofs

- `Beta23ConversationBranchingTest` (preview debug): 25 tests, 0 failures.
- With six fixes removed one line each, seven of those tests fail.
- With the integration patch: `Beta23BranchControlsInFeedTest` 1 test, 0 failures. Light and Dark (Korean) renders of the
  thread, the banner and the sheet were looked at (headless).
- Independent review round 1 on d387824e91: one P1 (a send whose answer got lost could be sent twice), two P2 (paging to
  an unloaded branch could give up early, Fork on a read-only phone). All fixed with tests.
- `Wave12FGoatBotFullTest.b2_dayLabelUsesLocaleUsAndUtc` fails on JDK 21 with and without this work. JDK 21 writes a
  narrow space in "9:05 AM". CI uses JDK 17.

NOT RUN: an emulator or a phone, and a live computer that sends `remoteConversationBranching`.

## Open Gaps

1. The client's own gate still refuses `rewind_branch`, `switch_branch` and `checkpoint_restore` with a `machine`
   (`MobileWireFfi.kt:133-140`, `remote_gates_tables.rs`). The Host and FFI change has to open both tables, or relayed
   threads show controls that fail with a clear error.
2. The integration patch has to land with lane A6's rows.
3. `ThreadFeedActions.onEditAndResend` and `onSwitchBranch` have no caller left. That file is outside this lane.
4. The phone shows how many files a restore changes but not their names, and offers no Undo. The host still refuses
   `checkpoint_redo` from phones.
5. A checkpoint that is still being saved when the sheet opens is not offered until the sheet is opened again.
