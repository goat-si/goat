# Android Native Thread Feed 10x Speed Optimization

## Goal
Make GOAT 2 Android's native thread / Bot feed (`apps/mobile/modules/goat-thread-feed/android/**`) feel
instant and native-smooth (10x target on hot native paths) with **unchanged architecture, UX, and behavior**:
- Zero visual, semantic, scrolling/anchor, text-selection, accessibility, interactive-row, or WebView-isolation regressions.
- Preserve Rust SSOT (`PR #6026`) and prior Android catch-up / warm-resume optimizations (`PR #5961`) without repeating or weakening them.
- Prove improvements with RED -> GREEN regression tests (work-count and semantic invariants), reproducible JVM + Robolectric SDK 35 before/after medians and tails (with work counts reported separately from time), and before/after `arm64-v8a` Release Hermes Dev APKs built via `scripts/android-build.sh` on the Linux build host.

## Scope & Classification
- **Class:** C2/C3 (Android native thread feed hot paths, tests therein, and unique devlog).
- **Strict owned write scope:**
  - `apps/mobile/modules/goat-thread-feed/android/**`
  - `docs/design/devlog/2026-12-14-android-native-feed-speed-10x.md`
- **Out of scope (untouched):** all `ios/**`, `crates/**`, `apps/mobile/src/**`, `apps/mobile/modules/goat-pen*`, `apps/mobile/modules/goat-thread-feed/tests/android/**` (verified read-only via `FeedCoreTest.kt`), `apps/web/**`.

## Baseline & Audit Evidence
- **Base commit (verified):** `origin/goat2` = `32cec457f673e4979bbc1871c3198297ca1f6c5f` (2026-12-14).
- **Baseline compile blocker found & repaired separately:**
  - At `32cec457f67`, `:goat-mobile-thread-feed-native:compileReleaseKotlin` failed on `FeedHolders.kt:323,458,459,486` because `PR #6026` changed `FeedRow.bool(key)` in `FeedModel.kt:59` to return `Boolean?` while every Android caller expects non-null `Boolean` (matching iOS `FeedCells.swift:15`).
  - Commit `1fa9814f363ebac466d0878db62ed793cb0e550f` (`fix(mobile-android): restore FeedRow.bool non-null return for Android compile`) applies ONLY that 1-line compile repair (zero speed edits, no merge of `#6027`) as the minimal compilable BEFORE baseline.
- **Host / Device state (observed on the Linux build host):**
  - `scripts/disk-preflight.sh`: `ok, 351–402 GB free` (`kache 2.4.0` ok).
  - Android emulator (`goat-dev`): unavailable on headless Linux build host (`device.list` empty, no `Sdk/emulator` or AVDs; toolchains are owner-only). On-device/emulator paired E2E is recorded as `NOT RUN:` and `arm64-v8a` Release Hermes Dev APKs are built via `PEN_CHANNEL=dev APP_VARIANT=development scripts/android-build.sh assembleRelease` for local coordinator emulator testing.

