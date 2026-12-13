# Android native thread feed stays blank (#5914)

## Goal
With `mobile.feedThread` / `mobile.feedBot` = native (on by default on Android since #5895), an Android Release build
showed a full-height, empty `RecyclerView` in `GoatThreadFeedView` on existing threads and GOAT Bot chats. Make the
native feed draw its rows, make every `applyRowBatch` call settle, and fall back to the RN feed when the native view
does not answer.

## Root cause
- `ExpoView.shouldUseAndroidLayout` defaults to `false` in expo-modules-core 58.0.22
  (`android/src/main/java/expo/modules/kotlin/views/ExpoView.kt`), and React Native's `ReactViewGroup.requestLayout()`
  is a no-op. After a row batch the adapter notifications make the `RecyclerView` call `requestLayout()`, which stops
  at `GoatThreadFeedView`; Yoga never lays it out again because its frame does not change, so no row is ever bound.
- The `compile-android.sh` stub for `ExpoView` was a bare `FrameLayout`, so nothing modelled the dropped request.
- View `AsyncFunction`s run on `Queues.MAIN` (`views/ViewDefinitionBuilder.kt:57`), so the call path itself worked.

## Decisions
- `GoatThreadFeedView` sets `override val shouldUseAndroidLayout = true` (composer, secret input and workspace
  navigation views already do). Review diff and terminal views size their own children and are not affected.
- `FeedBatchCall.kt`: `runRowBatch` + `BatchSettlement` answer each call exactly once and reject on a refused decoder
  (after cleanup), a parse throw, a refused main hand-off or an apply throw; logs carry only the stage and exception class.
- `cleanup()` uses `shutdown()` so a queued batch still settles; the `resetWindow` branch follows the tail again after
  the layout that measures the new rows (C-Gate A P2).
- `createNativeFeedSender` gets a 5 s per-batch watchdog (`NATIVE_BATCH_TIMEOUT_MS`, same as GOAT Bot's
  `APPLY_TIMEOUT_MS`) that falls back to the RN feed; a timer firing more than twice its deadline late (app suspended)
  re-arms instead (C-Gate B P2).

## Verification Proofs
- RED: `./gradlew :goat-mobile-thread-feed-native:testDebugUnitTest` with the override removed: 3 of 5 tests fail with
  `childCount` 0 after an accepted batch (`GoatThreadFeedViewTest`). GREEN with it: 5 of 5.
- Mobile: `vp test run --project unit --project react` 1077 files, 9988 passed, 2 skipped; sender tests 8 of 8.
- `pnpm --filter @goat/mobile typecheck`, `pnpm lint:oxlint`, `pnpm run check:ratchets`,
  `node scripts/check-discipline.ts origin/goat2 HEAD`: clean. `crates/goat2-host-core/src/` untouched.
- `APP_VARIANT=production scripts/android-build.sh assembleRelease`: `lintVitalRelease` and `minifyReleaseWithR8` pass.
- C-Gate (codex / anthropic/claude-opus-5-5, xhigh): A (layout) PASS, B (settlement + JS fallback) PASS; P2s fixed.
- NOT RUN: on-device check (no emulator on the build machine); the Robolectric test is not in any CI job yet.
