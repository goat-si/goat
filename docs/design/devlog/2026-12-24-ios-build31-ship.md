# iOS Build 31: release

## Goal

TestFlight 1.0.0 (31) of the native iOS app with five Build 31 lanes: one tab per provider with an account menu (L1), bot conversations that open
in Bot Chat (L2), bot chat history, sync and the compact model button (L3), stable history of a running thread (L4), and the legal page and
declined secrets (L5). Each lane has its own entry, `2026-12-24-ios-b31-*.md`.

## Baseline

- App code dfa268bc52, on goat2 b27963d2f4. Newer goat2 commits are left out of TestFlight on purpose, because they were not part of the review.
  They were merged afterwards for the pull request.
- The last commit before the archive, dfa268bc52, changes one test. The app sources are those of the reviewed head 1815942bba.

## Decisions

- **Which bot conversations stay threads.** A chat tab known to be closed and a channel's conversation (Slack, Discord, Telegram) open as a thread,
  because Bot Chat would show a different chat. Android does the same.
- **The archive was compiled on a second Mac.** The local build got too little processor time. The second Mac had already compiled the same code
  without signing, with Xcode 27.0 (Build 30 used 27.2). The checksums of all app sources and of the Rust library match this branch. It was signed
  here, exported for the App Store, and its entitlements are identical to Build 30.
- **Upload before the repeated test runs.** The owner asked for it at once after the live check.

## Review

Independent review by Claude Opus 5.6 at high effort, reading only.

| Head | Scope | Result |
|---|---|---|
| 307d131d85 | L1 and L2 joined, and their late commits | 0 P0, 0 P1, 1 P2, 5 P3. The reviewer later withdrew the P2 |
| d5cc3eefae | fixes after that | 0 P0, 0 P1, 0 P2, 1 new P3 |
| 1815942bba | L3, L4 and L5 joined | 0 P0, 0 P1, 1 P2, 6 P3 |

## TestFlight

- App Store Connect build 2a91ea69-24a3-40d3-b9a8-956cd31dbdad. Uploaded 2026-12-25 01:01 KST. VALID and in testing for Internal and GOAT 2 Native
  Beta, seen at 01:05 KST.
- Signed IPA: Apple Distribution, si.goat.goat2.native 1.0.0 (31), name GOAT2, release Pen channel, signature verified, the app's dSYM matches, no
  TestFlight link. 89,883,662 bytes (Build 30: 89,868,827). Main binary 109,373,472 bytes (108,827,504).
- Required-reason APIs in the archived binary: `stat`, `statfs` and `fstatfs`. The privacy manifest covers them and is unchanged.
- App Store Connect warned that `GoatClientCoreFFI.framework` has no dSYM. Crash frames inside it may show without names.

## Verification Proofs

- Rust core built again from d5cc3eefae, because goat2 had changed it: 3,054 exported functions in each slice, no `ring`. The later lanes change no Rust.
- macOS, `swift build --build-tests -Xswiftc -warnings-as-errors`: 0 warnings on 1815942bba and dfa268bc52.
- macOS, `swift test` without the three link tests of `Build26NewTaskListInboxTests` that wait for a mouse-up:
  - 1815942bba: 6,827 XCTest, 92 skipped, 1 failed. 904 Swift Testing passed.
  - dfa268bc52: the first run hung in `testSL06_ADrainLeavesASaveThatIsStillRunningAlone` and was stopped. The second had 6,827 XCTest, 92 skipped, 2
    failed, and 904 Swift Testing passed. The two are `testNothingIsMissingAfterALongTimeAway` (below) and `testTimeGrowsWithTheTextOnly`, a
    timing check missed by 0.3 percent that passed 20 of 20 alone.
- iOS 27.3 simulator without the Rust core, 1815942bba: all 233 tests of the Build 30 and 31 files passed. The second part had 1,702 passed, 17 skipped
  and 3 failed, and 152 Swift Testing passed. Two failures are known. The third was a test process that was killed without a message and
  passed 10 of 10 alone.
- Native ratchets and discipline: 0 findings.

Release apps on the iOS 27.0 simulator, in Korean, driven through Phone Use:

- The shipping variant opens past the splash screen in Light and Dark, and the tab names fit.
- The Dev variant, paired to an isolated seeded computer:
  - Bot chat with 32 questions: scrolling up reached the first message. On the way down questions 1 to 22 came in order, each once. The rest was not
    counted.
  - Two lines in the composer: only the provider logo and the chevron. The text was still there after other screens were opened.
  - Model picker: one Codex tab and one menu with both accounts.
  - A link to the bot's conversation opened Bot Chat.
  - Settings, GOAT2 정보, 법적 고지: the page loaded and closed.
  - A declined secret request: no red error, and the agent got "declined".

## Two tests that were wrong

- `testNothingIsMissingAfterALongTimeAway` failed 11 of 50 runs alone. The background read of the first 100 lines took its page while the test was still
  adding turns, and the refresh shared that answer. The app knows this case and reads once more. The test looked before that. It now waits for the
  first page. `testARefreshThatGetsAnOlderAnswerCatchesUpByItself` forces the order and checks that the chat catches up without another event.
- `testStalledBotHydrationRPCDoesNotBlockWorkspaceSnapshotBeyondGraceWindow` read a request that was not sent yet and crashed. It now
  waits until the client has the request open.
- At 2151bd27f9 on macOS, both history tests passed 50 of 50 alone. The full run without the same three link tests had 6,828 XCTest, 92 skipped, 0
  failed, and 904 Swift Testing passed. The hydration test passed 49 of 50. Its wait ended too early, which a debugger proved, and the wait was
  changed after that run.

## Open

1. **P2:** after a long absence on a slow link, a bot chat can show old and new messages next to each other without saying that some are missing. No
   message is lost, and it heals when the read ends or the reader scrolls to the top. Planned for Build 32.
2. `testTheChatStaysAtTheEndOfAFastReply` failed 6 of 10 runs at 1815942bba and 4 of 10 at d5cc3eefae. Load alone does not explain it. During a very fast
   reply the chat can fall behind its end for a moment. Every failure was in the looks during the reply.
3. The sheet for the reasoning level is partly English in Korean ("Standard", "has no reasoning levels to choose from").
4. The dSYM of the Rust framework is missing in the archive.
5. The hang of `testSL06_ADrainLeavesASaveThatIsStillRunningAlone` happened once, and its cause is unknown.

NOT RUN: a physical iPhone or iPad, VoiceOver, iOS 18 and 26, and the opt-in CI jobs.
