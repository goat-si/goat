# iOS Native Thread Feed Performance Optimization (2026-12-14)

## Goal & Scope

Make the iOS native thread / GOAT Bot feed (`apps/mobile/modules/goat-thread-feed/ios/**`) feel genuinely native and substantially faster across long-thread open, warm/cold scrolling, active streaming (prose, fenced code blocks, and off-screen streaming while scrolled up), and composer/keyboard responsiveness, while preserving 100% of the UIKit + Rust SSOT (`#6026`) architecture, public Swift/Expo/`GoatPenRs` interfaces, `DESIGN.md` §10.2 invariants, and visual/UX behavior.

- **Base branch & commit:** `origin/goat2` at `32cec457f67` (checked live against origin; zero overlap with `#6026` Rust SSOT reducer consolidation, `#5958` catch-up batch, `#6011` JS burst renders, `#6029` instant tab shells, or `#6015` native feed graduation).
- **Owned scope:**
  - Production & tests: `apps/mobile/modules/goat-thread-feed/ios/**`
  - Extended test-only scope (coordinator-approved): `apps/mobile/modules/goat-thread-feed/tests/ios/**` (separate commit `04478cf71e` restoring compilation after `#6026` removed `TextLane.units` and migrated the diffable data source identifier type to `ExactRowID`).
  - Unique iOS devlog: `docs/design/devlog/2026-12-14-ios-thread-feed-perf.md`.
- **Selected feed verification (JS vs Native):**
  - `apps/mobile/src/features/threads/ThreadFeed.tsx:137` mounts `ThreadFeedNativeAdapter` -> `GoatThreadFeedView` whenever `!nativeFallback && goatThreadFeedLinked()`.
  - `apps/mobile/src/native/goatThreadFeedLinked.ts:17-26` checks native module presence, registered view config, and `mod.isBackendAvailable() === true` (registered lazily by `GoatPenRsModule.OnCreate` via `FeedReducerRegistry.shared.register(GoatFeedReducerBridge.make)`).

## Work Class & PABCD Audit / Review Trail (Neon + Neon)

- **Work class:** **C3** (replaces collection view layout engine, incremental markdown pipeline, code block layout, cell reuse caching, and `ExactRowID` hashing inside the native iOS feed module).
- **Phase-A Independent Design Audit:**
  - Round 1 + compact follow-up returned `BLOCK` with 6 P0 and 6 P1 findings (all resolved in design before Phase-B implementation):
    - P0 #1: Base `FeedCell.preferredLayoutAttributesFitting` must use `systemLayoutSizeFitting` with horizontal `.required` / vertical `.fittingSizeLevel` so all 10 Auto Layout cell subclasses size accurately under a custom `UICollectionViewLayout`.
    - P0 #2: Guard `collectionView.numberOfSections > 0`, source `itemCount` and row IDs from the live collection view/data source (never `model.rows.count` out of sync), return fresh `UICollectionViewLayoutAttributes`, and invalidate siblings below interior height changes.
    - P0 #3: Manual-layout `FeedCodeBlockView` must override `intrinsicContentSize` and call `invalidateIntrinsicContentSize()` so `FeedApprovalCell`'s `UIStackView` never collapses command blocks to 0pt, and measure real CoreText line widths for ASCII + CJK horizontal scrolling.
    - P0 #4: Skip `followTailIfPinned()` only when `!anchor.pinned` OR (no layout invalidation AND already within `0.5pt` of pinned bottom) so programmatic offset resets while pinned still return to bottom (`ViewTests.swift:296-300`).
    - P0 #5: Never retain `FeedModel`'s full `String` in `MarkdownCache` (preserving unique Swift COW ownership for O(1) `value.append(text)`); drive incremental appends from `delta.textDeltas` with cross-chunk raw-LF (`\r` + `\n` vs `\r` + `\r\n`) handling and `FeedMarkdown.parseNormalized`.
    - P0 #6: `ExactRowID.hash(into:)` must feed `hasher.combine(bytes:)` identically on both contiguous Swift `String` and bridged `NSString` fallback buffers.
    - P1 #1–#6: Invalidate height/render caches on `toggle`, `resetWindow`, `setContentPadding`, off-screen streaming, theme, Dynamic Type, and memory warnings; keep `self.row` updated in all `updateText` overrides (fixing stale `FeedToolCell.row`); widen `FeedUserCell` bubble on same-line streaming; keep `baseSnapshot` free of sticky reconfigure/reload marks; pool excess `FeedMessageFooter` buttons off-hierarchy with tag dispatch; isolate `.hangulWordPriority` paragraph styles to prose (never code/tool); flush stale off-screen heights on `scrollToBottom`.
