# Mobile cache caps: Pen media, picker temp files and image caches

## Goal

Stop unbounded growth of the iOS app's `Library/Caches` and give the image caches fixed memory and
disk limits on iOS and Android, so a long-running phone stays well under its memory limit and
iOS stops ending the app in the background.

## Baseline & Audit Evidence

Baseline: `origin/goat2` at `63f13bd116` (2026-12-18).

Reported (by the coordinating thread, 2026-12-18, one iPhone 15 Pro Max in daily use):
`Library/Caches` held 633+ MB in 1,582 files, the app reached 1.79 GiB of physical memory, and iOS
ended it 15 times in 2 days, once after a few seconds in the background. Breakdown:
`goat-pen-media-cache` 366.07 MB (1,086 files), `ImagePicker` 119.10 MB (129 files),
`ImageManipulator` 68.79 MB (111 files), `com.hackemist.SDImageCache` 74.16 MB (208 files).

Findings, read from code at `63f13bd116`:

- `apps/mobile/src/connection/penHttpTunnel.ts:1174`: the image and video LRU pools live only in
  memory and start empty in every process. `sweepStalePartFilesOnce` (`:1390`) deletes only
  `.part-`/`.resume-` staging files, so cached media from earlier launches is never counted or
  evicted.
- `apps/mobile/src/lib/composerImages.ts:765` (`pickComposerMedia`): the photo picker's cache copy
  is never deleted, and the attachment previews from it or from an image manipulator render
  (`previewUri: fitted?.uri ?? asset.uri`), which is also never deleted. `pickComposerFiles`
  (`:283`) leaves the document picker's cache copy and a scaled render. `pasteComposerClipboard`
  leaves the render of a scaled screenshot.
- `apps/mobile/src/features/sharing/incoming-share-model.ts:418`: a scaled shared image's render
  file is never deleted (the draft keeps the bytes as a data URL).
- `apps/mobile/src/components/ComposerAttachmentStrip.tsx:166`: data URL previews are written to
  the cache preview folder and never deleted (not changed here; the stale sweep covers the folder).
- No code sets SDImageCache limits. expo-image 58 `Image.configureCache` is implemented on iOS only
  (`ios/ImageModule.swift` `configureCache`); the Android module has no such function. SDImageCache's
  memory cost and disk size default to 0, which means unbounded.
- Android: expo-image's own `ExpoImageAppGlideModule` builds Glide's disk cache from
  `InternalCacheDiskCacheFactory` (250 MiB LRU) and Glide sizes its memory cache from the screen and
  trims on `onTrimMemory`. Both are bounded. Changing them needs a second Glide module or a Glide
  dependency in `goat-native-controls`, so it is left as is.
- `apps/mobile/src/lib/useUiRuntimeMemoryWarningGc.ts:37`: the background trim waited 30 s, longer
  than iOS kept the app alive in the reported case.
- `apps/mobile/modules/goat-native-controls/ios/GoatNativeImageViewer.swift:219` already decodes off
  the main thread with `CGImageSourceCreateThumbnailAtIndex` (4096 px cap), keeps decoded originals
  only for the current page and its neighbours (`:124`), bounds animations to 64 MiB (`:266`) and
  deletes its downloaded files when it finishes (`:174`).

## Decisions

- Pen media cache (`penHttpTunnel.ts`): new `trimPenMediaDiskCache` lists both cache folders,
  deletes orphaned staging files, left-over `pen-http-resp-*` bodies of killed processes, empty
  files and files older than 7 days that this launch has not used, then rebuilds the LRU with disk
  files as the oldest (by modification time) and deletes the oldest until the caps hold. Caps lowered
  to 48 MiB images and 96 MiB video (were 64 MiB and 256 MiB). Each file is tracked under one key
  (`keysByUri`), so a file found on disk and later requested, or requested under a newer epoch, is
  counted once. Files a running download writes are never deleted. `evictMediaMemoryAndStaleDiskCache`
  wraps the trim for memory warnings and backgrounding and registers as the `pen-media-cache` trim hook.
- Composer temp files (`composerImages.ts`, `composerImageFit.ts`): library photos picked for a
  message preview from their data URL, like camera shots, and the picker copy and every render are
  deleted in `finally` blocks, including refused and over-limit picks. Picker copies are deleted only
  inside the picker cache folders. `pickComposerImages` keeps a readable file preview because
  `MobileMediaPromptCapsule.tsx` reads the picked bytes from `previewUri`. Those files are remembered
  for the launch and otherwise left to the stale sweep (approved by the coordinating thread).
  `sweepStaleComposerTempFiles` deletes files older than 24 h from `ImagePicker`,
  `ImageManipulator`, `DocumentPicker` and the composer paste and preview folders, and removes
  emptied subfolders. Draft attachments live in the documents folder and are never touched. A
  file's age counts from the later of its creation and modification (a picker copy can keep the
  photo's old modification time), and while any pick, paste or camera import runs the sweep waits
  and runs after it. `ComposerAttachmentStrip.tsx` previews an image without its own file from the
  draft's data URL, so drafts saved by older builds with a picker-cache `previewUri` keep their
  thumbnail after the sweep (approved by the coordinating thread).
