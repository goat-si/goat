# Android keeps the unmute after another app had the audio

## Goal

When another app takes the audio for good, a live call shows that it is muted. A tap on Unmute asks for the audio again, and
nothing that was still on its way may undo that tap.

## Baseline & Audit Evidence

- Observed on `daf46af20b6` (`goat2`, 2026-12-26): `Beta23BotsVoiceTest.e2e12_losingTheAudioForGoodShowsAMutedMicrophone`
  failed in 9 of 97 repeats on two loaded CPUs and in 6 of 79 without added load. The message was always "Unmuting asks for the
  audio again, or replies stay silent".
- Observed: 20 runs of the whole class through Gradle passed. The test takes less than a tenth of a second.
- Reported by the coordinator (2026-12-26): the same test failed twice in CI on #7385, which changes no voice code.
- Observed in a trace: `reportAudioPause()` of `AndroidLiveVoiceAudioEngine` read that the audio was there and was held up for
  3.5 ms. Meanwhile the audio was lost and the call was unmuted. The last line of the report then muted the call again, and
  the request for the audio was given up.

## Decisions

- Reports about the audio go out one at a time, under a lock of their own. A permanent loss waits for the report before it.
- That lock is never taken while the callback of the loss holds the engine's state lock. A first version did that, and two threads
  blocked each other when a fake reported a loss from inside `requestFocus`. Android posts focus changes to a handler.
- A short interruption waits for no report.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `fix/android-voice-report-order` | Lane ANDROID | `apps/mobile-android` | code at `84aa6308d66` (2026-12-26) |

## Verification Proofs

- `LiveVoiceV2MuteTest.anOlderReportDoesNotUndoAnUnmuteThatFollowsALoss` forces the order. It fails without the change.
- Same change on `daf46af20b6`: the unsteady test passed 3598 repeats under load, 4458 without added load, and 208 with the
  report held up for 50 ms on purpose. These repeats ran with JUnit directly on the compiled classes.
- On `84aa6308d66`: `:app:testPreviewDebugUnitTest` 5853 tests, 0 failed, 30 skipped. `:app:testPreviewDebugComposeUnitTest` 727
  tests, 0 failed, 1 skipped. `:app:assemblePreviewDebug` built. `check:ratchets` and `check:parity` passed.
- NOT RUN: a live call on an emulator or a phone. The shared emulator was paused by a person. The other build variants.

## Open Gaps

- A loss reported from inside `requestFocus` runs the report while the state lock is held. That was so before this change.
