# Native iOS video preview parity

Baseline: `b7a67265f1a0c9361442963a2c40d27ab77acae3`. RN `apps/mobile/src/components/MediaVideoPlayer.tsx:213-227,277-309` clamps the thumbnail aspect ratio and shows the first frame before playback; `apps/mobile/src/state/mediaActions.ts:95-102,148-154` presents one failure alert.

`FileScreen` is the only production caller of `FileVideoPreview` and owns the actions model's alert. A source ownership assertion failed with counts `[1, 1]` before commit `3ffd240ab1` and passed with `[1, 0]` afterward. A source assertion for `AVAssetImageGenerator` failed before the poster change; this is structural evidence, not an AVFoundation behavior test. `FileMediaPlaybackTests.testVideoPosterExtractsFirstFrameAndAspectBeforePlayback` exercises extraction from the generated MP4.

On the poster working tree, `swift build --build-tests -Xswiftc -warnings-as-errors` passed after a Swift concurrency correction. `swift test --filter 'File'` passed: 123 tests, 3 skipped, 0 failures. Both ran under the shared build lock after CPU idle exceeded 30%.

NOT RUN: Simulator verification while its shared lock is held by another task; behavioral red-first test on the unmodified baseline.
