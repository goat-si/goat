# Mobile ProMotion 120Hz, Row/Streaming Churn Reduction & Native Cache Hardening

Date: 2026-12-18
Base: `origin/goat2` (`a89b76534a`)
Work Class: C3 (cross-module mobile runtime + iOS/Android native Swift/Kotlin/C bridges)

## Summary

Unlocked 120Hz ProMotion display cadence on iPhone Pro, eliminated resting row Reanimated/`onLayout` churn on Home and Thread feeds, removed per-delta Fabric prop churn and end-of-stream unmount freezes in streaming Markdown, and bounded native Swift/Kotlin/C memory caches with explicit memory-warning eviction and teardown.

## Root Causes & Changes

### 1. ProMotion 120Hz & Row Churn
- `apps/mobile/app.config.ts`: added `CADisableMinimumFrameDurationOnPhone: true` to `ios.infoPlist` so Core Animation / `CADisplayLink` runs at 120Hz on ProMotion iPhones instead of capping at 60Hz.
- `apps/mobile/src/features/threads/thread-feed/DisclosureRow.tsx`: replaced unconditional `react-native-reanimated` `<Animated.View collapsable={false}>` on every row with React Native's native-driven `Animated.View` using lazily allocated `Animated.Value`s (`useNativeDriver: true`) only while a row below the anchor or entering actually animates, while preserving a single wrapper identity across `idle -> preparing -> playing -> settled` so descendants (`McpAppWebView`, `AssistantMarkdownBlocks`) never remount.
- `apps/mobile/src/features/home/thread-swipe-actions.tsx`: removed `onLayout setState` (eliminating the second React commit on every mounted/recycled Home row), cut resting `SharedValue` allocations from 6 to 3, and deferred `<SwipeActionsEnvelope>` / `<ThreadSwipeActions>` (its `useAnimatedReaction` and 8 button `useAnimatedStyle` worklets plus `useWindowDimensions` / `useScaledTextRole`) behind a width-preserving placeholder `<View>` until swipe opens.

### 2. Streaming Markdown Fabric Prop Stability & End-of-Stream Retention
- `apps/mobile/src/native/EnrichedMarkdownText.tsx`: extracted module-level `MARKDOWN_CONTAINER_STYLE` and `MATH_MD4C_FLAGS` and memoized `md4cFlags`, `wrapperStyle`, `onLinkPress`, `onImagePress`, and Android `onLinkLongPress` (`MarkdownMenuAnchor`) so streaming deltas no longer pass fresh Fabric prop identities on every token.
- `apps/mobile/src/lib/markdownDocument.ts`: raised `PARSE_CACHE_CAPACITY`, `NORMALIZE_CACHE_CAPACITY`, and `STREAM_CACHE_CAPACITY` from 4 to 24 and registered `clearMarkdownCaches` with `registerMemoryWarningEviction`.
- `apps/mobile/src/features/threads/LiveAssistantMarkdownContent.tsx`: memoized citation rendering alongside message suppression/sanitization, retained already-settled streaming chunks smoothly across `streaming: true -> false` instead of unmounting and re-parsing the entire reply at stream end (falling back cleanly to single-document rendering on footnotes or replaced text), made `hasWideMarkdownBlock` incremental per settled chunk + tail, and registered chunk caches with `registerMemoryWarningEviction`.
- `apps/mobile/src/features/diffs/nativeReviewDiffHighlighter.ts`: wired the 64 MiB `tokenCache` into `registerMemoryWarningEviction`.

### 3. Native Swift, Kotlin & C Cache Bounds and Lifecycle Teardown
- `apps/mobile/modules/goat-composer-editor/ios/GoatComposerEditorView.swift`: replaced unbounded `iconImages` dictionary with a 4 MiB / 64-entry `NSCache` + memory-warning eviction, downsampled oversized chip icons to <= 128px, moved file-URL icon decodes and pasted temp-image PNG encoding/disk writes/stale-file sweeps onto utility background queues, added 5s request timeout + `deinit` task cancellation, guarded icon-load redraws against eviction loops, and isolated per-item paste write failures.
- `apps/mobile/modules/goat-thread-feed/ios/GoatThreadFeedView.swift`: added main-thread `deinit` teardown for `FeedWebViewPool` (clearing callbacks and applying `.background` pressure), bounded `markdownCaches` to 128 LRU entries, and purged `markdownCaches` and layout `cachedHeights` on memory warning / background transitions.
- `apps/mobile/modules/goat-thread-feed/ios/FeedCollectionViewLayout.swift`: bounded `cachedHeights` to 512 entries with generation-tagged eviction + bounded compaction and added `purgeCachedHeights()` without disrupting the active Fenwick height tree.
- `apps/mobile/modules/goat-thread-feed/ios/FeedMarkdown.swift`: hoisted `sigilRegex` and replaced per-character string slice/lowercasing allocations for `www.` and double-emphasis checks with zero-allocation scalar checks. (Note: `Array(chars[...])` slice copies were already eliminated on `origin/goat2`.)
- `apps/mobile/modules/goat-thread-feed/android/src/main/java/expo/modules/goatthreadfeed/GoatThreadFeedView.kt`: bounded `markdownCaches` via `LruCache(128)`, evicted on `onTrimMemory`/`onLowMemory`/`cleanup`/disjoint reset, and cleared `stableIds` on disjoint reset and `cleanup`.
- `apps/mobile/src/features/threads/ThreadFeedNativeAdapter.tsx`: deduplicated `setHeldIds` via `heldIdsRef` membership comparison so accepted batches with unchanged row IDs skip extra React commits.
- `apps/mobile/modules/goat-highlights/{cpp/goat_highlights.{h,c},ios/GoatHighlightsModule.swift,android/src/main/cpp/goat_highlights_jni.c,android/src/main/java/expo/modules/goathighlights/GoatHighlightsModule.kt}`: added `goat_highlights_trim_memory()` + one-time `wasm_rt_init()` guard, serialized iOS tokenization and trim under a process-global static `NSLock`, and wired iOS/Android OS memory-warning observers and module teardown.
- `apps/mobile/modules/goat-watch-bridge/ios/GoatWatchBridgeModule.swift`: promoted `watchQueue` to a shared static serial queue and cleared `WCSession.default.delegate = nil` in `OnDestroy` when still pointing to the module's proxy.

