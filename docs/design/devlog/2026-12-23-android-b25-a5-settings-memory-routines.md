# Android Beta .25 lane A5: settings, memory and routines

## Goal

Settings changes the computer it shows, saves what the person chose, and says so when it cannot.

## Baseline & Audit Evidence

Branch goat2_android_b25_a5_settings_memory_routines on a609bec603, the tip of pr/android-native-beta24 on 2026-12-23. The findings come from the
parity audits D3, D4, D5 and D6 (reported). "Observed" means a test failed on the unchanged app. "By reversal" means the fix needed new code to test,
so the test was shown to fail with that fix taken out again.

| Finding | On the unchanged app | Now | Proof |
|---|---|---|---|
| D3-NEW-02 | Removing USER.md on env-studio-1 removed it on env-mini-2 | The removal names its computer. Without one, a file that several computers hold is not removed | Observed |
| N-04 | The three workspace rows are not shown for a live computer | Nothing is sent, see Decisions. A test compares every routine request with the keys the host accepts | Passed before and after |
| N-10 | One conversation without a thread was saved and gave a new thread on each run | A new routine offers a new thread each run, or one thread with a fresh session. The third mode is refused with a reason | Observed |
| D4-NEW-14 | The time carried the zone of the phone | The zone the computer reports, else none | Observed |
| D4-NEW-15 | Every saved routine read as "new thread each run", so Important updates was never offered | The mode is read from boundThreadId and freshSession, and can be changed between the two the host allows | Observed |
| DM-03 | lastRun.threadId was dropped | Open last run on the routine row | By reversal |
| D5 row 7 | A saved webhook said "Save the task to get its webhook URL" and could not rotate its secret | Rotation depends on the signature. The text says where the address is | Observed |
| D3-NEW-08 | Only nodeId was sent | compromised: true goes with the nodeId of a computer, never with a phone | Observed |
| D3-NEW-09 | Signing out left every computer | Computers the account added are removed, QR pairings stay | By reversal |
| D3-NEW-10 | An offline computer that was removed stayed in the list for the next launch | The saved list is cleared | Observed |
| D3-NEW-11 | Unarchive went to the computer Settings shows | It goes to the computer of the thread | Observed |
| D3-NEW-12 | No actions on threads behind another computer | Actions when host_status.remoteDeleteArchive is set | By reversal |
| D3-NEW-13 | A large cut or a conflict only showed an error | Save anyway, and a choice between both versions | By reversal |
| AP-12 | Missing | High contrast, and blue and orange for diffs, in every theme | By reversal |
| GP-16 | Missing | Default model, workspace mode and auto-pull per project | By reversal |
| DM-02 | Missing | Create USER.md, and New page in one of twelve folders | By reversal |
| DM-07 | Missing | All, Shared, one bot, and the kind of page | By reversal |
| ST-06 | The Keyboard page had no row | It has one, so the Return key choice can be reached | Observed |
| TH-02 | The footer promised that threads can be moved | The sentence is gone | Observed |
| BO-09 | "Not available on this device" was always shown | Only on a phone without a microphone | Observed |
| AS-10 | A failed load read as no active sessions | An error with Retry, and no empty text beside it | Observed |
| AS-11 | The step could not complete, and without a platform it was never shown | Both come from computer_use_permissions | Observed |

## Decisions

- **Workspace, base branch and checkout path are not sent (N-04).** create_scheduled_task and update_scheduled_task refuse unknown keys
  (crates/goat2-contracts/src/subscribe/closed_frames.rs), and neither has a field for them. Sending one would refuse every save. The editor hides the
  rows for a GOAT 2 computer already (SettingsScheduledTaskEditorSections.kt), which the audit missed. The coordinator approved this. A worktree for a
  routine needs a new field in the host contract first.
- **One ongoing conversation needs a thread that exists.** The scheduler keeps the thread of a run only when freshSession is set
  (crates/goat2-host-scheduler/src/runner/dispatch.rs), and a phone may not bind or unbind one later (phone_policy_routines.rs).