## Independent Audit (PABCD Phase A)
- **Verdict:** `REQUEST_CHANGES` — 4 P0s, 7 P1s, 4 P2s, 3 P3s. **All 18 items incorporated in Phase B:**
  - **P0 #1 (`FeedHolders.kt`):** View-scoped char-bounded `LruCache` (`256 * 1024` chars) storing ONLY immutable `SpannedString` / plain `String` keyed by `(block, palette)`, cleared on `setThemeJson()`/`onTrimMemory()`/`onLowMemory()`/`cleanup()`, skipping `blocks.lastIndex` on `!full` streaming updates; stateless `FeedLinkSpan` delegating via `(widget.parent as? FeedMarkdownBlocks)?.onLink`.
  - **P0 #2 (`FeedMarkdown.kt`):** `ConcatList : AbstractList<MarkdownBlock>` with frozen `stableCount`; append-only `stableBlocksList` replaced with a fresh `ArrayList()` on prefix reset (never `.clear()`).
  - **P0 #3 (`FeedMarkdown.kt`):** Open-fence fast path engages only after `\n`-terminated opening fence (`openFenceBodyStart`), checks unterminated closing fence + re-opening on every update, and tracks `tailPrefixEmitted` so `unchangedPrefix` never over-skips on the first transition.
  - **P0 #4 (`FeedMarkdown.kt`):** Direct `MarkdownCache.update(source)` verifies exact prefix via `regionMatches` and falls back on `\r` boundary splits; `GoatThreadFeedView` single-row `FeedTextLaneDelta.Append` records `markExactAppend(prev, next)` verified in O(1) by pointer identity (`source === verifiedAppendNext && prevRaw === verifiedAppendPrev`) while still scanning only the newly appended suffix for `\r`.
  - **P1 #5 (`FeedModel.kt`):** Pre-mutation validation in non-structural and append-only tail-insert fast paths guarantees atomic failure.
  - **P1 #6 (`FeedHolders.kt`):** Code block long-click reads mutable `CodeBlockState.code` (preserving `""` instead of `" "`); recycling `Quote` -> prose resets `background = null` and `setPadding(0, 0, 0, 0)`.
  - **P1 #7 (`FeedHolders.kt`):** Full `CardHolder` view reuse across all 9 kinds (`DIFF`, `PLAN`, `APPROVAL`, `SUBAGENT`, `BOT_ACTIVITY`, `ARTIFACT`, `MEDIA`, `STATUS`, `SEPARATOR`) with zero `removeAllViews()`, explicit `isClickable = false` reset when `turnId`/`threadId` absent, pooled trailing slots set `GONE`, row-driven color updates every bind, primary approval button stroke reset `setStroke(0, 0)`, and `mediaScroll.scrollTo(0, 0)` on row change.
  - **P1 #8 (`FeedHolders.kt`):** `MarkdownHolder` computes `same` before mutating `renderedRowId`, skips footer work on same-row streaming updates when theme unchanged, reuses `actionViews` (with `contentDescription = label`) separately from non-clickable `metaView` (`contentDescription = null`), and guards collapsed reasoning theme state.
  - **P1 #9 (`FeedHolders.kt`):** `WebViewHolder.render` calls `frame.requestLayout()` when `frame.layoutParams.height != nextHeight`.
  - **P1 #10 (`GoatThreadFeedView.kt`):** Single coalesced `framePostRunnable` executing `followTailIfPinned()` before `emitVisibleRange()`, clearing flags and removing callbacks in `onDetachedFromWindow()` and `cleanup()`.
  - **P1 #11 (`GoatThreadFeedView.kt`):** `markdownCaches.clear()` only on disjoint reset (`resetKeptSameKindCount == 0`); overlapping resets preserve surviving unchanged caches and invalidate only `resetForgottenIds` and `resetReboundPositionsAsc`.
  - **P2 #12–15 & P3 #16–18:** Trailing-`\n` parity + index-based line scan + lazy containers + interned delimiter markers + single-pass char-mask `inlineEnds` skip in `FeedMarkdown.kt`; `FontMetricsInt` reuse + layout-invalidation guards in `applyText`; `ToolHolder.renderedOutput` cache; plain 1-run `String` fast path; view-scoped `MarkdownBlockViewPool` + cached `touchSlop` in `FeedLinkTextView`; singleton `TAIL_TEXT`/`TAIL_OUTPUT` payloads + 1-element payload fast path; `setItemViewCacheSize(8)` + `setMaxRecycledViews(16)` for native kinds only (not `HTML_RENDER`/`MCP_APP`); exact `HashMap` capacity sizing; cached `FeedKind.ENTRIES`; untouched `ReadableMap` key iteration (`tests/android/stubs/ReactBridgeStubs.kt` compatible) and `TextLane(base, String)`.

