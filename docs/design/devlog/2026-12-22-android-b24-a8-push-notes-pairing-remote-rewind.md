# Android: push builds, Notes, live voice, removed phones, pairing and remote rewind (Beta .24, lane A8)

2026-12-22 · base `goat2_android_b24_a1_slownet_instant_open` `e04e60fa0c` · branch `goat2_android_b24_p0_a8_push_notes_remote_branch`

## What changed

| Finding | Before | Now |
|---|---|---|
| AS-01 | The Beta .22 APKs had no Firebase app and still declared the messaging service. | A release without a Firebase app stops before compiling. A build without push declares no messaging service. |
| DM-01 | Notes opened an editor that could not save. | Notes shows only when a computer announces `notes/1`. No GOAT 2 host does yet. A link to Notes explains why the page is empty. |
| BO-06 | Live voice failed with a general error when the computer offers only WebRTC. | The call screen says so in nine languages. Try again asks the computer anew. |
| PL-02 | Data of a computer that removed this phone stayed on it. | Threads, lists, drafts, unsent messages, media and launcher titles go. The pairing row stays and says why. |
| PL-04 | Advanced pairing had Address and Code, which pair only GOAT 1. | Only the link field is left. |
| AP-10 | Rotating, unfolding or resizing recreated the activity and lost typed text. | The activity stays, also for dark mode, density and text size. |
| #7061 | Rewind, version switch and restore preview were refused for a thread on another computer. | They go through the host when its `host_status` has `remoteConversationBranching`. |

The manifest also names the text-to-speech service, which lane A5 needs to read replies aloud on Android 11 and newer.

## Decisions

- Deleting drafts, unsent messages and waiting new tasks of a computer that removed this phone goes further than React Native,
  which keeps drafts and queued thread messages. The audit asks for it and the coordinator confirmed it on 2026-12-22.
- Only a close with code 4401 and reason `unlisted` deletes data. A 4401 without that reason also happens while a host restarts.
- The saved list for the next launch covers all computers together, so it is cleared as a whole. The remaining computers fill it again.
- `checkpoint_redo` and an applied restore stay on the desktop. A missing or false flag means refused.
- Nothing fed the host's gate flags to the app before, only tests did. The socket lifecycle now reads them from `host_status`.
- A language change is not in `configChanges`, so it still recreates the activity. Below Android 13 the app and the activity
  set the chosen language again after every configuration change, because Android puts the phone's language back.
- `google-services.json` is read by our Gradle file. It writes the string resources the Google plugin would write.

## Building a release

Set `GOAT_ANDROID_GOOGLE_SERVICES_FILE` to a `google-services.json` that lists `si.goat.goat2.native` (preview) or
`si.goat.goat2.mobile` (production). `-PgoatAllowReleaseWithoutPush=true` ships a build without push on purpose. In that case
AS-01 stays open. Details are in `apps/mobile-android/README.md`.

## Verification

JDK 17 on a Linux cloud machine. The full suite ran on `58cab410fe`. After it only a comment, the test isolation list and this
file changed, and the targeted run covers them.

- Red first: 11 of the first 13 tests failed on `e04e60fa0c`. The other two guard what already worked. The three tests for review
  findings failed before their fix.
- Full run: 3,842 unit and 641 Compose tests, 0 failed, 14 skipped.
- Targeted run with the final code: 1,539 tests, 0 failed. The new class ran five more times in its own JVM, 0 failed.
- An earlier targeted run with all classes in one JVM had 39 failures, and a second had 2. Passing `--tests` switches off the rule that
  gives each Compose class its own JVM. The same classes pass with it, and the new class is now on that list.
- Release checks: no file, a missing file, a file for another flavor and `goatEnableFirebaseMessaging=true` without a file all stop.
  The deliberate build without push passes with a warning. With a made-up preview file, preview reports push ON. The path may
  be relative.
- Native Android ratchets 0/0. `check-discipline` against the base: 0 findings.
- Review (Sonnet 5.6, high, two rounds). Round 1: FAIL, one P1 (the chosen language), fixed. Round 2: FAIL, one P1, the deletion of
  drafts and unsent messages. The reviewer accepted it if the owner confirms, and the coordinator did.

The contact sheet task (`contactSheetPreviewDebug`) does not pass, on the base either:

- 31 tests fail on this branch, and the same 31 fail on `e04e60fa0c`.
- `NewTaskCheckoutBackRobolectricTest` never ends on this branch, and did not end within 4 minutes on the base.
- `Wave12F2ContactSheetTest` and one of the classes after it did not end on this branch either. NOT RUN: these on the base.

NOT RUN: the full contact sheet task to its end, the dev and production suites, a signed release build, a device or emulator, and
screenshots of the changed screens in Light and Dark.

## Open

- Push is not proven end to end. It needs the real `google-services.json` and a phone.
- No host announces `notes/1`, so only tests show the Notes entry with a live client.
- `pairing_code_label` is no longer used in the nine shared `strings.xml` files, which this lane may not edit.
