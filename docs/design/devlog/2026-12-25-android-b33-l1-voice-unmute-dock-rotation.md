# Android Beta .33, lane 1: a Live Voice call can be unmuted again, and the bottom tabs while the window turns

## Goal
The microphone of a Live Voice call opens again after whatever closed it, unless the person closed it. Bots, Threads, Inbox and Library stay
at the bottom while the window turns, folds and unfolds and the keyboard comes and goes. This is the Android side of the iOS lanes B32-L6 and
B32-L9.

## Baseline & Audit Evidence
Base `039284051d`. Line numbers are those of the base, in `apps/mobile-android/app/src/main/java/si/goat/mobile/`.

### The iOS audio loop is not on Android
The iOS notes suspected that the WebView takes the audio focus from its own call. A throwaway app ran the page's own script with a WebRTC peer
that answered in the same page, and held the focus the way `AndroidLiveVoiceAudioEngine` does.

| WebView | Page | Asked Android for the focus | The app lost it |
|---|---|---|---|
| 124, Android 15 | the call, with a loud reply | no | no |
| 124, Android 15 | the call, `DeferAudioFocusUntilAudible` off | no | no |
| 124, Android 15 | an ordinary `<audio>` element | yes | yes, for good |
| 149, Android 17 | the call, with a loud reply | no | no |
| 149, Android 17 | an ordinary `<audio>` element | yes | yes, for good |

Android's own focus log agrees. Mute, Unmute, cut and the speaker button changed nothing. So nothing was built against such a loop. Chromium's
source reads as if a call would ask too, and why it does not was not found out.

### What does close the microphone
| Cause | Where | What the person saw |
|---|---|---|
| Another app that took the audio was stored as the person's own mute | `LiveVoiceV2StateHolder.kt:65-67`, `AndroidLiveVoiceAudioEngine.kt:656-664` | the call stayed muted after they came back, also after a reconnect |
| Unmute in the page only enables the track | `LiveVoiceWebRtcPage.kt:130-134` | after the track ended while muted, "unmuted" with nothing heard |
| A track that ends always ended the page | `LiveVoiceWebRtcPage.kt:185` | a reconnect, also of a muted call |
| `AudioRecord` stopped by the phone was not noticed | `AndroidLiveVoiceAudioEngine.kt`, the read loop | "listening" with nothing heard, and Unmute did not help |
| All recorders shared one running flag | the same loop | an old recorder that ended late also ended the next one |
| Local speech: a `CancellationException` ended the loop of turns | `LiveVoiceLocalTurns.kt:42-43` | the microphone stayed closed, as on iOS |
| Local speech: any other error had no handler | the same place | the same |
| Stopping a reading waited for the speech engine to say that it stopped | `LiveVoiceReplies.kt:211` | stuck in "speaking" when the engine is gone |

### The bottom tabs
Turning on every tab, typing and then turning, turning with the keyboard up, going back from a bot chat, folding and unfolding, and a new activity
all kept the four tabs on the base. The iOS fault is not here, because `GoatFloatingDockLayout` reads the height of the keyboard.

One fault was found. `WorkspaceShell.kt:651` asked `isImeVisible` instead. A floating keyboard is visible and has no height, so the tabs stayed but
the lists left only 16dp for them: the last thread ended 95dp behind the dock and could not be scrolled clear.

## Decisions
- The person's mute and an audio that was taken are two values. `isMuted` is what the button shows, `isMutedByPerson` is their choice. A call that
  moves to another thread takes only their choice along.
- When the person comes back to the app, the call asks for the audio again. Music that they started meanwhile pauses. Android does not say which
  app has the audio, so the call cannot leave that out. While the app stays open, the call does not take the audio back by itself, as before.
- An open call whose track ends takes a new microphone once. After a second loss, or when the phone refuses, the call goes on and shows as muted.
  Before, the page ended there.
- (review) The audio is asked for at the start of a connection, on return to the app and by Unmute. When the call connects, only the output is set again.
- (review) A focus loss waits until its own request is done, and answers to older requests do not count. So a loss always wins over its grant.
- (review) A reading ends after five seconds in which the engine says that it does not speak. `TextToSpeech.isSpeaking` is asked once a second.
- A recorder that stopped shows as muted, and Unmute starts a new one.
- The microphone still works when the first request for the focus is refused. That rule is older (`Beta23BotsVoiceTest`).
- iOS counts a tap within half a second of an interruption as Mute. Three older Android tests ask for the opposite, so it was left out.
- `isKeyboardOverWindow` is the one answer for the dock and for everything that leaves room for it.
- `AndroidAudioFocusController` moved to `LiveVoiceAudioFocus.kt` unchanged, to stay under 800 lines.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Base |
|---|---|---|---|
| `goat2_android_b33_l1_voice_unmute_and_rotation_dock` | AND-B33-L1 | Android | `039284051d` |

## Verification Proofs
Code head `5478827829`. The commits after it change this entry only.

| Check | Result |
|---|---|
| `:app:testPreviewDebugUnitTest`, JDK 17, on `5478827829` | 6,156 tests in its two tasks, 0 failures, 25 skipped |
| `LiveVoiceV2MuteTest` without the fix | the first 13 tests: 11 failed on the base. The 5 tests added after the review failed on `8832bad204` |
| `LiveVoiceV2MuteTest`, 50 times in one JVM on a loaded machine, on `f26b21b97d` | 850 test runs, 0 failures |
| `scripts/android-live-voice-page.test.ts`, the shipped script against fakes | 8 of 8. The first 7 all failed on the base |
| The page in headless Chromium 160 with its test microphone and a second peer | after the track ended while muted, Unmute was silent on the base. With the fix the other side hears the call again |
| `WorkspaceDockRotationRobolectricTest`, the running app in seven scenarios | on the base only the floating keyboard failed (95dp). With the fix all pass |
| `check-native-mobile-ratchets.ts --android`, `check-discipline.ts` | 0 findings |
| Code review, Claude Opus 5.6, high | round 1 on `8832bad204`: FAIL, 2 P1, 6 P2, 2 P3. Round 2 on `f26b21b97d`: PASS, 0 P0, 0 P1, 1 P2, 3 P3 |

The P2 and the P3 about a late speech engine from round 2 are fixed in `5478827829`. That commit was not reviewed again.

`:app:contactSheetPreviewDebug` ran on `5478827829` for four classes only. `WorkspaceDockRotationRobolectricTest`, `AdaptiveWorkspaceRobolectricTest`
and `ComponentBehaviorTest` pass. `WorkspaceNavigationRobolectricTest` fails, and it fails on the base with the same message: it looks for a thread on
the first tab, where the bots are now. This task is not part of `testPreviewDebugUnitTest`.

NOT RUN: the other classes of that task.
NOT RUN: the app on an emulator or a phone, a real voice call, TalkBack, a paired host, and Light and Dark evidence for a pull request. A person had
paused the shared `goat-dev` emulator. The two WebView probes and one attempt to install the app were made on it, or on a scratch emulator, before
that was noticed.
NOT RUN: a third-party floating keyboard, and a real foldable.

## Open Gaps
- (P3) Two threads that pause at exact points can still ask for the audio once after another app took it. The mute decision and its way to the engine
  would have to be one step.
- (P3) CI does not run `scripts/android-live-voice-page.test.ts`. A job for Android changes has to name it.
- A speech engine that hangs and still says that it speaks keeps the microphone closed until the person interrupts it.
- While another app has the audio the button offers only Unmute, so the person cannot ask for the call to stay muted afterwards. iOS has the same gap.
- A temporary loss, such as a phone call that rings, silences the call without showing it as muted, as before.