- **The account's computers are remembered in a list of their own,** because a saved pairing does not say how it was made. Pairing a computer again by
  QR code takes it off the list. A list that cannot be read is empty, so a sign-out removes too little and never too much.
- **Signing out one computer in Settings no longer signs the phone out of the account.** The row says "this machine only", and the phone's sign-out now
  removes computers. Current hosts refuse this request from a phone, so it matters for older ones.
- **The size question comes before the save,** with the computer's own rule (over 4 KiB, more than half). A refusal from the computer asks the same
  question.
- **In a conflict the other version is read again,** because the details of the refusal do not reach this app.
- **A new page is saved with an empty base revision,** which means the file must not exist. An existing page is opened and not changed.
- **High contrast is computed, not a second palette.** Text reaches 7:1 and edges 3:1 on the screen and both card colors. A color that is there already
  does not change. The computer's own theme gets the same treatment.
- **Computer Use is asked for at most every 30 seconds** and a load waits 1.5 seconds for it, since every switch in Settings starts a load.
- **Saves that name a reason go past SettingsSuiteService.** The cutover wrapper in core/rpc belongs to another lane and forwards only the methods it
  knows. SettingsMemoryWriter reaches the live service the way the partial snapshots do.
- **Labels Web has are taken from Web's translations.** The others are new in all nine languages and were not checked by a native speaker.

## Proofs

Code commit 51711e65a9 on JDK 17, compile SDK 36. Only this file changed after it.

- Red first: 13 tests failed on the unchanged app. For fixes that needed new code, taking them out again made 11 tests fail. Five more tests failed on
  a57af1695d before the review findings were fixed.
- Beta25SettingsMemoryRoutinesTest and Beta25SettingsScreensTest: 40 passed.
- Full previewDebug run: unit task 4037 tests, 0 failed, 13 skipped. Compose task 658 tests, 0 failed, 1 skipped.
- Contact sheets: 115 tests, 10 failed. The same 10 failed on a609bec603 on the same machine, on thread, pull request, library and navigation screens:
  DemoContactSheetTest, RichContentEvidenceTest, ThreadScreenEvidenceTest (4), ThreadsListB1RenderTest, ThreadsRenderTest,
  ThreadsRosterAndEmptyRenderTest and WorkspaceNavigationRobolectricTest. In a repeat on 51711e65a9 ThreadsListB1RenderTest passed and
  RichContentEvidenceTest stopped at another step, so at least these two vary between runs. The cause was not found.
- Native Android ratchets 0 / 0 / 0. check-discipline: 0 findings.
- C-Gate review by Claude Opus 5.6 at high on a57af1695d: PASS, no P0 or P1, five P2 and six P3. Four P2 and one P3 are fixed in 51711e65a9, which was
  not reviewed again, because a second round is only for a P0 or P1.
- Headless pictures of the new controls were looked at, some in Light and some in Dark. They are not in the repository.

## Open

- NOT RUN: a device or emulator, a real computer, a real account sign-out, TalkBack.
- NOT RUN: Dev, DevCutover and Production variants, and a release build.
- Computers an account added before this version are not on the new list, so the first sign-out after the update leaves them. They look the same as QR
  pairings.
- From review (P2): the added and removed counts in the work log keep green and red in Light with blue and orange chosen. ThreadWorkLogComponents.kt
  belongs to another lane.
- From review (P3): the host contracts have no time zone for routines yet, so the zone stays blank. The revoke question does not mention the computers
  that go along. An account list that cannot be read when a computer is added is replaced. A startup list that is being written while it is cleared can
  come back until the next save. After a switch to an offline computer the web session error of the one before stays.
- Inline visuals take the high contrast colors but not the data-high-contrast attribute. LiveVisualTheme.kt belongs to another lane.
- The home screen widget and the image viewer use fixed colors and ignore both choices.
- The machine that ran this has no kache. No Rust was built.
