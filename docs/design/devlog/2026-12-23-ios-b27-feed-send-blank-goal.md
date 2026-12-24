# iOS Build 27: sending, the blank feed and one status line

Lane `goat2_ios_b27_feed_send_blank_goal`. `BASE_SHA=59f6fc17051acbc48ca1a04923ae29974ebdc54e` (tip of `goat2_ios_b26_i12_scroll_up_pagination`).
Central integration takes `BASE_SHA..HEAD` onto `goat2` after Build 26. The work follows the parity audit of 2026-12-23, Parts 1 to 4.

## What changed

### Sending (Part 1)
- A sent message shows its photos and files from the first frame. The text `Attachments: <name>` is gone from the thread, the outbox and the demo client.
- Photos are drawn from small copies made off the main thread, at most `attachmentMaxPixelDimension` on the longer side (`Core/Media/SentAttachmentOnPhone.swift`). A photo that already fits and is at most 256 KB is used as it is. Bot chat uses the same code through a type alias.
- One request ID goes from the tap on Send to the host's log line. The feed row belongs to that ID, so the row does not change when the host answers or its copy arrives first (`ThreadSentMessages.swift`). A wrong phone clock no longer moves the message.
- The picked files stay until the host's copy is in the feed. A file is never deleted while an upload may still read it. A message that waits and is sent again keeps its row and files too. The saved draft stays until the small copies are ready.
- When the send fails but the host's copy is already in the feed, the message counts as sent. It used to be offered again.

### Blank feed (Part 2)
- The feed is blank when it has rows, room for them, and none on screen. Following the end, a scroll and the end marker do not matter any more (`ThreadFeedBlankRescue.swift`).
- The way out is one point and back, then away and back within a screen of rows. After five quick tries it goes on every 500 ms until a row shows. It runs in a task of its own, which a page load does not cancel.
- A reader who left the end returns to the row they were reading, a search hit stays, and only a feed that follows the end goes to the end.
- Folds change rows without an animation. Only the chevron turns.
- A fold settles in 360 ms. Waiting for an older page is no fold and holds nothing back.
- Leaving the screen ends a scroll whose end was never reported.
- A work group keeps one row ID from its first call to its summary. "Thinking" looks at the state of the rows, no longer at an ID.
- When the tool-call setting hides everything, the screen says so.
- One log line, `Thread feed blank: ...`, names what tells the causes apart on a phone.

### One status line (Part 4, Option A)
- Goal, agents, background work and Persistence mode share one line of 44 pt plus an 8 pt gap above the composer (`ThreadStatusLine*.swift`). Time gives way first, then tokens, then the task name. State and agents stay. The largest text sizes use two lines and a symbol for Stop, and the line grows no further than the second accessibility size. The line and the sheet were looked at in nine languages, Light and Dark, and the line also at the largest text size.
- A tap opens a sheet with the whole goal, its numbers, Pause, Resume and Clear, and each agent and task. Clear asks first.
- Stop on the line ends agents or background work, never the running turn. With both it opens the sheet. Tasks that belong to the running turn have no Stop of their own, because the host has none for them.
- A finished goal shows until the next message.
- All nine languages have the words.

### Gaps against Android (Part 3)
- P3-A1: "Work locally" writes the start to disk before it leaves, and starts nothing when that fails. A lost answer is repeated with the same ID for 25 minutes, since the host forgets it after 30. Later the first tap says that the messages may have started, and the next one decides. A repeat that does not reach the computer keeps the record.
- P3-A2: a connected computer offers New project. A repeat after a lost answer uses the same ID. Publishing is offered for the chosen computer's signed-in GitHub account.
- P3-A7: a message opens no page of GOAT's own sites that pairs, signs in, decides or confirms a Git action, with `http` or `https` and with dot segments in the path.
- P3-B3: an artifact text of up to 1 MiB is readable offline. The total for one computer stays 1 MiB.
- P3-B1: `FileEditModel.swift` is not in this base. The change was made and tested on `6757000768a` (`goat2_ios_b26_i1_files_review`) and goes to central integration as `p3-b1-file-edit-drafts.patch` (SHA-256 `b6ba184847e05d7473e4c365c6dc0c487f39f5c3044e9435dbd25138d8d2a630`). It is not in `BASE_SHA..HEAD`.

