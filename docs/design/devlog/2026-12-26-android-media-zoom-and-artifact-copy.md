# Android: photo swipes, zoomable previews, waiting bot files and artifact viewer copy

## Goal
Fix five verified findings of the mobile UX audit on Android, on branch `fix/android-media-zoom-and-artifact-copy`, without
touching `ComposerAttachmentStrip.kt`, `ThreadComposerSection.kt` or `LiveGoatBotThreadPages.kt`.

## Baseline & Audit Evidence
Baseline `9ec4b97e2f` (`origin/goat2`), 2026-12-26, Linux, Robolectric (SDK 34).

- P0-11, read in code: `features/media/studio/MediaViewerComponents.kt` ran `detectTransformGestures` on every photo.
  It takes any one-finger drag past the touch slop, also at fit size, so the `HorizontalPager` in `MediaViewer.kt` and
  the drag-to-dismiss detector above the photo never saw it. Observed before the fix: a sideways drag left the pager
  on page 0, a downward drag reached drag-to-dismiss with 0 px.
- P0-10, read in code: Bot Home's file preview (`GoatBotHomeFilesView.kt`) and Bot Library (`BotLibrary.kt`) drew a
  static `Image`. Observed before the fix: tapping a library picture opened a sheet with only "Close sheet", "Drag
  handle" and the picture, no zoom.
- P1-08, read in code: `SecretRequestSheet.kt` drew the page screenshot at most 220 dp high, with no way to enlarge it.
- P0-09, read in code: `GoatBotUserAttachment` had no field for the phone's copy of a file, and
  `LiveGoatBotParityCalls.userAttachment` dropped `ComposerAttachment.uriString`. A queued or failed bot message asked
  the computer for an attachment id it never received, which ends in "Image unavailable".
- P0-12, observed before the fix: a `goat2://artifacts/<env>/<id>` link without `machineLabel` used the machine id as its
  name (`GoatLinkMatcher.kt`), and the viewer showed it in the header and again in the line under the title. The
  version line showed the host's wire word (`create`, `patch`, ...) in every locale. An artifact chip without words
  showed the raw `art_...` id (`ArtifactLinks.kt`).

## Decisions
- The photo takes a touch only for a pinch or on a zoomed photo (`mediaViewerOwnsTransform`). A one-finger drag at fit
  size stays unconsumed for the pager and drag-to-dismiss. Pinch, double-tap and pan while zoomed are unchanged.
- One helper, `features/media/viewer/ZoomableImagePreview.kt`, opens a picture in the existing `ImageLightboxView`
  inside a full-screen dialog. Bot Home and Bot Library pass a share action (the existing `shareBotLibraryFile`).
  Bot Library opens the viewer directly where the sheet stood before.
- The Secret Request screenshot opens with `secure = true`, so the full-screen window sets `FLAG_SECURE` like the sheet.
  It has no share action on purpose, because the picture shows a page during a credential request.
- `GoatBotUserAttachment.localUri` carries the file address of a waiting message to `MessageAttachmentRef.localUri`,
  which the shared viewer already reads first (`LocalAttachmentMedia.kt`).
- The viewer resolves the machine name from the link, then from the paired hosts (`WorkspaceSnapshot.hosts`, passed to
  `registerRichContentDestinations`). A label equal to the machine id counts as no name. With no name the header shows
  no machine, and sentences such as "Connect to %s" use the new `artifacts_machine_fallback` ("your computer").
  The line under the title leaves the machine out, because the header names it.
- Version changes map the host's open `ArtifactChange` enum (`crates/goat2-contracts/src/artifact.rs`: create, patch,
  replace, restore) plus `update` and `rename`. An unknown word reads "Changed". New strings in all 9 locales.
- An artifact chip without words or a known title draws the localized word "Artifact".
- `ArtifactsModelTest` expected `Version 2 · patch · Dec 19`, which was the bug. It now expects `Edited`.

## Verification
- Fail-first, production changes set aside: 8 failures in `MediaViewerPageGestureTest` (2), `BotLibraryImageViewerTest`,
  `ArtifactViewerCopyTest` (3), `ArtifactsModelTest`, `ArtifactLinkTest`. The pinch test passed before and after.
- `node scripts/check-native-mobile-ratchets.ts --android`: exit 0.
- NOT RUN: a live check on the `goat-dev` emulator. No Android emulator exists on this Linux lane machine.
