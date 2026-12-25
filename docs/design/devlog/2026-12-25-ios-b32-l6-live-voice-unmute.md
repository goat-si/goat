# iOS Live Voice: Unmute works again (lane iOS-B32-L6)

Owner report, iPhone, Build 31, 2026-12-25 02:07 KST: during a Live Voice call the microphone cannot be unmuted.

- Base `e7168acd8a`, code head `9dcb272e8e`, branch `goat2_ios_b32_l6_live_voice_unmute_fix`.
- Files: `apps/mobile-ios/Sources/Features/Voice/` `LiveVoiceV2SessionController.swift`, `LiveVoiceV2SessionController+Calls.swift`,
  `LiveVoiceRtcPeer.swift`, `LiveVoiceRtcPage.swift`. Tests in `Build32LiveVoiceUnmuteTests.swift`.

## Cause

Line numbers are those of the base.

1. Two owners of the audio session. For a ChatGPT or OpenAI call the app activated its own audio session (`LiveVoiceV2SessionController.swift:207`)
   and listened for interruptions (`LiveVoiceV2AudioSession.swift:717`). The WebRTC page then opens the microphone in WebKit's process. An
   interruption of the app's session muted the call (`LiveVoiceV2SessionController.swift:290`).
2. Unmute took the session back (`LiveVoiceV2SessionController.swift:247`). WebKit stops its capture when its session is interrupted, and taking the
   microphone again interrupts the app again. The call went back to muted.
3. The page could not restart a capture that the system had stopped. It only set `track.enabled` and did not report the track's mute event.
4. Separate, local speech only: an answer that ended with a `CancellationError` left `isAnswering` set, so the microphone stayed closed.

**Not proven:** that a real iPhone delivers the interruption in step 1. It follows from the code and from WebKit's source, and no iPhone was used here.
A Simulator does not arbitrate audio between processes. The React Native app had no such listener.

Ruled out: the command reaches the page as a JSON string and is parsed, the buttons are enabled in every active phase, and their labels are not inverted.

## Change

- In a WebRTC call the app ignores interruptions of its own session and does not activate it again. The page owns the microphone.
- The page reports when the system takes or returns its microphone, and checks again 1.5 s after each Unmute.
- Unmute also calls `setMicrophoneCaptureState(.active)`, which restarts a stopped capture.
- The person's mute and the system's interruption are two values. The system never opens a microphone the person muted. An interruption ends with its page,
  so a reconnect or a move to another thread does not keep it.
- A tap within 500 ms of an interruption counts as Mute, because that is what the button said.
- Replies resume after an interruption, also while the person is muted.
- Gemini, Grok and local speech keep their handling of interruptions.

After an interruption an unmuted WebRTC call opens its microphone again by itself. Before, it stayed muted until a tap.

## Proof

- Red on the base: 9 of the first 11 tests failed. `testUnmuteLeavesTheAudioSessionToThePage` shows the reported symptom. In the system's web view with
  WebKit's mock microphone, Unmute left a stopped capture closed. Two tests passed on the base and guard behaviour that must not change.
- `swift build --build-tests`: 0 warnings. `swift test` at `9dcb272e8e`: 6,784 XCTest and 904 Swift Testing tests passed, 0 failures.
  Left out are the three link tests of `Build26NewTaskListInboxTests` that wait for a mouse-up.
- iOS Simulator: the five `LiveVoice` test classes on `GOAT Dev iPhone` (iOS 27.3), 86 passed, 2 skipped, 0 failures. The system's interruption
  notification is covered here only, and was not run on the base. Skipped: the web view test, because this test host has no window (it ran on macOS), and one
  older test.
- `node scripts/check-native-mobile-ratchets.ts --ios` and `node scripts/check-discipline.ts`: passed, 0 findings.
- Plan audit (gpt-6.1-terra, xhigh): one blocker, fixed in the plan. Code review (Claude Opus 5.6, high): two rounds, PASS, 0 P0, 0 P1.

## Open

- P2: Unmute during a real phone call can still end the voice call when iOS refuses the microphone.
- P2: later in an interruption the button offers only Unmute, so the person cannot ask for the call to stay muted afterwards.
- P3: a tap on Unmute just as an interruption ends mutes the call. One more tap undoes it.

NOT RUN: a real iPhone. Before release check the start of a call, repeated Mute and Unmute, Siri, a declined and an answered phone call, and the speaker
button in a ChatGPT call.
NOT RUN: a paired Simulator call with screenshots, a TestFlight build and a PR.

## Android, read only

The same pattern is in the code, and nothing was run. The app holds audio focus for a call whose sound the WebView carries
(`AndroidLiveVoiceAudioEngine.kt`, `startCallAudio`). A permanent focus loss mutes the call (`LiveVoiceV2StateHolder.kt`, `onAudioTaken`). Chromium asks
for full audio focus when a page's WebRTC sound starts (`MediaSessionImpl::AddOneShotPlayer`), so the start of the reply sound may mute the call.
Unmute should hold there: it takes the focus back, and Chromium does not pause such a player on a focus loss. Whether the WebView on a phone asks for the
focus needs a check on a device. `goatLiveCommand` has the same gap as step 3: it only sets `track.enabled`.