- **Phase-C Independent Regression Review:**
  - Round 1 on `61aeb911bf`: `REQUEST_CHANGES` (2 P0, 1 P1, 1 P2, 1 P3):
    - P0 #1: `FeedCollectionViewLayout.affectedIndexPaths(from:)` invalidated only up to `maxVisible + 16`, leaving UIKit's internal attribute cache stale for previously visited far-tail items after an interior height change -> fixed to invalidate `start..<itemCount` for interior changes while keeping O(1) `[start]` for tail streaming (Test 11).
    - P0 #2: `advanceMarkdownCaches(from: delta.textDeltas)` ran after `dataSource.apply`, allowing double-append when an off-screen row mounted in the same mixed structural + `appendText` batch -> moved ahead of `dataSource.apply` (Test 12).
    - P1: `snapToBottomOnNextPrepare` leaked on small initial tail appends (`<= 32` rows) and lacked a `self.anchor.pinned` guard -> consumed across every `prepare()` branch and guarded on `anchor.pinned` (Test 13).
    - P2: Byte-exact `utf8.starts(with:)` in `FeedCodeBlockView.isPrefixAppend` and UTF-8 `0x0A` line splitting for CRLF grapheme clusters.
    - P3: Call `emitVisibleRange()` when `followTailIfPinned()` moves offset without layout invalidation.
  - Round 2 on `209b4b4392`: **`APPROVE`** (0 P0, 0 P1, 0 P2, 0 P3 open; fresh `284/284` + `57/57` verified).

## Baseline Diagnosis & Root Causes (Unchanged Production at `04478cf71e`)

Sub-component profiling on Apple Silicon Mac Catalyst (`-O`, zero test-backend overhead via O(1) pre-built `FeedAppliedDelta` backend) isolated the real wall-clock hot paths:

1. **`UICollectionViewCompositionalLayout` O(N) per-invalidation section solver:**
   - `invalidateItems(1) + layoutIfNeeded()` cost `0.43 ms` at `N=300` and **`3.50 ms`** at `N=3,000` even on empty cells; full 3,000-row tail streaming hit **`12.29 ms` p50 / `38.34 ms` p99** and 1-row tail insert hit **`9.96 ms` p50**.
   - Off-screen streaming deltas on a 500-row thread while scrolled up still called `invalidateLayout` + `layoutIfNeeded` + double `emitVisibleRange` on every delta (**`3.72 ms` p50 / `5.54 ms` p99**).
   - Opening a 300-row thread at the bottom mounted and configured ~15 top rows at `contentOffset.y = 0` before jumping to the bottom (**`16.71 ms` p50 / `34.00 ms` p95**).
2. **`FeedCodeBlockView` Auto Layout inside `UIScrollView` + `UIStackView`:**
   - Streaming a 120-line fenced code block took **`9.23 ms` p50 / `27.78 ms` p99** per delta (`FeedCodeBlockView` Auto Layout `layoutIfNeeded` alone took `2.60 ms` p50 / `7.60 ms` p95) plus `code.split(separator: "\n")` allocations per delta.
3. **Per-delta `FeedMessageFooter` churn & `MarkdownCache` / `FeedTheme` allocations:**
   - `FeedAssistantCell` and `FeedUserCell` fell back to `FeedCell.updateText` -> `render(row)` -> `footer.configure`, destroying and recreating every `UIButton` (`0.23 ms` per token).
   - `MarkdownCache.update` scanned the whole accumulated string for `\r`, `memcmp`d all `stableBytes`, and copied `stableBlocks + tailBlocks` on every delta.
   - Cell reuse on scroll rebuilt all `UIFont`s, `NSMutableParagraphStyle`s, `NSAttributedString`s, and `FeedUserCell.naturalWidth` (twice per appearance).

## Red -> Green Regressions

