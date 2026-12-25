# iOS Build 33, lane 10: fast recovery of threads, bot chats and pictures

## Goal

With the app open on a phone network, a thread or bot chat that lost its connection is current again within seconds, and its pictures load. The owner
reported a thread that said "Slow connection, showing saved messages" for more than 20 minutes on full 5G, with two pictures that kept spinning.
In the background the app does no work for this.

Status: done on b36b75bd95 and pushed. Build, full suite, iOS type-check and review passed. No pull request and no TestFlight build, as the brief asks.

## Baseline & Audit Evidence

Baseline 009d00126f. Found by reading the code:

- A silent socket was asked for a sign of life after 20 s and had 8 s to answer. A keepalive of the relay counted as an answer of the host.
- A dial that hung was cancelled after 18 s, and the app looked for one every 12 s.
- A thread asked again on a new socket only when it had been offline before. After a slow answer it waited for a frame that a dead feed never sends.
- A bot chat waited up to 30 s between tries, and at least 2 s after its computer was back. Returning to the app kept the old failures.
- Pictures did not notice a new connection, and a download that hung on the old one kept every tile waiting.

## Decisions

- **Limits in the foreground.** Heartbeat 8 s, probe 3 s, look for a hanging dial every 5 s, dial 8 s, feed of a thread 0.5 to 8 s. They are in
  `LiveGoatCoreClient+FastRecovery.swift`. This is sooner than the retry policy of the React Native client, on purpose.
- **Only the host proves that it is there.** `ping` no longer satisfies a probe and no longer counts as heard.
- **A slow read asks its socket.** After 3.5 s (bot chat) or when the thread turns slow, at most once per 5 s and machine. A socket without an answer is
  closed, the Pen paths are reset, and the machine is dialled again.
- **A slow link is not a dead one (review round 1, P1).** Only whole frames are heard, so an answer can wait behind a large page. After a probe closed a
  socket, the next one waits twice as long, up to 30 s, until 120 s passed without another closure or the app was in the background. At first an arriving
  page reset this. Review round 2 (P1) showed that the short newest page then brought back the short wait for the 500 lines behind it, without end. For
  the same 120 s, older lines are asked for 100 at a time, and as many lines are read as before. A large page on a slow link can still cost a few connections before it arrives.
- **Dial limit.** The brief asks for 8 s, and Pen itself allows up to 15 s. A dial after a cancelled one gets 16 s.
- **Threads.** Every state that is behind reads again on a new socket. Reads that wait on the old socket are given up. A slow answer is tried again after
  1, 2, 4 and 8 s while the thread is on screen, and its row offers Retry.
- **Bot chats.** Tries after 0.5, 1, 2, 4 and 8 s. A computer that is back is asked after 150 ms. Returning to the app forgets earlier failures.
- **Pictures.** They load again on a new connection. A picture that failed for another reason than the connection does so three times, then it waits for
  Retry. A computer that is away or a timeout does not count.
- **Background.** A bot chat that fails while the app is in the background is not tried again before the return.
- **Overtaken answers in bot chats.** A late older answer took the chat back to an earlier line, but the chat still believed that it reached the newer one.
  The next page could then follow with lines missing and nothing that said so. The fault is older than this lane, and more reads make it more likely. The
  chat now remembers the line it really ends at. Reads are also numbered when they reach the store, and one that a later read overtook is ignored.

## Existing tests that changed

- `Build24BotsTests.testTheWaitGrowsToHalfAMinute` is `testTheWaitGrowsToEightSeconds`, because the waits are shorter.
- `Build25SlowNetPresentationTests.testEveryStateReadsAsSpecified` expects Retry in the row of a slow connection.
- `Build31BotHost` answers when the phone asks for a sign of life, as a computer that works does. `FakeNativeClientBridge` got a hook for that.

## Active Branches/SHAs

| Branch | Scope | Commits |
|---|---|---|
| `goat2_ios_b33_l10_fast_5g_recovery_threads_bots` | this lane | a5a4f92196 failing tests, 6bd742f5e4 fix, 470e2de465 slow links, 054d98cf4c tests, f842bda1c8 overtaken answers, 89ccca01c0 test helper, 6d45ff33be and 107a3ca731 answers to the review, b36b75bd95 file length |

