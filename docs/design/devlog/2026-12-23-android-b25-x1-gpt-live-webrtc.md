# Android: GPT Live over WebRTC, and calls that answer and stay (Beta .25, lane X1)

2026-12-23 · base `goat2_android_b24_p0_a8_push_notes_remote_branch` `fa903f09ee6` · branch `goat2_android_b25_x1_gpt_live_webrtc`

## What changed

| Finding | Before | Now |
|---|---|---|
| BO-06 | A computer that offers only ChatGPT sign-in or an OpenAI key could not be called. | The phone's own WebView makes the WebRTC call in a hidden page. No library was added, and no Gradle file changed. |
| D2-NEW-05 | The key form's first provider (OpenAI) counted as a choice, so a call fell back to local speech. | The app takes the best transport the computer offers. Only a provider the person picked overrides that. |
| D2-NEW-06 | A call over local speech wrote down what was said and never answered. | Each finished sentence goes to the thread as a message, and its reply is read aloud. |
| D2-NEW-08 | The screen locked during a dictation or a call. | It stays on, and the earlier setting returns afterwards. |
| D2-NEW-09 | Leaving the app ended the call. | The microphone rests and the call stays. A line lost meanwhile returns with the app. |
| AS-06 | The dictation meter never moved. | It follows the loudness of each recorded piece. |
| AP-14 | The Agent Activity widget used the usage widget's description and preview. | It has its own provider file. |

## How a WebRTC call runs

1. `LiveVoiceTransportChoice.kt` picks the transport: the person's choice, then ChatGPT, OpenAI, Gemini, Grok, and local speech last.
2. `LiveVoiceWebRtcPeer.kt` opens a WebView with one static page (`LiveVoiceWebRtcPage.kt`). The page's address can never resolve, its
   content policy loads nothing, and only that origin gets the microphone. It has no storage, no file access and no navigation.
3. The page makes one offer without trickle ICE. The app refuses an offer over 65,536 characters and posts the rest.
4. The answer reaches the page together with the mute flag, so the microphone never opens before mute is known.
5. A ChatGPT call gets its captions from the computer. An OpenAI call reads its data channel in the page, and the app sends each
   event on as `provider_event`. The page drops `session.created` and the like, because they carry the instructions.
6. A reconnect opens a new page with a new offer. Ending a call stops the tracks, removes the bridge and destroys the WebView.

The start limit is 40 seconds. The computer allows itself 35.

## Decisions

- While a WebRTC call runs, the app's own recorder stays closed. The audio engine only holds audio focus, call mode and the output.
- A page that has no WebRTC opened nothing yet, so the call then uses the next transport the computer offers.
- During a local speech turn the microphone rests, or the call would hear its own reply. Stopping the reply opens it again.
- What was said is queued behind a running turn, as in React Native. The agent's running work is not interrupted.
- Beta .24 stored OpenAI without asking, so a stored OpenAI does not count as a choice until the person picks it again. Any other
  stored provider can only come from a choice and still counts.
- Android gives no microphone to an app in the background, so a line lost there waits for the person to return.
- The connection through the Rust client drops the computer's approval cards. On that connection an OpenAI call therefore does not
  offer to send messages to the thread, because nobody could approve them.

## Verification

JDK 17 on a Linux cloud machine.

- Red first: the 11 tests of `Beta25LiveVoiceWebRTCTest` use only names that exist on the base. All 11 fail on `fa903f09ee6` and pass here.
  They use the shipped thread button, call host, audio engine, WebView and recorder with a fake computer.
- `Beta25LiveVoicePartsTest` covers what a whole call shows badly.
  Nine rules were broken on purpose, one at a time, and each break failed the matching test.
- Full run on `e298a211138`: 3,876 unit and 657 Compose tests, 0 failed, 14 skipped. After it only this file changed.
- The page's script ran in Chrome 157 with a fake microphone and a second peer, because Robolectric runs no JavaScript. Offer, answer,
  sound both ways, data channel, mute, cut, speaker, meter and stop all worked. That probe is not part of the repository.
- Existing tests changed where they described the old behavior: three expected a call to end in the background, and the ones that passed
  an offer to `start` now pass a transport.
- Native ratchets 0/0. `check-discipline` against the base: 0 findings.
- Review (Sonnet 5.6, high, two rounds). Round 1 on `10ab1e73d6b`: FAIL, one P1. A call that reconnected after another app had taken the
  audio for good stayed silent. That P1, six of the seven P2 and three of the four P3 are fixed, and 9 tests failed before the fix.
  Round 2 on `c3c461b651f`: PASS, two P2 and two P3, all fixed in `e298a211138`. No reviewer has read that last commit.
- The full run on `c3c461b651f` failed one test that round 2 had not flagged: a late report could mute the call again right after the
  person unmuted it. `e298a211138` fixes that too.

NOT RUN: a phone or emulator, Bluetooth and headset routing, echo, a real ChatGPT or OpenAI call, a call with the screen locked for a
long time, a release build, and screenshots of the changed screens in Light and Dark.

## Open

- Replies in a local speech call use the phone's own voice. React Native first tries the person's own voice provider
  (`/api/speech/live/tts`). That answer is binary, and `core/ffi/LivePenHttp.kt` has no POST that returns bytes. It is another lane's file.
- The tests replace the computer behind the HTTP and socket interfaces, so the Rust connection of a paired phone is read, not run, for these calls.
- `Beta25LiveVoiceWebRTCTest` renders Compose and belongs in `isolatedComposeRobolectricPatterns` in `build.gradle.kts`, which this lane may not
  edit. The full run passes without it. One targeted run with `--tests`, which switches that isolation off, had one failure in a Notes test
  that passes alone and in the full run.
- WebRTC in the background depends on how long Android lets the app's process run. There is no foreground service for a call.
- `b24_voice_needs_webrtc` is no longer used. Its file belongs to another lane.