Added to `apps/mobile/modules/goat-thread-feed/ios/Tests/FeedInteractionTests.swift`:
- **RED on unchanged production (`04478cf71e`, `34/38 passed`, exit 1):**
  1. `feed uses custom O(log N) vertical layout instead of CompositionalLayout` — FAILED.
  2. `streaming append preserves footer UIButton instances without churn` — FAILED.
  3. `tool cell.row updates on streamed output` — FAILED (`Optional("line1")` instead of `"line1\nline2"`).
  4. `FeedCodeBlockView uses manual layout without nested UIStackView` — FAILED.
- **GREEN on final head (`209b4b4392`, `57/57 passed`, exit 0):** all 4 red regressions plus CRLF chunk-boundary parity (`\r` + `\n` and `\r` + `\r\n`), wide CJK horizontal scroll, Auto Layout cell padded widths, empty-reset safety, interior height expand far-tail invalidation (Test 11), mixed structural+appendText no-double-append (Test 12), and small initial tail append unpinned stability (Test 13).

## Before vs After Measurements (Same Workloads, 3 Repeats Each)

Environment: Apple Silicon Mac Catalyst `-O` (`swiftc -O -target arm64-apple-ios16.1-macabi`), pure production main-thread timing with zero test-backend overhead (pre-built `FeedAppliedDelta`s identical to Rust `FeedReducer` output). Table shows median of 3 independent runs (p50 / p95 / p99 in ms):

| Workload | Samples/run | Before (`04478cf71e`) p50 / p95 / p99 | After (`209b4b4392`) p50 / p95 / p99 | Speedup (p50 / p99) |
|---|---:|---:|---:|---:|
| `P1_cold_mount_20_rows` (native mount+layout slice) | 30 | 0.320 / 0.943 / 34.997 | 0.379 / 1.104 / 36.199 | ~parity (first-run UIKit font init) |
| `P2_open_long_thread_300_rows` (initial open) | 15 | 16.705 / 33.995 / 33.995 | 8.924 / 21.209 / 21.209 | **1.9× / 1.6×** |
| `P2a_scroll_300_rows_cold_step` | 120 | 2.824 / 3.597 / 3.796 | 1.582 / 2.077 / 3.202 | **1.8× / 1.2×** |
| `P2b_scroll_300_rows_warm_reuse_step` | 240 | 0.720 / 1.428 / 1.685 | 0.253 / 0.583 / 0.696 | **2.8× / 2.4×** |
| `P3a_stream_prose_300rows_with_footer` | 300 | 2.325 / 2.447 / 2.633 | 0.063 / 0.182 / 0.197 | **36.9× / 13.4×** |
| `P3b_stream_code_fence_300rows` (120 lines) | 240 | 9.229 / 25.870 / 27.781 | 0.217 / 0.325 / 0.335 | **42.5× / 82.9×** |
| `P3c_stream_tail_3000rows` | 300 | 12.292 / 35.498 / 38.335 | 0.351 / 0.601 / 0.681 | **35.0× / 56.3×** |
| `P4a_offscreen_stream_delta_500rows` (scrolled up) | 300 | 3.715 / 4.880 / 5.537 | 0.029 / 0.046 / 0.050 | **128.1× / 110.7×** |
| `P4b_scroll_step_during_stream_500rows` | 300 | 0.055 / 0.172 / 4.487 | 0.029 / 0.197 / 0.427 | **1.9× / 10.5×** |
| `P5a_typing_unchanged_props_300rows` | 300 | 0.000 / 0.000 / 0.000 | 0.000 / 0.000 / 0.000 | parity |
| `P5b_typing_composer_inset_grow_300rows` | 200 | 0.024 / 0.037 / 0.697 | 0.024 / 0.034 / 0.201 | parity / **3.5× p99** |
| `P6_tail_insert_1row_on_3000rows` | 60 | 9.958 / 10.188 / 10.570 | 1.483 / 1.715 / 2.209 | **6.7× / 4.8×** |

Continuity metric (`tests/run-ios.sh` end-to-end including test JSON encoding + `TestFeedReducerBackend`):
- `streaming append on a 22100-unit message`: Before p50 `1.198 ms` / p95 `1.489 ms` -> After p50 `0.642 ms` / p95 `0.956 ms` (1.9× including test JSON harness overhead).
- `catch-up batch (3000 held rows, 937 ops)`: Before `147.6 ms` -> After `76.7 ms` (1.9× including test reducer overhead).

