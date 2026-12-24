# iOS Build 30: release

## Goal

TestFlight 1.0.0 (30) of the native iOS app with four Build 30 lanes: translations (L1), stability (L2), scrolling and the composer (L4)
and several accounts of one provider (L5). Each lane has its own entry, `2026-12-24-ios-b30-*.md`.

## Baseline

- App code 30385f7f1f, on goat2 ffc498361c. goat2 895d5ac1c8 (#7232, cloud sessions) came later and is left out of TestFlight on purpose. It
  changes the Rust core and was not part of the review.
- Lanes merged in the order L1 19339d43bb, L2 0aa986f64b, L4 8e89e18faa, L5 9be8171f01. No text conflicts.

## Decisions

- **Bot chat rows.** The merge was clean and did not compile. L2 gave the bot chat an `isLazy` argument for a row marker that no longer has it
  after L4. The argument only fed a hook for blank feeds that the bot chat never used, so it is gone. L4 solved the same in 47b3c8ddc6 by
  bringing the argument back. The review found both equal for the bot chat.
- **Composer.** The composer of a thread gets the model and all models, so an account called "work" shows its brand. The fallback picker
  takes back a waiting switch, as the other picker does.
- **Approval buttons.** "Approve", "Deny", "Reject", "Approve for session" and "Allow for session" follow the language of the app. The
  decision that is sent does not depend on the text.
- **Catalog.** 3,901 entries in nine languages: the 3,871 of L1, 26 texts about accounts and the four other approval words. None dropped, changed or empty.
- **A reader of tool rows (P2 of the review).** When a turn folded and a queued message started the next one, a new short row could be taken for
  the tool row that had been read, and the reader went past the whole answer. Only the row of a reply being written is looked for now, and only
  a new answer can be it.
- The unsent text of a bot chat stays out of this build by decision of the coordinator. See Open.

## Review

Independent review by Claude Opus 5.6 at high effort, reading only. It covered the last fixes of L2, L4 and L5 that no one had read, the
merges and the integration.

| Round | Head | Result |
|---|---|---|
| 1 | edde6d70c4 | PASS, 0 P0, 0 P1, 1 P2, 2 P3 |
| 2 | 30385f7f1f | PASS, 0 P0, 0 P1, 0 P2, 1 new P3 |

## TestFlight

- Pull request: https://github.com/goat-si/goat/pull/7244.
- Archived and uploaded from 30385f7f1f before the pull request, by order of the owner. App Store Connect build
  6a3fdde5-9962-4866-9a0c-363320ab3681. VALID and in testing for Internal and GOAT 2 Native Beta since 2026-12-24 16:33 KST.
- Signed IPA: Apple Distribution, 1.0.0 (30), name GOAT2, release Pen channel, signature verified, dSYM matches, no TestFlight link.
- Required-reason APIs in the archived binary: `stat`, `statfs` and `fstatfs`. The privacy manifest covers them (file timestamps, disk space) and is
  unchanged.
- Archive and both Release simulator apps with the Rust core linked: 0 warnings.

| Bytes | Build 29 | Build 30 |
|---|---|---|
| Signed IPA | 88,284,360 | 89,868,827 |
| Archived main binary | 107,605,568 | 108,827,504 |
| Rust library, device slice | 57,678,024 | 58,384,344 |

## Verification Proofs

On 30385f7f1f:

- Mac with macOS 26.6 and Xcode 27.3: `swift build --build-tests -Xswiftc -warnings-as-errors` without warnings. `swift test`: 6,646 XCTest, 90
  skipped, 0 failures, and 904 Swift Testing passed. Left out are the three link tests of `Build26NewTaskListInboxTests`, which wait for a mouse-up.
- Simulator with iOS 27.3, without the Rust core, 115 classes: 846 tests, 6 skipped, 3 failed. Two are the known `S8P11` tests of the slash
  menu, the third is `testAllSevenPullRequestMenusAre34PointsHighIn44` of the Build 28 record. All Build 27, 29 and 30 feed suites passed.
- `testTheNextTurnDoesNotTakeAReaderOfToolRowsAlong` failed before the fix.
- Rust core built again from this head, because #7231 changed it: 3,040 exported functions in each slice (3,008 in Build 29), no `ring`.
- Native ratchets and discipline: 0 findings.
- The branch merged with goat2 895d5ac1c8, without a conflict: build without warnings, 6,661 XCTest, 91 skipped, 0 failures, 904 Swift Testing passed.

Release apps on the iOS 27.0 simulator, in Korean, driven through Phone Use:

- The shipping variant opens past the splash screen into the live first screen and keeps running.
- The Dev variant, paired to an isolated seeded computer:
  - Long thread, nothing running: after slow drags every row stayed where it was let go, and a fling rested where it stopped. On the way down
    the feed reached its end without a step back, and Latest went away.
  - The same thread while tools ran: the rows stood at the same points in five looks over 30 seconds.
  - Composer during the run: "무엇이든 물어보세요", and Hangul from the Korean keyboard. The messages above did not move.
  - Return for a new line, measured in the same thread with nothing running: the composer grew from 36 to 56 pt, and the seven rows still on
    screen stood at the same points before and after. The draft with its new line was still there after leaving the thread.
  - Approval in the Inbox: 취소, 거절, 항상 허용, 승인. A tap on 승인 reached the computer as "allow once". The card is readable in Dark too.
  - Model picker: "Codex" and "work" as tabs of their own, and the picked account in the composer.
  - Library > Memory in Korean, and the 3D face in the Bots list.

## Open

1. **P1, older than this build:** text that was not sent in a bot chat is lost when the chat is left. It is kept only in memory. Found by the
   live check of Build 29 (3 of 3 times). Threads keep their drafts. Planned for Build 31, and named in the notes for testers.
2. **P2, probably worse through this merge, cause not found:** `testAReaderOfTheBotChatKeepsTheirPlace`. On iOS 27.3 it failed 11 of 29 runs
   alone on this branch and 0 of 20 on L2 alone. The load of the Mac was not the same for both. In ten rounds that took turns it was 1 of 10
   against 0 of 10, at a load of about 12. A reader who scrolled up in a bot chat can lose their line while a fast reply is written. Of the code
   L4 changed, the bot chat uses the row marker, which now reports its layout, and the rule for a chat stuck past its end. Look there first.
   `testTheChatStaysAtTheEndOfAFastReply` fails under load on both: 13 of 29 here, 3 of 20 on L2, and 0 of 10 on either when the Mac was
   quieter. On iOS 26.0 both failed 3 of 3 on L2 alone, as reported by L4.
3. P3: the row of the next reply that is being written can claim the remembered place of an earlier one, within five seconds and only when both
   have about the same height. Fix: leave the ID of the streamed row out of the rows that arrive.
4. P3: a link that names a paused account opens another account of that provider without a notice.
5. P3: adding a provider account twice is possible when the answer of the computer is lost. No computer offers this to phones yet.
6. Some work-log words and the VoiceOver labels "Scroll to end" and "Start live voice" are English in Korean.
7. The Rust library has no debug symbols in App Store Connect, so its frames in crash reports have no names.

NOT RUN: Return while a turn runs on the live app, a physical phone, two real computers, VoiceOver, iPad, iOS 18 and 26 simulators, the
simulator suites with the Rust core linked, the simulator suites on the branch merged with a newer goat2, the opt-in CI jobs, a check of the
translations by native speakers.