## Verification Proofs

- Reported by the build lane, macOS, a5a4f92196: `Build33DeadSocketTests` 12 tests, 11 failed with 17 assertions. The guard
  `testAnAnswerOfTheHostKeepsTheSocket` passed.
- Reported by the build lane, macOS, 470e2de465: `swift build --build-tests -Xswiftc -warnings-as-errors` exit 0. Focused suite 524 tests, 1 skipped, 2 failed.
  - `Build25SlowNetPresentationTests.testEveryStateReadsAsSpecified`: 0 of 3 alone. The new assertion was wrong where there is no row. 054d98cf4c corrects it.
  - `Build31BotHistoryTests.testARefreshThatGetsAnOlderAnswerCatchesUpByItself`: messages were missing. 3 of 3 alone. The cause is not confirmed. The
    overtaken answer above would look like this.
- Observed on f842bda1c8: native ratchets and discipline 0 findings.
- Review round 1 on 6bd742f5e4: 0 P0, 1 P1. 470e2de465 answers it.
- Review round 2 on f842bda1c8: the same P1 was still open for a large page behind a small one. 6d45ff33be answers it and the P2s.
- Check of 6d45ff33be by the same reviewer, from the source: 0 P0, 0 P1. Its two P2s, a gap that stayed open because smaller pages read fewer lines and a
  test that waited for a read nobody asked for, are answered in the commit after it.
- Reported by the build lane, macOS, 054d98cf4c: warnings-as-errors build exit 0. Focused suite 525 tests, 1 skipped, 0 failed.

- Reported by the build lane, macOS, 054d98cf4c: full suite 7,109 XCTest, 94 skipped, 1 failed, and 904 Swift Testing passed.
  `Build26TerminalLiveViewArtifactsTests.testAPageAskedForWhileOfflineOpensOnceConnected` failed once. It passed 3 of 3 alone there and on the baseline, and in
  both later full suites. This lane does not change the remote browser. The cause is not known.
- Reported by the build lane, macOS, 107a3ca731: `Build33FastRecoveryTests` and `Build31BotHistoryTests` 10 of 10 runs each. The full suite had one failure,
  `testGoatBotFullSourcesPassNativeDesignGate`: `GoatBotFullModels.swift` had 602 lines of 600. b36b75bd95 moves one computed property.
- Reported by the build lane, macOS, 107a3ca731 with eight fixes switched off: all eight tests failed on an assertion. They cover small pages after a closure, the
  longer second dial, the overtaken answer (two tests), the background (two tests), and pictures on a new connection and after a timeout.
- Reported by the build lane, macOS, **b36b75bd95**: `swift build --build-tests -Xswiftc -warnings-as-errors` exit 0 without warnings. `swift test` without the
  three link tests of `Build26NewTaskListInboxTests`: 7,116 XCTest, 94 skipped, 0 failures, and 904 Swift Testing passed. Generic iOS Debug build with
  warnings as errors exit 0 without warnings, without the Rust core.
- Last review on b36b75bd95, from the source: 0 P0, 0 P1.
- Observed on b36b75bd95: native ratchets and discipline 0 findings.

NOT RUN: the three link tests above, a build with the Rust core, a simulator, a physical phone, VoiceOver, a throttled network, real 5G and the opt-in CI
jobs.

## Open Gaps

- The transport could say when it last received bytes. A probe would then never close a connection that a large page is still using.
- After several closures within 120 s a dead connection can stay unnoticed for about 46 s, in a rare order of events about 68 s.
- Bot chats number their pages under one lock for the whole app, which also covers saving a page.
- When a log was rewritten, or a page is empty, the same older page can be asked for up to 20 times (gap) or 40 times (dropped window). It ends by itself. Stopping when a
  page does not move the start would avoid it.
- A network change with the app open keeps the longer probe wait. Clearing it could bring the endless reconnect back on a connection that changes often.
- `testTheLinesBetweenComeInSmallPiecesAfterTheirSocketWasClosed` could fail in an unlikely order of events. Releasing older pages before the probe would
  rule that out.