- Trim hooks (`memoryWarningHooks.ts`): `registerMemoryTrimHook(name, hook)` with reason
  `"memory-warning" | "background"`. Registering a name again replaces the hook, an old unregister
  never removes a newer hook, and async rejections and sync throws are contained and reported by name.
- `memoryWarningEviction.ts`: `evictOnMemoryWarning(reason)` also runs the trim hooks. Only a real
  memory warning lowers the widget WebView cap; backgrounding leaves WebViews to the pool's own
  background cap, which lifts again on resume.
  `scheduleMobileCacheMaintenance` calls `Image.configureCache` (iOS: 32 MiB memory cost, 64 MiB disk)
  at once, then runs both disk sweeps once per launch, 15 s after mount at the next idle moment.
- `useUiRuntimeMemoryWarningGc.ts`: backgrounding runs the full eviction (including
  `Image.clearMemoryCache` and the trim hooks) and both garbage collections at once. The 30 s timer is
  gone (the owner's direction after the background kill).
- iOS native: `GoatNativeControlsModule` `OnCreate` sets SDImageCache's `maxMemoryCost` (32 MiB),
  `maxDiskSize` (64 MiB) and `maxDiskAge` (7 days) through the Objective-C runtime, so the module does
  not link SDWebImage. `GoatImageViewerController` drops every page image and transition snapshot when
  it is dismissed, including when a new viewer ends it at once.
- Not done: clearing expo-image's memory cache when the native viewer closes, because the viewer
  decodes its own bitmaps and never puts them in SDImageCache, so clearing it there would only make
  thread thumbnails reload. No Android Kotlin change (see the Glide finding above).

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat/67ca567b` | mobile cache caps lane | this entry | see the pull request (2026-12-18) |

## Review

Round 1 (`gpt-6.3-astra`, high, default tier) on `6fbdcfce92`: 0 P0, 4 P1, all fixed in the next
commit: the stale sweep could delete a picker copy mid-import (old modification time); restored
drafts lost thumbnails that pointed into picker caches; the disk trim could delete an over-cap file
still on screen; backgrounding latched the lower WebView cap. Fix forward (P2): inline previews keep
the image bytes in both `previewUri` and `dataUrl` of persisted drafts, as camera shots already did.

Round 2 (same reviewer, continued) on `5e9d63d22c`: 0 P0, 0 P1. One P2 fixed before the pull request:
the newest-file exemption now applies only to a file this launch used, so an over-cap file only found
on disk is still trimmed. Other P2/P3, fix forward: a materialized strip thumbnail older than 24 h can
be swept while it is mounted (remount rewrites it); browser uploads use the document picker outside
the composer's import counter; a component-level test of the strip's preview choice.

## Verification Proofs

On the working tree over `63f13bd116`:

- `pnpm exec vp test run --project unit --project react` on `useUiRuntimeMemoryWarningGc.test.ts`,
  `memoryWarningEviction.test.ts`, `composerImages*`, `penHttpTunnel*`, `features/sharing`,
  `composerImageFit*`, `features/review`, the two goat-bot attachment suites: 24 files, 279 tests
  passed after the review fixes; `penHttpTunnel*` 97 tests after the round 2 fix.
- The 6 tests added for the review fixes fail on `6fbdcfce92` and pass after them.
- Fail first: with the production files reverted to `63f13bd116` and the new tests kept, the same run
  failed 24 tests (the 6 Pen media tests, the 8 composer temp file tests, the 8 trim hook and
  maintenance tests, 2 background tests). Composer cases failed on their assertions (picker copies and
  renders still on disk).
- `pnpm run typecheck` in `apps/mobile`: exit 0. `pnpm lint:oxlint`: exit 0. `git diff --check`: clean.
- `GoatImageCacheLimits` compiled and ran on macOS with `swiftc` against a stand-in
  `SDImageCache`/`SDImageCacheConfig`: it returns false without the class and sets
  33554432 / 67108864 / 604800 with it.
- `GoatImageViewerController.swift` typechecks with `swiftc -typecheck` for Mac Catalyst UIKit
  (a file with a deliberate type error fails the same command).

NOT RUN: iOS app build and Simulator run (no Xcode on the build machine; the coordinator runs the
Simulator boot and screenshot). NOT RUN: Android build and Kotlin unit tests (no Kotlin changes).
NOT RUN: on-device measurement of `Library/Caches` after the change.

## Open Gaps

1. The viewer decodes originals up to 4096 px for the current page and both neighbours, up to about
   3 x 64 MiB for large photos (`GoatNativeImageViewer.swift:227`). A screen-sized cap or dropping
   neighbours on a memory warning would lower the peak. That file was outside this lane's scope.
2. expo-image also stores local `file://` Pen media in SDImageCache's disk cache, duplicating
   `goat-pen-media-cache`. It is now capped at 64 MiB. `cachePolicy="memory"` on views that show local
   Pen files would remove the copy.
3. Android keeps Glide's default 250 MiB disk cache. Lowering it needs a change to expo-image's Glide
   module or a Glide dependency.
4. Measure `Library/Caches` and physical memory on the reporting phone after a day of use with this
   change.
