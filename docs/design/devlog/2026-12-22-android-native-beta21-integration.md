# Android native Beta .21: integration of 21 slices

Branch `pr/android-native-beta21`, based on `goat2`. Phase 1 joins the 16 leaf branches `goat2_android_b21_*` (21 slices) on
16bcaf1156. Phase 2 merges the Wave 21-R Rust client (#7025, 49053c179e) and ships the beta.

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
- The full browser and device views open with a host-scoped thread key that keeps a `goat2-remote:` machine
  (`liveViewThreadKey`). `threadDevicePreviews` compares machines only when both ids name one.
- The Kotlin daemon needs 6 GB from this beta on: `compilePreviewDebugKotlin` ran out of memory at 4 GB.

## Shared test failures repaired

`goat2` 16bcaf1156 fails 38 tests of `:app:testPreviewDebugUnitTest`; this branch had 34 of them left.

- App fixes: the finished dot of a launch group is green again (RN `thread-list-v2-group-rows.tsx:20`); a phone alert with an
  unusable `threadId` is dropped (RN `phoneAlerts.ts:86`); seven files use `labelMedium` instead of `labelSmall`; the
  Send and eraser glyphs on two card types and the mask editor follow the glyph rules; `SettingsArchiveScreen` collects with the
  lifecycle; 351 strings are translated for each of de, es, fr, ja, pt-BR, ru and zh; a Korean string starting with `@` is escaped.
- Test fixes: source scans point at the folders the code moved to, which made several of them check real files again; assertions
  follow the current contract where the code or another passing test shows the change was deliberate (`notes.write`, capped
  cold-start terminal scan, progressive bot roster, jittered reconnect, fail-closed notification writes, MCP app documents, device
  taps through the phone relay).
- `RichContentSharingBackgroundTest` was order-dependent: `FileProvider` keeps folders in a static map while Robolectric gives each
  test a new cache folder. `resetFileProviderFolders` clears it. A probe that shares twice failed without it and passed with it.

## Wave 21-R in the app

- Three Rust types changed, so the app did not compile against the new bindings, which the stub build in CI cannot show:
  `FfiConversationFindException.HostRejected`, `HOLD_PENDING_SUPERSEDED_TARGET` and the record `file_change_extract_file_patch`
  returns. The Kotlin contracts carry the new values.
- `verifyGoatNativeFfiArtifacts` now also requires the 55 exports #7025 added.
- Rust no longer hides a reply that starts with `[SILENT]` and an echo but then answers. Thread replies, Copy and Read now show
  only the answer (`sanitize_assistant_reply`). The other 54 exports have no caller in the app yet.

## Found on the emulator (goat-dev, Android 15)

- Every permission request crashed the app, Beta .20 included ("Can only use lower 16 bits for requestCode").
  biometric 1.1.0 brings Fragment 1.2.5, and `MainActivity` is a `FragmentActivity`. The app now asks for Fragment 1.8.9.
  `PermissionRequestCodeTest` fails without it.
- A thread opened from the thread list had no Terminal or Files button. The list passes a row id that names the machine, and
  the header compared it with bare ids. `ThreadDetailScreen` now takes the bare id
  (`Beta21ThreadDetailWiringTest.aThreadOpenedFromTheListOffersItsTerminalAndFiles` fails without it).
- Review of that fix found that dictation, and the prompt of a pull request link, wrote a draft under the bare thread id while the
  composer reads the key that names the machine. Both now use the composer's key (`Wave11FDictationBindingTest`).
- In Dark the back arrow of the settings pages was black on black, and the status bar icons followed the phone instead of the
  app. The theme now sets the default content color and `MainActivity` sets the bar colors and icons (`Beta21DarkChromeTest`).
- A review comment on a changed line went into the message draft and nothing was sent.
- A terminal that was left and opened again showed its history once and stayed live.

## Proofs (observed 2026-12-22, code of the commit that adds this line)

- `:app:testPreviewDebugUnitTest` with its isolated Compose task, two full runs before the Wave 21-R merge: 3850 tests, 0 failed,
  12 skipped each. Two full runs after the emulator fixes: 3858 tests, 0 failed, 13 skipped each. An earlier
  run failed once in `A12RnVisualParityTest`, which read the screen before a background load ended. It now waits for the load.
- `Beta21IntegratorWiringTest.theFullDeviceViewOpensOnTheThreadsOwnMachineAndStaysOpen` fails with the old bare thread id.
- `check-native-mobile-ratchets.ts --android`: 0 / 0 / 0. `check-discipline.ts`: 0 findings.

## Open

- `:app:contactSheetPreviewDebug` hangs in `Wave12F2ContactSheetTest` here and on `goat2` (observed before the repairs, not rerun).
- Android refuses worktree cleanup edits (since #6881). RN allows them (`WorktreeCleanupSection.tsx`).
- A thread relayed from another machine still lists the paired machine's devices in the full device view.
- The member bot editor shows a Pool Hub profile without `instructions` as empty instead of unknown.
- The seven new translations were checked for keys, placeholders and escaping. No native speaker has read them.
- Thread drafts are not saved to disk: `ThreadDraftStore.installDefaultPersistence` has had no caller since Beta .18, so a draft is
  lost when Android ends the app (observed after an app update).
- NOT RUN: dictation with a real recording on a device. The draft key is covered by the unit test only.
- NOT RUN: dev, devCutover and production unit tests. The release build and the emulator check are in the pull request.
