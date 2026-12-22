# Android native Beta .21: integration of 21 slices

Branch `pr/android-native-beta21`, based on `goat2` 16bcaf1156. Phase 1 joins the 16 leaf branches
`goat2_android_b21_*` (21 slices). Phase 2 waits for the Wave 21-R Rust exports on `goat2`.

## Decisions

- Seven leaf branches fork from 2f8d66b2be, the Beta .20 branch before its squash (#7010, c8c40b2bb9). Its
  `apps/mobile-android` tree is identical to the squash (observed: empty `git diff`), so e3f1d5fdaf records it as merged
  with `-s ours`. Each branch then merges from its real base.
- Three text conflicts. `LiveGoatCoreClientFrames.kt` keeps every `HostLiveFeatureFrameBus` dispatch and
  `ThreadHostAccessStore`. `LiveBotRosterFrames.kt` keeps one set of nullable fields and reads absent `instructions` and
  `finalConfirm` as empty and off, because the host leaves out defaults (`crates/goat2-contracts/src/bot.rs`).
- One live call for the app: `LiveVoiceCallHost` sits above the navigation host in `MainActivity.kt`, and both composers
  open it through `LiveVoiceCallEntry`. Leaving a screen folds the call, rotation keeps the card, and dictation and a call
  never share the microphone (`apps/mobile/src/state/liveCall.ts`).
- The full browser view opens with a host-scoped thread key that keeps a `goat2-remote:` machine.
- The Kotlin daemon needs 6 GB from this beta on: `compilePreviewDebugKotlin` ran out of memory at 4 GB.

## Proofs (observed 2026-12-22, code of the commit that adds this line)

- `:app:testPreviewDebugUnitTest`: 3848 tests, 34 failed, 12 skipped. The run before it (52d440a3f8) failed
  36: `RichContentSharingBackgroundTest` and `Wave11FRemoteAndInteractiveTest.t_AS_2_stopStates` passed this time without a
  change to them, so they are flaky. All `Beta21*` suites and
  `Wave20RDirectAndStubUniFfiTest`: 488 tests, 0 failed, 6 skipped (they need native bindings).
- The same task on plain `goat2` 16bcaf1156 fails 38 tests: those 36, plus `AndroidIcuRegexSafetyTest` and
  `WaveArchAndroidThreadsSlimTest`, which pass here.
- `:app:contactSheetPreviewDebug` fails on both, and both hang in `Wave12F2ContactSheetTest`. The one failure that only this
  branch had, `A8NotesRestoreTest`, was a test that typed into the formatted editor, which refuses such edits. It now uses the
  markdown view and passes.
- `check-native-mobile-ratchets.ts --android`: 0 / 0 / 0. `check-discipline.ts`: 0 findings.

## Open

- About half of the 34 to 36 failures shared with `goat2` are behaviour assertions (reconnect timing, push links, bot roster,
  notes, fleet video). The rest scan source folders that moved or check string parity, where the locales besides English and
  Korean lack translations. The `ci:mobile` job runs this task, so they block a green Phase 2.
- The full device preview still opens with a bare thread id, so it reads devices from the active machine. Device lists are
  matched by bare id in several places, so the fix needs its own change.
- The member bot editor shows a Pool Hub profile without `instructions` as empty instead of unknown.
- NOT RUN: dev, devCutover and production unit tests, native `.so` and UniFFI builds, release build, emulator.
