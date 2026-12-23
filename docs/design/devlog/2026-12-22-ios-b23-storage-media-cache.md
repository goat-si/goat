# iOS Build 23 L8: tool screenshots, storage size and media cache

## Goal

Tool screenshots show in the native iOS feed. Settings > Storage shows what the caches take on disk, and Clear
deletes them. Workspace images are downloaded once per revision, images inside text paragraphs draw, and animated
GIFs play.

## Baseline & Audit Evidence

- Base: ecf48e42896fa68713fd59cdc99f7580ce553714, 2026-12-22. Findings IC-01, 02, 05, 06, 12, 13, 16, 17 and 19 of
  audit G6 (reported in the lane brief).
- Observed in the code at the base:
  - ThreadWorkItemDetailParser read only inline base64. The host replaces those bytes with an `attachmentId`, or with
    `image_omitted` and a `viewedImagePath` (crates/goat2-host-ports/src/core/tool_images.rs:172-229).
  - Storage showed `ffiDrainBytesTotal`, a network counter. Clear trimmed memory, returned zeros and deleted no file.
  - The host sends `fileRevision` with each workspace asset URL, and iOS ignored it.
- Red: with only the new tests added, 8 of 8 failed (16 assertions), each on the behaviour it names.
- Independent review at a60e91e437: VERDICT: PASS, no P0 or P1, 3 P2 and 5 P3. The later fixes for its findings started
  from 5 failing tests and were not reviewed again.

## Decisions

- GoatClientCacheStorage is the one list of folders that may be measured and cleared. Attachments of unsent drafts
  (`Caches/t3-composer-attachments`), direct hints, drafts, outbox, notes, pairings and keys are not on it.
- Offline threads are measured by their stored bytes, because SQLite keeps its file size after a delete.
- `URLCache` keeps an empty database of about 140 KB, so the size after a clear can stay a little above zero.
- Downloads live in one subfolder per machine, so removing a machine deletes them. Sent attachments are stored under a
  hash that does not name the machine, so removing any machine deletes all of them; they download again when shown.
- Shared copies and previews go after 24 hours, or oldest first above 64 files or 200 MB. The count and size limits
  spare files newer than 10 minutes, which a share sheet may still be reading.
- A viewed image travels as an attachment ID that holds its path, because the row views draw images by attachment ID.
  IDs in tool output must look like host IDs, so a tool cannot forge one that holds a path.
- Web responses and Media Studio thumbnails are stored by address, so removing any machine empties both caches.
- A viewed path must name an image file, as in React Native.
- A GIF decodes one frame at a time. With Reduce Motion on, its first frame shows.

## Branch & Commits

goat2_ios_b23_l8_storage_media_cache: 37a512c072, a60e91e437, 42936e06b8 and the test and devlog commits after them.

## Verification

Observed 2026-12-22:

- swift build --build-tests with warnings as errors: 0 errors, 0 warnings.
- swift test --filter Build23StorageMediaCacheTests: 29 of 29 passed.
- The same tests in a scratch copy of the package that links the macOS slice of the Rust core: 30 of 30 passed. The
  extra test clears offline threads from the real SQLite store and checks that a composer draft is kept.
- iOS Simulator build of the package, warnings as errors: passed. It does not link the Rust core.
- The same tests on an iOS 27.3 iPhone simulator: 28 of 28 passed. The GIF render test is macOS only.
- Full swift test: 4546 run, 65 tests failed. All 65 also fail on the base, run the same way on the same machine.
  Earlier full runs on this branch had three other failures. Two of those tests also fail now and then on the base. The
  third, LiveVoiceV2ParityTests testSessionStateMachineLifecycleTranscriptResyncAndBargeIn, failed once under load and
  then passed 5 of 5 runs alone and the last full run.
- Discipline 0 findings against the merge base, and check:ratchets passed.

NOT RUN: a build with the iOS slice of the Rust core (the Rust iOS targets are not installed on the build machine).
NOT RUN: the app itself in a simulator or on a phone, and screenshots.

## Open

- ThreadMarkdownImageView still draws a GIF as a still image. Lane L5 owns that file; the change is in the L8 report.
- Caches/goat-video-posters is not on the approved folder list, so Storage neither counts nor clears it.
