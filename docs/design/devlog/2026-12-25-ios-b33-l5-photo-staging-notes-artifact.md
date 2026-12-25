# iOS Build 33, lane 5: photos, notes and artifact text that got lost

Branch `goat2_ios_b33_l5_photo_staging_notes_artifact_p1` off `origin/pr/ios-native-tf32-build32` at `009d00126f`. Only
`apps/mobile-ios` and this file change. No Rust crate and no string catalog change.

## What was wrong and what changes

| | Cause on the base | Change |
|---|---|---|
| P1-1 Photo from iCloud | The picker closed first, and Send began to wait only after the copy was done. The words left alone and the photo landed in the next draft. | `ComposerAttachmentImports` counts every pick before the picker closes. Send waits until each one is in the draft, has failed or was removed. A tile with a spinner stands for it and can be removed. |
| P1-2 Notes | Typing lived only in the open editor. | `NoteTypingStore` keeps it, with the version it started from, in memory at once and on disk 400 ms later, when the app goes to the background and before the page goes away. Opening the note brings it back into the editor. |
| P1-3 Bot Chat | A change of chat deleted the unsent files. | `GoatBotAttachmentHomes` keeps files with the chat they were picked in, also those still being copied or made smaller at that moment. |
| P2-7 Artifacts | A finished save closed the editor over newer typing. | The editor stays open with the newer text, based on the version just written. |
| P2-10 New Task | "Reconnect now" ignored its error. | The error is shown over the computer picker. |

## Decisions

- Typing in a note is never sent by itself. Only Save puts it into the outbox. Cancel and Discard drop the kept text.
- Leaving a note is allowed once its text is on disk. When it cannot be written, the navigation is refused and the note says why. A
  tapped notification therefore still opens its page.
- A note with a key in it stays in memory only, like unsaved files (`FileDraftStore`). It does not survive the end of the app.
- When the hub holds the same text under a newer revision, the kept typing continues on that revision. Otherwise the phone's own
  delivered edit would show up as a conflict.
- `FileDraftStore.removeDrafts` also removes the kept note text of a removed computer. That is the existing hook for unsaved text, and the
  live client files belong to other lanes.
- A picked file whose copy failed is named even when later ones arrive. Before, the next success cleared the message.
- `testChatSwitchDropsDraftAndStagedFiles` asserted that the files are deleted. It is now `testChatSwitchKeepsStagedFilesWithTheirChat`.

## Limits that stay

- Unsent files in Bot Chat are kept in memory while the app runs. The files of the chat that is open when the bot's screen closes are not
  kept, as before.
- "Reconnect now" shows errors the client reports at once. A connection that fails later shows in the row's status, as before.

## Checks

- `swift build --build-tests` of the production code and tests: 0 warnings, on macOS. Two test files changed slightly after it.
- 299 tests in 15 neighbouring classes passed with 0 failures before the run was stopped, because the build Mac ran out of disk space.
- Native ratchets and discipline: 0 findings.
- NOT RUN: `Build33PickedPhotoTests`, `Build33NoteTypingTests`, `Wave12AGoatBotFullTests` and the rest of `swift test`.
- NOT RUN: the new tests against the old behaviour.
- NOT RUN: a compile for iOS, the Simulator and a real iPhone.