## Mobile Native Boundary Pre-Flight Check
1. Header owner: unchanged (no headers modified).
2. First body pixel (`y`): unchanged (no top-inset changes).
3. Bottom & keyboard axis: unchanged.
4. Legacy OS & hardware fallbacks: `CADisableMinimumFrameDurationOnPhone` is safely ignored on 60Hz devices; `NSCache`, `LruCache`, `ComponentCallbacks2`, and `#if canImport(WatchConnectivity)` cover all supported iOS 18–27 and Android API 24–36 targets.
5. Cancellation & fallback recovery: `ThreadSwipeable` preserves exact right-action width before mounting actions and resets cleanly on close/recycle/dormant; `GoatComposerEditorView` falls back cleanly if image paste yields zero URLs and cancels pending icon loads in `deinit`; `GoatThreadFeedView` tears down pooled WebViews on main in `deinit`.

## Verification

- Fail-first red -> green verified across 9 mobile Vitest test suites (13 fail-first assertions red before fixes, all green after) and native iOS Swift + C smoke tests.
- Focused mobile Vitest (10 files, 58/58 passed): `app.config.test.ts`, `DisclosureRow.test.tsx`, `thread-swipe-actions.test.tsx`, `EnrichedMarkdownText.test.tsx`, `markdownDocument.streaming.test.ts`, `LiveAssistantMarkdownContent.streaming.test.tsx`, `nativeReviewDiffHighlighter.test.ts`, `ThreadFeedNativeAdapter.test.tsx`, `modules/goat-watch-bridge/native-queue.test.ts`, `MobileBotCleanChat.test.tsx`.
- React Compiler coverage (`src/reactCompilerCoverage.test.ts` on all 5 touched TSX components + full 2,372-test run including `colorClassCoverage.test.ts`, `markdownDocument.test.ts`, `highlights.test.ts`): passed.
- Mobile typecheck (`pnpm --filter @goat/mobile typecheck`): exit 0.
- Lint (`pnpm lint:oxlint`): 0 warnings, 0 errors across 13,252 files.
- Discipline check (`node scripts/check-discipline.ts origin/goat2 HEAD`): 0 findings.
- Ratchets (`pnpm check:ratchets`): all checks passed on base `534cb24f3c`; on merged `423cc5ff8e` (base `a89b76534a`), every mobile/TS/Android/seam ratchet passed while upstream `origin/goat2` had a pre-existing `+1` on `rust-file-lines-over-1000` (`135 / 134`, zero Rust files modified in this change).
- Diff hygiene (`git diff --check origin/goat2...HEAD`): exit 0.
- iOS native Swift suites:
  - `bash apps/mobile/modules/goat-composer-editor/tests/run-ios.sh`: all passed (including bounded 4 MiB async chip icon cache and memory-warning eviction).
  - `bash apps/mobile/modules/goat-thread-feed/tests/run-ios.sh`: iOS simulator SDK compile ok; 321/321 checks passed.
  - `bash apps/mobile/modules/goat-thread-feed/ios/Tests/run-interactions.sh`: 57/57 passed.
  - `xcrun swiftc -parse` against iOS 18.0 simulator SDK on all 6 modified Swift files: ok.
- C native highlights smoke (`goat_highlights_trim_memory` tokenize -> trim -> re-tokenize): passed (`records=4`).
- Independent code review (`gpt-6.3-astra`, high reasoning effort, default tier): Round 1 found 0 P0 / 3 P1 + 4 P2 (all fixed and merged with `origin/goat2`); Round 2 **APPROVE (0 P0 / 0 P1)** on `423cc5ff8e`.

### NOT RUN
- `NOT RUN:` Android Robolectric/Gradle test execution (`kotlinc` / Android SDK test runner not invoked on this host; covered by `ci:mobile` / Android CI).
- `NOT RUN:` Release Hermes iOS Simulator build and screenshot evidence (coordinated separately on the PR head).
- `NOT RUN:` Full 1,224-file `@goat/mobile` Vitest suite and physical-device 120Hz frame-pacing capture.
