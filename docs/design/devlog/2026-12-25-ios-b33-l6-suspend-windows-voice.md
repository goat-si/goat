# iOS Build 33, lane 6: visuals, windows, calls and queued messages survive a failure

Five findings of the pre-launch audit: P1-3, P1-4, P2-8, P2-9 and P2-11. Base `009d00126f`, branch
`goat2_ios_b33_l6_suspend_loopback_multiwindow_voice_p1`. All paths are below `apps/mobile-ios/`.

## Causes and changes

| Finding | Cause on the base | Now |
|---|---|---|
| P1-3 HTML visuals and MCP cards stay broken after iOS suspended the app | `LiveLoopbackAssetServer` kept the port of a socket whose `accept` had failed, so `ensureStarted` handed out a dead address until a restart | The listener closes in the background and opens again in front. A failed `accept` clears the state. The old port is taken again when it is free. If it is not, `ThreadFeedAttachmentURLCache` moves a saved address to the new port, or drops it when the page is gone. A lost connection to the computer no longer deletes its pages. They stay until they expire, or until the computer is removed |
| P1-4 closing one of two iPad windows stops reconnects in the other | Each window overwrote the shared presence, and the last word of the closing one was `visible = false` | `ScenePresenceRegistry` joins the windows. The app is visible while any window is. A window's part ends with the window |
| P2-8 a PCM call goes silent and looks alive | `recoverFromConfigurationChange` swallowed the error. A second try returned early, because the engine was gone | It throws, also when the audio session or the microphone does not come back. The call tries twice more, then ends with the microphone message and Try Again |
| P2-9 an answer in a call is lost | The request was marked as decided before it was sent | The mark goes back when sending fails. The card says "Not sent. Check the call and try again." in nine languages, with an error haptic and a VoiceOver announcement |
| P2-11 pairing again deletes queued messages | A saved computer list that could not be decoded read as an empty list | It reads as unread, like a Keychain failure. The next pairing replaces the damaged list |

## Decisions

- The same port comes first, because a card on screen does not ask for its address again.
- The accept loop alone closes its descriptor. `suspend()` wakes it with one connection to itself. Closing it from another thread could hit a
  descriptor that was given to somebody else meanwhile.
- Keeping the pages through a lost connection needed four lines in `LiveGoatCoreClientFrames+BotSettings.swift`. The first review found this: a long
  suspension also costs the connection, so the listener alone was not enough. The coordinator approved the file.
- The server also opens on `willEnterForeground`, before the first window is active, and by itself when a listener dies in front.
- Each new try of the audio engine is an event in the call's queue. An interruption that caused the failure is handled before it and cancels it.
- With two focused windows, the threads of both count as on screen. The tab and the bot come from the window that changed last.
- The line under the card needed three lines in `LiveVoiceV2OverlayView.swift`. The coordinator approved it. Its words are in
  `LiveVoiceUnsentDecision.swift`, and `Localizable.xcstrings` is unchanged.

## Proof

- Red first. On the base: a new visual never loaded after the socket was reclaimed, the listener stayed open in the background, the open window
  had no reconnect, a second Approve was not sent, and the queued message was gone. A lost connection deleted the page before that fix. For P2-8 and for the
  listener that opens by itself, the old behaviour was put back into the new code, and the tests failed.
- The window test hosts two real `GoatAppRootView`s and sets their scene phases.
- The server alone, outside the app, on an idle Mac: 1,500 rounds of suspend and of a reclaimed socket, 0 failures, longest wait 10 ms.
- The new line was rendered from the call screen, light in English and dark in Korean, and looked at.

- `swift build --build-tests` with warnings as errors: passed. `GoatMobileiOSCore` for the iOS device SDK, without a Simulator: passed, 0 warnings, at
  `161ceeddc0`. After that only a comparison of times and a value for tests changed.
- `swift test`, without the three link tests of `Build26NewTaskListInboxTests` that wait for a mouse-up. Before the review fixes: 7,092 XCTest, 94 skipped,
  0 failures, and 904 Swift Testing passed. At the code head `6ab8b7e4fc` there was **no full run without a failure**: two runs of 7,094 tests had one failure
  each, a different one. Other lanes used this Mac, and its load rose to 311. `Wave7DThreadFeedQualityTests` missed a limit of 0.15 s by 0.0006 s, and
  `Build25SlowNetThreadOpenTests.testASavedApprovalWaitsForTheMachine` failed a check that depends on time. Each passed in the other run and alone.
- Native ratchet for iOS and `check-discipline.ts`: passed, 0 findings.
- Independent review (Claude Opus 5.6, high): round 1 found one P1, fixed. Round 2: PASS, 0 P0, 0 P1. The last commit changes a comparison and tests, and
  came after round 2.

## Open

- P2: when the port moves and the web process of a card on screen ends, the card in a bot chat keeps the old address
  (`GoatBotSentAttachmentsView.swift`, `syncURL: nil`). A thread card follows once it is drawn again. It takes another app on the old port to get there.
- P3: kept pages can use more memory, up to 25 MB each until they expire. A total limit is missing.
- P3: an answer whose sending fails after it arrived is shown as not sent, and a second tap sends it again. Whether the computer ignores the second one was not checked.
- P2: after a damaged computer list, only the first computer that is paired again keeps its queued messages for certain. The new list is saved
  then, and the other computers of the damaged list count as not paired. A fix needs the list of queued machines in the pairing code.

NOT RUN: an iPhone, an iPad or a Simulator. The shared Simulator was reserved. Before release check a visual after a few minutes in the background,
two iPad windows with one closed, and a voice call while the audio route changes.