## Decisions
- **2026-12-14 (Coordinator + Android lead):** Keep the 1-line `FeedModel.kt:59` compile repair as its own clean commit (`1fa9814f363`) with zero speed edits and do not merge `origin/goat2` `#6027` into this benchmark branch. Rebuild `1fa9814f363` explicitly with `PEN_CHANNEL=dev APP_VARIANT=development` (since `build-pen-mobile.sh:5` defaults `PEN_CHANNEL` to `release`). Prioritize pushing the reviewed Android optimization commit on `goat2_speed1214_android` so the coordinator can integrate it before building the combined AFTER APK.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_speed1214_android` | Android speed lead | `apps/mobile/modules/goat-thread-feed/android/**` + devlog | `1fa9814f363` (minimal compile fix) -> `71ce38297e` (speed opts) -> `10a2fb6373` (review R1 fixes, `APPROVE` in R2) (2026-12-14) |

## Verification Proofs

### RED -> GREEN Regressions (Observed on the Linux build host, Robolectric SDK 35)
Command:
`./gradlew --no-daemon -Pandroid.builder.sdkDownload=false :goat-mobile-thread-feed-native:testDebugUnitTest --tests expo.modules.goatthreadfeed.FeedPerformanceAndSemanticsTest`

- **RED on `1fa9814f363` (before speed edits):** 4/4 regression tests FAILED:
  - `cardHolderReusesChildViewsAndPreservesSemanticsAcrossAllNineKinds`: FAILED (`STATUS streaming updateText must reuse TextView`)
  - `markdownStreamingReusesDrawablesFooterViewsAndPreservesCopyLinksAndSelection`: FAILED (`Code block background Drawable must be reused across streaming tokens`)
  - `markdownCacheExactRehitConcatImmutabilityOpenFenceAndCrlf`: FAILED (`Unchanged MarkdownCache.update must return cached block list`)
  - `overlappingResetPreservesSurvivingMarkdownCache`: FAILED (`Overlapping resetWindow must preserve MarkdownCache for unchanged surviving rows`)
- **GREEN after Phase B + Phase C R1 review fixes:** **23/23 Robolectric SDK 35 tests PASSED** (0 failures, 0 skipped):
  - `FeedInteractionTest`: 4/4 passed
  - `FeedPerformanceAndSemanticsTest`: 8/8 passed (2.27s default CI; `GOAT_BENCH=1` runs timing loops; always-on `deterministicWorkCountsStayZero` asserts all 5 work counts == 0; `footerMetaLazyArrivalAndThemeSwitchRestyleHiddenPooledViews` covers P1 #1 & #2)
  - `GoatThreadFeedViewTest`: 11/11 passed
- **Kotlin core fixture suite (`FeedCoreTest.kt` via `K2JVMCompiler` 2.2.21 + JDK 17):** **174/174 checks passed** (includes 1-char-at-a-time incremental oracle across all 27 `markdown.json` fixtures).
- **Contract suite (`pnpm --filter @goat/mobile test modules/goat-thread-feed/contract.test.ts`):** **23/23 passed** (119 ms).
- **Ratchets (`pnpm check:ratchets`):** PASS (`android-expoview-missing-layout: 0/0`).
- **Discipline (`node scripts/check-discipline.ts origin/goat2 HEAD`):** PASS (`discipline: 0 finding(s)`).

### Reproducible Before vs After Work Counts (Separate from Time)
Observed via `FeedPerformanceAndSemanticsTest.benchmarkAndroidFeedWorkloads` on `1fa9814f363` vs Phase B head:

| Work Count Metric | Before (`1fa9814f363`) | After (Phase B) | Reduction |
|---|---:|---:|---:|
| `STATUS` child view recreations (100 binds) | 99 | **0** | **100% eliminated** |
| `DIFF` child view recreations (100 binds) | 99 | **0** | **100% eliminated** |
| Open code-block `GradientDrawable` allocs (100 stream deltas) | 100 | **0** | **100% eliminated** |
| `MarkdownHolder` footer view recreations (100 binds) | 99 | **0** | **100% eliminated** |
| `MarkdownCache` list allocs on unchanged re-hits (200 re-hits) | 200 | **0** | **100% eliminated** |

### Reproducible Before vs After Timings (Medians & Tails)

#### A. Pure Kotlin JVM Hot Paths (JDK 17, 5 warmup / 25–50 runs)
| Benchmark | Before p50 / p95 / p99 (ms) | After p50 / p95 / p99 (ms) | Speedup (p50) |
|---|---:|---:|---:|
| `FeedModel.commit` 200 tail inserts on 3,000 rows | 10.981 / 19.086 / 23.062 | **0.133 / 0.525 / 0.554** | **82.6x** |
| `MarkdownCache` scroll re-hit (1,000 unchanged) | 2.223 / 5.663 / 5.857 | **0.035 / 0.070 / 0.074** | **63.5x** |
| `MarkdownCache` stream 300 deltas (200L open code, verified append) | 2.729 / 4.333 / 4.383 | **0.171 / 0.534 / 0.558** | **16.0x** |
| `FeedMarkdown.parse` cold (200 rich messages) | 2.535 / 2.623 / 2.643 | **0.962 / 1.019 / 1.041** | **2.6x** |
| `MarkdownCache` stream 400 deltas (40 blocks, verified append) | 1.821 / 2.404 / 2.818 | **1.134 / 1.373 / 1.718** | **1.6x** |

#### B. End-to-End Robolectric SDK 35 (`GraphicsMode.NATIVE`, 2 warmup / 7–9 runs)
*(Note: includes `TestFeedReducerBackend` JSON bridge + Robolectric NativeGraphics layout pass; `BENCH_ROBO_TAIL_100` is dominated by `TestFeedReducerBackend`'s in-test `ArrayList(2000)` copy rather than production `FeedModel.commit` which sped up 82.6x above.)*

| Workload | Before p50 / p95 / p99 (ms) | After p50 / p95 / p99 (ms) | Speedup (p50) |
|---|---:|---:|---:|
| `BENCH_ROBO_SCROLL_200` (200 mixed rows top->bottom->top) | 270.516 / 306.166 / 306.166 | **84.511 / 121.549 / 121.549** | **3.2x** |
| `BENCH_ROBO_OPEN_200` (200 mixed rows resetWindow + layout) | 110.089 / 124.805 / 124.805 | **77.460 / 89.110 / 89.110** | **1.4x** |
| `BENCH_ROBO_STREAM_250` (150 md+code + 60 status + 40 tool deltas) | 168.185 / 174.914 / 174.914 | **117.705 / 131.154 / 131.154** | **1.4x** |
| `BENCH_ROBO_TAIL_100` (100 tail inserts + insets on 2,000 rows) | 98.037 / 126.401 / 126.401 | **97.257 / 107.765 / 107.765** | **1.0x** (test-backend bound) |

### NOT RUN
- `NOT RUN:` Android emulator (`goat-dev`) paired E2E (`scripts/mobile-paired-e2e.ts --platform android`) and GOAT Phone Use UI timing — headless Linux host has no Android emulator or AVD installed (`device.list` empty). Local coordinator testing uses the `arm64-v8a` Release Hermes Dev APKs built on the Linux build host.

## Independent Review (PABCD Phase C)
- **Round 1 on `71ce38297e`:** `REQUEST_CHANGES` (2 P1, 1 P2, 2 P3):
  - **P1 #1 (Fixed):** Unconditionally restyle `metaView` and all `actionViews` (including `GONE` pooled slots) inside `if (themeChanged)` in `MarkdownHolder.renderFooter` (`FeedHolders.kt`); added regression for `meta: null -> non-null` and `2 -> 1 -> 2` actions across theme switch.
  - **P1 #2 (Fixed):** Unconditionally restyle all `mediaChipSlots` (including `GONE` pooled slots) inside `if (themeChanged)` in `CardHolder` (`FeedKind.MEDIA`); added regression for `3 -> 1 -> 3` chips across theme switch.
  - **P2 #3 (Fixed):** Separated always-on `deterministicWorkCountsStayZero()` (`assertEquals(0, ...)`) from `GOAT_BENCH=1`/`-Dgoat.bench=1`-gated `benchmarkAndroidFeedWorkloads()`.
  - **P3 #4 (Verified parity):** Original `applyText` computed `paint.fontMetricsInt.let { it.descent - it.ascent }` (excluding leading), matching `fm.descent - fm.ascent` identically.
  - **P3 #5 (Fixed):** Added O(1) `heldRows[item.position].id != item.id` guard on `updatedPositions` in `FeedModel.kt`.
- **Round 2 on `10a2fb6373`:** **`APPROVE`** (0 P0, 0 P1, 0 P2, 0 P3 remaining). Confirmed all Round 1 P1/P2/P3 items closed, scope strictly within `apps/mobile/modules/goat-thread-feed/android/**` + devlog, and clean tree ready to push.

## Open Gaps
- Rebuilding `1fa9814f363` BEFORE APK with `PEN_CHANNEL=dev APP_VARIANT=development` and verifying `Channel=dev` in `libgojni.so`; AFTER APK awaits coordinator's combined integration SHA.
- On-device/emulator paired E2E remains `NOT RUN` on headless the Linux build host and runs on the coordinator's local Android emulator using the delivered `arm64-v8a` Release Hermes Dev APKs.
