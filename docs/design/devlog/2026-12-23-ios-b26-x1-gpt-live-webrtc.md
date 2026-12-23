# iOS Build 26, lane X1: GPT Live over WebRTC

Branch `goat2_ios_b26_x1_gpt_live_webrtc`, from `17c6ac7a24` (Build 25 is `cbaa66e8a0`). Input: section 7 and the voice rows of the
Build 25 parity audit. Only `apps/mobile-ios/Sources/Features/Voice`, the iOS tests, three new texts and this file changed.
`Package.swift` is untouched and no library was added.

## What changed

- **BO-06, calls through ChatGPT sign-in or an OpenAI key.** The phone opens the connection in a hidden `WKWebView`, as the React Native
  app does. `LiveVoiceRtcPage.swift` is the page, `LiveVoiceRtcPeer.swift` its owner, `LiveVoiceOpenAIChannel.swift` the reader of the
  `oai-events` channel, and `LiveVoiceV2SessionController+Calls.swift` ties them to the call.
- **D2-NEW-06, local speech that answers.** Each finished sentence goes to the thread or bot through the call its composer uses. The phone
  reads the answer from the chat and speaks it (`LiveVoiceChatTurns.swift`). The microphone is closed from the sentence until the
  answer was spoken, because the phone would otherwise hear itself.
- **D2-NEW-08, a locked phone.** Leaving the app closes the microphone and keeps the call. Coming back restores what the person chose. A
  connection lost meanwhile is made again on return.
- **D2-NEW-09, auto-lock.** `VoiceScreenAwake.swift` keeps the screen on during a call or a dictation and then restores the earlier setting.
- **D2-NEW-48, Silence replies**, beside the level meter. The order of the call's main controls did not change.
- **D2-NEW-49, voice settings** cannot be saved before they were read.

## Decisions

- **Order of connections:** ChatGPT sign-in, OpenAI key, Gemini, Grok, local speech. The first two follow the web app's automatic order
  (`apps/web/src/voice/liveVoiceCapabilities.ts`). A computer that offered Gemini and ChatGPT used Gemini in Build 25 and uses ChatGPT now.
- **The answer is applied after the computer's socket is open**, as in React Native. Nothing the provider says can then be lost.
- **Start timeout 40 s.** The computer allows itself 35 s. Opening the socket keeps its 15 s.
- **A web view without WebRTC** says so before any offer. The call then uses the computer's next connection. A refused start is reported
  and never retried on another connection.
- **OpenAI tools:** the phone offers the proposal to send to this chat, `end_call`, and `stay_silent` for bots. The web app's tools that read
  other threads are not offered, because they need data this screen does not hold. The computer already gives the call its history.
- **Local answers use the phone's own voice.** The shipped core cannot fetch speech made on the computer (`synthesizeLiveVoiceByokTts`).
- **An existing test changed.** `LiveVoiceV2ParityTests` expected the background to end a call, which D2-NEW-08 reverses.

## Proof

- Red first: five tests failed on Build 25 behaviour (`e7897ab0ba`) before any source changed.
- The page test runs the real page in the system's WebKit on macOS with a made-up microphone and a second peer. It makes an offer, connects,
  carries provider events both ways, obeys mute and silence, and ends the microphone track on stop. A second test shows that the web view
  is released.
- The live client test checks the `send_input` calls for a thread and for a bot, and the answer read from the page.
- A second live client test reads a busy chat line by line from its log. The answer is the one of the call's own turn.

## Review, round 1 (`0c9bce10f5`, FAIL)

- **P1, fixed.** In a busy chat the running turn's text was spoken as the answer. The reader now waits while the message is queued and
  leaves out what other turns wrote.
- **P2, fixed.** Words finished after mute or lock are not sent. An answer is not spoken over a phone call. Answers stay under their
  questions after a reconnect.
- **P2, open.** Local answers ignore the speaking provider chosen in settings. The shipped bridge refuses the request for speech made on
  the computer, because the Rust core cannot return the sound of a POST. That needs a change in the core.
- **P3, fixed.** A reconnect that fails while the phone is locked waits for the return. Typed text on an OpenAI call keeps to the
  computer's limit and waits for the channel.
- **Found while checking the P1 fix, fixed.** The live words of an answer were hidden when an earlier turn had been writing.

## Review, round 2 (`a6d177d7e5`, FAIL)

- **P1, fixed.** In a bot chat a long turn looked finished, because the bot's page holds the newest 100 lines and no longer the start of
  the turn. The call then spoke text from the middle of the turn, or of an earlier turn, and lost the answer. The state of the turn now
  comes from the same chat read as a thread, and the words still come from the bot's page. The live client test runs turns of 120 steps
  for a thread, a bot, and a bot that answers with a notice. It failed for the bot before the fix.
- **Cost.** A call with a bot over local speech reads the chat twice for each change.

## Confirmation (`c789b02925`, PASS)

The reviewer repeated the round 2 failure in eight sequences and found no P0 or P1. Open, for a later change:

- **P2.** A bot of a Pool Hub that is missing from the fleet list: the thread read is empty, so words of another turn can be spoken.
- **P2.** "Steer now" on the waiting voice message: its answer is neither spoken nor shown.
- **P3.** Two reads more than a page apart, without a running state for the chat: words from the middle of the turn can be spoken.
- **P3.** A call with a bot marks its chat as the thread on screen while no thread screen is open, and does not undo that.

## Checks

- `swift build --build-tests`: 0 warnings.
- Full `swift test` at `c789b02925`: 5,381 XCTest (86 skipped) and 871 Swift Testing tests, 0 failures. The build machine was under heavy
  load, and three other full runs of that commit each failed in one or two tests of other features, mostly different ones each time. Six
  such tests, run by themselves, passed 10 of 10. This branch changes no source outside the Voice folder.
- The page test failed once in a full run. Its two sides now exchange addresses as they appear, and it has passed in every full run since.
- `GOAT2Native` Debug for the simulator: succeeded without the Rust core, whose iOS targets are not installed on the build machine.
- `ios-swift-file-lines-over-800`: 0 / 0. `check-discipline` from `17c6ac7a24`: 0 findings.

NOT RUN: a real call on a phone (Bluetooth, echo, a locked phone, ChatGPT sign-in or an OpenAI key).
NOT RUN: the app started on a simulator, and a simulator build with the Rust core.
