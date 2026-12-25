# iOS Build 33, lane 5: photos, notes and artifact text that got lost

Branch `goat2_ios_b33_l5_photo_staging_notes_artifact_p1` off `origin/pr/ios-native-tf32-build32` at `009d00126f`. Only
`apps/mobile-ios` and this file change. No Rust crate and no string catalog change.

## What was wrong and what changes

| | Cause on the base | Change |
|---|---|---|
| P1-1 Photo from iCloud | The picker closed first, and Send began to wait only after the copy was done. The words left alone and the photo landed in the next draft. | `ComposerAttachmentImports` counts every pick before the picker closes. Send waits until each one is in the draft, has failed or was removed. A tile with a spinner stands for it and can be removed. |
| P1-2 Notes | Typing lived only in the open editor. | `NoteTypingStore` keeps it, with the version it started from, in memory at once and on disk 400 ms later, when the app goes to the background and before the page goes away. Opening the note brings it back into the editor. |
| P1-3 Bot Chat | A change of chat deleted the unsent files, and so did closing the bot's screen. | `GoatBotUnsentFiles` keeps the files, the copies still running and the reason a file failed by chat, for as long as the app runs. |
| P2-7 Artifacts | A finished save closed the editor over newer typing. | The editor stays open with the newer text, based on the version just written. |
| P2-10 New Task | "Reconnect now" ignored its error. | The error is shown over the computer picker. |

## Decisions

- Typing in a note is never sent by itself. Only Save puts it into the outbox. Cancel and Discard drop the kept text.
- Leaving a note is allowed once its text is on disk. When it cannot be written, the navigation is refused and the note says why. A
  tapped notification therefore still opens its page.
- A note with a key in it stays in memory only, like unsaved files (`FileDraftStore`). It does not survive the end of the app.
- When the hub holds the same text under a newer revision, the kept typing continues on that revision. Otherwise the phone's own
  delivered edit would show up as a conflict.
- `FileDraftStore.removeDrafts` also removes the kept note text and the unsent Bot Chat files of a removed computer. That is the existing hook for unsaved text, and the
  live client files belong to other lanes.
- A picked file whose copy failed is named even when later ones arrive. Before, the next success cleared the message.
- `testChatSwitchDropsDraftAndStagedFiles` asserted that the files are deleted. It is now `testChatSwitchKeepsStagedFilesWithTheirChat`.

## Limits that stay

- Unsent files in Bot Chat are kept in memory while the app runs. The words are on disk, the files are not.
- "Reconnect now" shows errors the client reports at once. A connection that fails later shows in the row's status, as before.

## Review round 1

Opus 5.6 (high) on another Mac, at `4e6790e1fa`: FAIL, 0 P0 and 1 P1. The files of Bot Chat lived in the screen's model. Closing the screen
is the usual way to another bot, so a staged photo was lost, and the reopened chat did not wait for one that was still being copied.
The files moved out of the model into one store for all chats, which replaces the code that put them aside and brought them back.

Its checks at that commit: 0 build warnings, 93 focused tests with 1 skipped and 0 failures, a type check of 1,930 files for iOS without a
finding, and all five proofs against the old behaviour red. The full suite had 2 failures in one run and 1 in the next, none in both, plus one
in Swift Testing. The base had 2. `Build25PairingNotesRemoteBranchTests` failed in one full run and in 1 of 10 repeats of the class, with an
unproven cause.

Its other findings and what became of them:

| | Finding | Answer |
|---|---|---|
| P2-1 | A bot that leaves the list for a moment loses its files. | The store keeps them. A photo taken with the camera meanwhile finds its chat too. |
| P2-2 | A photo that fails while another chat is open is not named. | The reason is kept with its chat and shown there. |
| P2-3 | A photo of the draft blocks Save of a queued message that is being edited. | Save of a queued message no longer waits for it. |
| P3 | With a note open twice, leaving the older page brings back text that was saved on the newer one. | Leaving only writes what the store still holds. |
| P3 | Bot Chat reads a picked file on the main thread. | Files from the photo picker are read away from it. The file importer still reads on it, as before. |

## Checks of the fixes

- `swift build --build-tests`: 0 warnings, on macOS.
- 428 tests in the classes around this change, with all of `Build33*`: 1 skipped, 0 failures.
- Native ratchets and discipline: 0 findings.
- NOT RUN: the Simulator and a real iPhone.