## Decisions and what is left out
- Bot chat keeps its own status row. `Features/Bots/**` belongs to another lane.
- P4-3, the empty Browser card, is in `Features/LiveView/**` and belongs to another lane.
- Audit P1-7 (a bot chat bubble gone for one refresh) belongs to the bot lane. IB-10 (cards above the composer resize the feed) and IB-11 (one white frame without a loaded thread) were not in the lane's scope and are open. The task list banner stays where it is and is no part of the sheet.
- The host has one Stop for all tasks of a thread, so several tasks share one button.
- `ThreadFeedRowPlaces.hidesRowsForTesting` exists in debug builds only. A test cannot make a lazy stack drop its rows.

## Proof

Failing first, on the base:

| Tests | Result on `59f6fc1705` |
|---|---|
| `Build27SendTests` | 10 tests, 23 failures |
| `Build27BlankFeedTests` (simulator; the base got the test hook only) | 3 of 7 tests fail: a reader away from the end, during a page load, after a fling that never ended |
| `Build27WorkGroupRowTests` | the row changes from `live-activity-row` to `work-toggle:...` |
| `Build27ParityTests`, restart tests in `Build25WorkLocallyTests`, the fold animation check | 7 tests fail |
| Part 4 rules (`testGoalAndRunningWorkAreOneLine`, `testStopOnTheLineEndsBackgroundWorkAndNotTheTurn`, `testClearingAGoalAsksFirst`), written against the old views | 3 of 3 fail: 162 pt instead of at most 52, Stop interrupts the parent turn, Clear acts at once |
| `Build27FileDraftsTests` on `6757000768a` with an empty store | 8 tests, 11 failures |

The other four `Build27BlankFeedTests` pass on the base too. They guard behavior and are no proof of a fix. The other tests of the status line, the slower rescue and the sheet use new types and do not compile on the base.

On the branch:

| Check | Result |
|---|---|
| `swift build --build-tests` after deleting `.build` | exit 0, 0 warnings |
| `swift test` | 5608 tests, 86 skipped, 2 failures. Both fail on the base too: `Build24BotsTests.testTheWorkDotStopsWhenTheAppGoesAway` and `Build24IntegrationTests.testTheThreadsTabShowsNoMadeUpFace`. The second one passed on this machine earlier in the day and now also fails on the untouched base |
| 22 feed, send, scroll and composer suites on `GOAT Dev iPhone` | 178 tests, 1 skipped, 2 failures. Both '/' menu layout tests (`S8P11ColumnKeyboardIOSTests`, `S8P11ComposerSlotIOSTests`) fail with the same numbers on the base |
| `GOAT2Native` Debug build for the simulator | BUILD SUCCEEDED |
| `node scripts/check-ratchets.ts`, `node scripts/check-discipline.ts <base> HEAD` | pass, 0 findings. No production Swift file reaches 800 lines |
| P3-B1 patch on `6757000768a` | `Build27FileDraftsTests` and `Build26FilesReview*`: 55 tests, 0 failures. `git apply --check` passes on that commit |

All of these ran on `15aaa3e119`, except the complete ratchet run and the patch tests. The complete ratchet run was on `a6b5dd69ef` plus one test change. `scripts/check-native-mobile-ratchets.ts` passed on the last code.

## Review
- Plan audit: 12 findings, all folded into the plan or listed above as left out.
- Independent review of `59f6fc1705..2c6a42e18c` and of the P3-B1 patch (`anthropic/claude-opus-5-6`, high): PASS, no P0 or P1, five P2 and five P3.
- All five P2 are fixed in `a6b5dd69ef`. With the fixes for the reading place, dot segments in links, the row of a waiting message and the saved draft switched off, their tests fail.
- P3 fixed: Stop refuses while a turn runs or starts as far as the phone knows, a removed computer leaves no start behind, no repeated disk check, no old rescue that clears a new one, and one folder for each computer in the P3-B1 patch.
- P3 open, both in the P3-B1 patch: the kept text is read on the main thread when a file opens, and the text of a deleted thread stays until its computer is removed.
- Round 2 of `2c6a42e18c..8e2c722d07` and the updated patch: PASS, no P0 or P1, two P2 and two P3. Both P2 are fixed in `15aaa3e119`: links with empty segments or encoded slashes before `..`, and a feed that did not follow the end again after a rescue. That last commit had no review of its own, because two rounds are the limit.
- P3 open: a message that was edited while it waited can show twice for a moment, when the host's copy comes before the answer to a retry.

NOT RUN: a phone, a live host, a signed or Release build. The owner's blank feed was not reproduced from a recording. The tests make the feed believe that its rows are gone.