## Tradeoffs & Parity

- **Memory tradeoff:** `FeedMarkdownRenderCache` holds at most 128 rendered rows' attributed strings/heights and is purged immediately on theme change, Dynamic Type change, `setContentPadding`, `resetWindow`, memory warning, and entering background. `FeedCollectionViewLayout.cachedHeights` holds one `CGFloat` per measured `ExactRowID` (~16 B/row) and clears on width/theme/Dynamic Type/`resetWindow`.
- **Interior height change tradeoff:** Changing the height of an interior row (`start < itemCount - 1`, e.g. expanding an earlier reasoning/tool block) invalidates `start..<itemCount` so UIKit never serves stale cached frames below; this is O(N - start) on rare manual toggles while hot tail streaming (`start == itemCount - 1`) stays strictly O(1).
- **Parity preserved:** All 15 `FeedKind` cell classes, `DESIGN.md` §10.2 typography weights (400/500/600), CJK `.hangulWordPriority` prose isolation, Dynamic Type, `ExactRowID` NFC/NFD byte-exact identity, `WebViewLru` caps, `FeedApprovalCell` command blocks, `FeedSelectionController` context menu, and `GoatPenRs` Swift 6 UniFFI contracts remain intact.

## Active Commits

| Commit | Purpose |
|---|---|
| `04478cf71e` | `test(mobile-feed): restore iOS Swift test harness after #6026` (`tests/ios/**` only) |
| `61aeb911bf` | `perf(mobile-feed): replace CompositionalLayout with O(log N) layout and eliminate per-delta iOS streaming churn` |
| `209b4b4392` | `fix(mobile-feed): resolve Phase-C Neon review P0/P1/P2/P3 findings` (Neon Round 2 `APPROVE`) |

## Verification Proofs & `NOT RUN:`

Passed fresh on `209b4b4392` (plus final check after devlog commit):
- `bash apps/mobile/modules/goat-thread-feed/tests/run-ios.sh` -> `iOS simulator SDK compile: ok`, `284/284 checks passed`
- `bash apps/mobile/modules/goat-thread-feed/ios/Tests/run-interactions.sh` -> `57/57 passed`
- `pnpm --filter @goat/mobile test modules/goat-thread-feed freezeGuard --maxWorkers=6` -> `3 files, 29/29 passed`
- `apps/mobile/modules/goat-pen-rs/scripts/generate-bindings.sh --out <scratch> --check` -> `check: deterministic`, `check: Swift 6 smoke test passed`
- `pnpm check:ratchets` -> PASS
- `node scripts/check-discipline.ts origin/goat2 HEAD` -> `discipline: 0 finding(s)`
- Release Hermes `GOAT2Dev.app` (`arm64` simulator, dev Pen channel, `GoatPenRs` linked via coordinator-supplied stamped Vendor, ad-hoc signed) built cleanly with `** BUILD SUCCEEDED **` for both unchanged baseline `04478cf71e` (`ios-before.zip`, SHA256 `e977af755f61d3abae7c4765000d1b4a71118950d8ff7d7ab5bb85dffd5d15d2`) and optimized `61aeb911bf` (`ios-after-61aeb911bf.zip`).

Explicit `NOT RUN:` lines:
- `NOT RUN: Interactive iOS Simulator Phone Use UI driving, live paired-E2E timing (app launch to interactive / live stream scroll / live typing), and populated simulator screenshots on this host`: GOAT Phone Use returned `permission_denied` / `device_access_disabled` (`device.list`) and `device_agent_access_disabled` (`screen.phone()`) for this thread; respected the permission stop without bypassing Phone Use. Paired before/after simulator validation is owned by the coordinator host where Phone Use is enabled using `ios-before.zip` and the combined head rebuild on preserved DerivedData.
- `NOT RUN: Local Rust aarch64-apple-ios / aarch64-apple-ios-sim compilation`: `build-goat-pen-rs.sh preflight ios` exited 3 (owner-only targets not installed on this host, `AGENTS.md` §9); coordinator supplied matching stamped `GoatPenRs` Vendor artifacts for the Release Hermes build.
- `NOT RUN: Android / Kotlin tests (run-kotlin.sh / compile-android.sh)`: iOS-only lane on macOS (`docs/lanes/PART9.md`).
