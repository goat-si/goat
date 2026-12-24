# iOS Build 26, lane 5: New Task, thread list and Inbox

## Goal

Close the Build 26 audit gaps in New Task, the Threads list and Inbox of the native iOS app. Two later audits added prompt
links, dictation and links in Inbox to this lane.

## Baseline

- Base: 2f3c2e15df. Every item below had a test that failed first. The tests are in the commits before their fixes.
- The full XCTest run on the base had 2 failures on a Mac under heavy load. Both passed alone.

## What changed

| Item | Before | Now |
|---|---|---|
| D1-NEW-03 | New Task forgot which account was picked when two offer the same model | The account is saved with the draft and sent |
| GP-15 | A project's default brought only its model | Its account and options come too |
| FR-13 | A signed-out provider's model could be preselected and sent | It is neither, and New Task says why |
| D3-NEW-03 | Date `<=` and `>=` in the list and the broker, which can crash on the iOS 27.2 beta | Written with `<` only |
| NQ-01, NQ-02 | "Start from remote" was known only after Server Controls was opened | Read from the settings frame the computer sends |
| D1-NEW-05 | A refused start blocked the same task for 30 minutes | A refusal clears the request ID. A lost answer repeats the same request with the same files |
| D1-NEW-10 | A task with local files could not be queued offline | It waits, and the files upload when it goes out. A repeated delivery names the same uploads |
| D1-NEW-39 | 10 files | 100, the host's limit |
| D1-NEW-21 | Inbox said "Nothing needs you" before any computer answered | The placeholder stays until every connected computer sent its inbox, for at most 30 seconds |
| TH-02, TH-17 | Two texts described things the app does not do | Corrected |
| TH-04 | No Regenerate title for a thread behind another computer | Offered |
| TH-18 | A question could not be closed without an answer | "Dismiss without answering", except for a resend hold, as on Web |
| TH-19 | A running child thread could not be stopped from its row | Stop |
| TH-20 | No fork from a row | Fork, and fork in a new worktree |
| RP-13 | A protocol mismatch looked like an empty list | The Threads tab names the side to update |
| NQ-10 | A branch had to exist | The branch picker creates the typed name |
| DV-08 | A branch switch in New Task gave up after 15 seconds | It waits 120 seconds, as other slow Git calls do. So does Create branch |
| CT-36 | A linked prompt showed raw `[Thread: ...](thread:...)` | It becomes a mention, and the agent gets the thread |
| CT-32 | An emoji before the caret moved dictated words | The caret is converted between UTF-16 units and characters |
| I-23 | Questions and decisions were plain text | Markdown, with links to threads, files and the web |

## Decisions

- Create branch is offered only for the project's own checkout. A new worktree starts from a branch that exists, as on Web,
  and a machine behind another one stays on its branch.
- A linked thread on a host the phone does not know stays as written. Without its host it would name a thread of the wrong
  computer.
- Fork is offered for a thread behind another computer only when that computer says it can (`remoteSideChatFork`).
- An approval's details stay plain text, because the person has to read the exact command.
- In past decisions the title is now the button. A button around the whole row took the taps on its links. The rest of the row
  still opens the thread.

## testTheThreadsTabShowsNoMadeUpFace on mac-studio

It failed there and passed on macbookpro2. The first guess was the display (one pixel to the point there, two here). Measuring
ruled that out: at one pixel to the point a face still covers about 100 pixels and the test asks for 40. A picture of the
screen showed the cause. On macOS 26.6 the list came to rest a little scrolled, with the first bot behind the header. On
macOS 27.0 it rests at its start. The test now puts the list at its start before it looks. It passed 3 of 3 runs on
mac-studio, and on macbookpro2. The app itself was not changed for this.

## testForkLoadsEarlierMessagesWhenThePageStartsAtThePrompt

This Build 24 test failed in two full runs and passed alone. Since Build 25 a thread reads the lines behind its first page by
itself, and on a busy Mac they arrived before the test looked. Waiting for them made the old test fail every time. The test
now holds the older page back until it has looked.

## Reviews

- Round 1 (3e69dc9df1): FAIL with three P1s. A lost start was repeated on the computer the draft had moved to, or with the old
  settings. A queued message uploaded its files again on each delivery, so the host refused the repeated request ID. Inbox
  waited again at every redial of a computer that is away. All three are fixed, each with a test that failed first. The second
  one needed a change in LiveGoatCoreClient+OutboxRetry.swift, outside this lane's files, which the coordinator approved. It
  also fixes queued chat messages.
- Round 2 (bf7f5c977b): FAIL with one P1. Dismiss waited for a field the host does not send, and the test's own fixture had
  added it. The rule is now Web's, and the fixture has the host's shape.
- Confirmation (bb6417f05b, approved by the coordinator): PASS. It named one P2, a swap of accounts for a moved draft that
  could start a task on an account nobody picked. The swap was removed afterwards, which restores that file to what round 2
  reviewed.

## Known gaps

- A draft moved to a computer without its account stops with "Model turned off for this project", which is the wrong reason.
  Picking another account solves it.
- Inbox can briefly show its empty state while the second dial of a launch is under way.
- A start whose answer was lost more than 30 minutes ago can still start twice, because the host forgets request IDs then.
- For a computer behind another one, the request ID of a start is kept in memory only, as before.
- On iPhone, taps on the text of a past decision may select it. The title and the rest of the row open the thread.

## Verification

- swift build --build-tests: 0 warnings.
- swift test on macbookpro2: 5377 XCTest tests with 0 failures (86 skipped) and 871 Swift Testing tests passed. Earlier full
  runs at a load of 30 to 80 had one or two failures each, in tests that passed alone.
- GOAT2Native Debug build for the iOS Simulator: succeeded, without warnings.
- Native ratchets 0 / 0. check-discipline against the base: 0 findings.
- Inbox, past decisions and Create branch were rendered on macOS and looked at in Light and Dark.

NOT RUN: the app on a simulator or a phone.
NOT RUN: lost answers, forks, Dismiss and branch creation against a live host.
NOT RUN: the full suite on mac-studio. Only testTheThreadsTabShowsNoMadeUpFace ran there.
