# Android Neon Swarm — Lane A3: Thread Chat, Composer, Android 15 IME, Diffs, Files & Native Text/Editor Modules

## Goal

Achieve GOAT 2 parity on Android (verified live on Android 15 API 35 emulator and exact-head iOS simulator) for Thread Chat, Composer, Android 15 IME keyboard behavior (including Korean/CJK composition and multi-line growth), Diffs (`goat-review-diff/android`), Syntax Highlighting (`goat-highlights/android`), Source Text fallback (`goat-source-text`), and File Preview/Selection (`features/files`).

## Baseline & Audit Evidence

- Baseline commit: `025fedd378b` (`origin/goat2`, 2026-12-08)
- Branch: `goat2_android_a3_chat_composer_ime`
- Observed checks at baseline:
  - `pnpm --filter @goat/mobile typecheck` -> exit 0
  - Focused Vitest suite (7 files, 20 tests) -> 7 passed, 20 passed
  - `expo prebuild --clean --platform android` (`APP_VARIANT=development`) -> exit 0

### Audit Findings & Fixes

1. **P0 — `apps/mobile/modules/goat-composer-editor/android/src/main/java/expo/modules/goatcomposereditor/GoatComposerEditorView.kt`**:
   - **Korean/CJK IME composition disruption**: `setControlledDocumentJson` previously called `applyTokenSpans()` unconditionally on every JS echo, removing/re-adding `ComposerChipSpan` instances even when text/tokens were unchanged and even while `BaseInputConnection.getComposingSpanStart(editable) >= 0`. Added `hasActiveComposingSpan`, `chipsMatchCurrentTokens`, `clearComposingSpansForControlledReset`, and deferred span/selection/theme/font/width redraws (`hasDeferredTokenSpanUpdate`, `deferredSelection`, `flushDeferredImeUpdates`) until active composition commits. Authoritative non-echo JS edits (`valueChanged == true`, e.g., Send clearing draft) clear composing spans and restart IME input so Gboard/Samsung IME drop stale Hangul buffers.
   - **Double event + revision bump per keystroke**: Added `shouldEmitPureSelectionChange(currentText, lastEmittedValue)` (mirroring `GoatComposerEditorView.swift`) so `onSelectionChanged` does not emit a premature selection event before `afterTextChanged`.
   - **Premature single-line expansion & missed multi-line growth**: Added `resolveLaidOutContentSize(editor.layout)` returning `null` when `editor.layout == null` instead of falling back to `editor.measuredHeight` (which included vertical insets), plus deduplicated `scheduleContentSizeEmit()` to report multi-line `layout.height` on the next frame after `afterTextChanged`.
   - **Spurious IME restart in `updateInputFlags()`**: Guarded `editor.inputType = flags` with `if (editor.inputType != flags)`.
   - **Unreliable `focusEditor()` before window focus**: Added next-frame `showSoftInput` retry when `!editor.hasWindowFocus()` or the initial synchronous call returns `false`.
   - Added Robolectric unit tests in `apps/mobile/modules/goat-composer-editor/android/src/test/java/expo/modules/goatcomposereditor/ComposerImeTest.kt`.

2. **P1 — `apps/mobile/src/features/threads/floating-working-control.tsx`**:
   - Fixed 5 icons (`compacting`, `child-input`, `held`, `goal`, `preparing`) that passed `tintColorClassName="foreground"` (missing Uniwind `accent-` prefix) to `tintColorClassName="accent-foreground"`, restoring dark-mode icon tint on Android. Added regression test in `apps/mobile/src/features/threads/FloatingWorkingControl.screen.test.tsx`.

3. **P1 — `apps/mobile/modules/goat-review-diff/android/`**:
   - `GoatReviewDiffModule.kt`: added `Prop("contentInsetTop")`, `Prop("bounces")`, `Prop("refreshEnabled")`, `Prop("refreshing")`, and `"onPullToRefresh"` event for parity with shared callers.
   - `GoatReviewDiffView.kt`: added `setContentInsetTop`, bounds checks in `onVisibleRowsChanged` before indexing `visibleRowIndices`, `onDebug("rows-decode-failed")` emission when `parseRows` fails on malformed JSON, full-height row clip rect for file header paths (preventing CJK/scaled font clipping), wrapped multi-line `StaticLayout` (up to 4 lines, `TruncateAt.END`) in expanded review comment cards, raised horizontal scroll indicator above `paddingBottom`, and CSS/RN `#RRGGBBAA` alpha-last hex conversion in `parseColor`/`parseColorOrNull`.
   - Added Robolectric unit tests in `apps/mobile/modules/goat-review-diff/android/src/test/java/expo/modules/goatreviewdiff/ReviewDiffAndroidParityTest.kt`.

4. **P1 — `apps/mobile/modules/goat-source-text/` & `apps/mobile/src/features/files/`**:
   - `SourceText.tsx`: split `FallbackSourceText` from `IosSourceText` so Android skips `flattenStyles`/`StyleSheet.flatten` `useMemo` per token run, defaults root `selectable` to `true` (matching iOS), leaves nested runs unforced, and strips `onSelectionChange`. Added `apps/mobile/modules/goat-source-text/src/SourceText.test.tsx`.
   - `source-file-document.ts` & `SourceFileSurface.tsx`: added `colorScheme` (`<meta name="color-scheme">`) and strict hex-validated syntax `tokens` rendering to `selectableSourceHtml`, and gated `NativeSourceFileSurface` `contentInsetTop` to iOS-only (Android uses an opaque `AppBar`). Updated `apps/mobile/src/features/files/source-file-document.test.ts`.
   - `ThreadFilesRouteScreen.tsx`: enabled `"Select text"` / `"Done selecting"` menu action on Android backed by non-blocking WebView selection.

5. **P2 — `apps/mobile/src/features/threads/ComposerPopoverAnchor.android.tsx` & `apps/mobile/src/features/keyboard/CommandPalette.tsx`**:
   - Clamped `ComposerPopoverAnchor.android.tsx` height with `Math.max(0, frame.y - COMPOSER_GAP)` and added `ComposerPopoverAnchor.android.test.tsx`.
   - Hid macOS `⌘1..⌘9` shortcut badges in `CommandPalette.tsx` on Android where `GoatKeyboardCommandsModule.kt` does not bind `thread.jump.*`.

## Decisions

- **Reverted `ReviewDiffCanvasDrawing.kt` medium-weight typeface change**: Running the Robolectric suite (`ReviewDiffGeometryTest.unwrappedWordDiffHighlightsCoverTheTextDrawCodeDraws`) caught that the existing regression test intentionally asserts kerning on `weight == "medium"` (`L` and `T`) to verify `drawWordDiffRanges` under kerned fonts. Kept `ReviewDiffCanvasDrawing.kt` unchanged so all 21/21 Robolectric tests pass without weakening existing tests.
- **Work class C3**: Red-first Vitest tests, Robolectric Kotlin verification, live Android 15 emulator visual verification across Thread Chat (closed + keyboard open typing), Diff Viewer, and File/Source Viewer (+ Android Select text mode), exact-head iOS Simulator boot proof, and independent Codex Terra `xhigh` pre-push review.
- **Strict Lane A3 ownership**: Zero changes to A1, A2, A4, or iOS Lane 1 files.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
| --- | --- | --- | --- |
| `goat2_android_a3_chat_composer_ime` | Lane A3 | Android chat, composer, IME, diffs, files, native text/editor modules | `9cac47a4319` (code tip reviewed & approved 2026-12-08; followed by devlog update commit) |

## Verification Proofs

- `scripts/disk-preflight.sh` -> exit 0.
- `pnpm --filter @goat/mobile typecheck` -> exit 0.
- Red-first Vitest verification (4 new/updated tests failed before fixes, passed after fixes).
- `vp test run` on `modules/goat-source-text`, `src/features/files`, `src/features/diffs`, `src/features/keyboard`, `src/features/threads` (focused + `FloatingWorkingControl.screen.test.tsx` + `ComposerPopoverAnchor.android.test.tsx`), and `src/reactCompilerCoverage.test.ts` -> 24/24 files, 1,807/1,807 tests passed; full `src/features/threads` suite -> 171/171 files, 960/960 tests passed.
- `pnpm check:ratchets` -> PASS; `node scripts/check-discipline.ts 025fedd378b HEAD` -> 0 findings.
- Kotlin compilation (`:goat-composer-editor:compileDebugKotlin`, `:goat-composer-editor:compileDebugUnitTestKotlin`, `:goat-mobile-review-diff-native:compileDebugKotlin`, `:goat-mobile-review-diff-native:compileDebugUnitTestKotlin`, `:goat-mobile-highlights-native:compileDebugKotlin`) -> BUILD SUCCESSFUL.
- `goat-review-diff` Robolectric unit test suite (`apps/mobile/modules/goat-review-diff/tests/android` on JDK 17) -> 22/22 tests PASSED (including `ReviewDiffAndroidParityTest` and `ReviewDiffContentInsetTest`).
- Android 15 (API 35) live emulator visual verification via Metro port 8084:
  - Thread Chat (keyboard closed): clean Kotlin syntax highlighting, Korean rendering, composer flush above gesture bar.
  - Thread Chat (keyboard open + multi-line typing): zero double bottom-inset gap, multi-line composer growth, active Send button, smooth dismissal.
  - Diff Viewer (`Review changes`): native diff canvas with syntax highlighting, word-level diff spans, sticky file headers, checkboxes.
  - File/Source Viewer (`GoatComposerEditorView.kt`): flush top inset under opaque AppBar, syntax highlighting, `File actions` -> `Select text` opens non-blocking Android WebView selection.
- iOS Simulator boot verification via Metro port 8084: booted past splash screen into live Hermes UI with 0 JS runtime errors.
- Independent review Round 1 (`codex` / `gpt-6.1-terra`, `xhigh`) on `f3443537060` -> `REQUEST_CHANGES`:
  - Fixed P1 (`GoatComposerEditorView.kt`): user-driven selection changes (`selectionListener`) and text mutations (`afterTextChanged`) now discard stale `deferredSelection` before flushing chip spans; native echoes no longer store `deferredSelection`; added `resolveDeferredSelectionToApply` unit tests in `ComposerImeTest.kt`.
  - Fixed P2 (`GoatComposerEditorView.kt`): hooked `finishComposingText()` in `SelectionAwareEditText.onCreateInputConnection` to flush deferred chip/selection updates when IME finishes composition without changing text or selection; added unit test in `ComposerImeTest.kt`.
  - Fixed P2 (`GoatReviewDiffView.kt`): wired `paddingTop` (`contentInsetTop`) through `onDraw`, `maxVerticalOffset`, `rowHitAt`, `stickyFileHeader`, and `emitVisibleRange`; added `ReviewDiffContentInsetTest.kt` (verified passing in 22/22 Robolectric suite).
  - Deferred P2 (fix-forward): Android pull-to-refresh gesture for `GoatReviewDiffView` (tracked as follow-up; `refreshEnabled`/`refreshing`/`onPullToRefresh` props remain declared for caller compatibility without crashing).
- Independent review Round 2 (`continueFrom` same `codex` / `gpt-6.1-terra`, `xhigh`) on exact code head `9cac47a4319` -> **APPROVE** (0 P0/P1 blockers; verified all Round 1 P1 + two P2 fixes, clean `git diff --check`, 18 owned files).
- `NOT RUN:` `:goat-composer-editor:testDebugUnitTest` (requires JDK 21 toolchain configured in `build.gradle`; host only has JDK 17 and JDK 26, and toolchain installation is owner-only per `AGENTS.md`). `:app:assembleDebug` (requires generated `apps/mobile/modules/goat-pen/android/libs/goatpen.aar`; JS/TS verified live against installed Android dev client via Metro port 8084, Kotlin verified via `:compileDebugKotlin` + `goat-review-diff` Robolectric suite).

## Open Gaps (P2 Fix-Forward)

- Android pull-to-refresh gesture for `GoatReviewDiffView` (props/events declared for caller parity; native pull gesture tracked as fix-forward).
- Sticky header push-off hit rect above `paddingTop` when `contentInsetTop > 0` (`GoatReviewDiffView.kt:1034-1042`, `1056`, `1066`; current Android callers pass `contentInsetTop = 0`).
- Running `:goat-composer-editor:testDebugUnitTest` on CI / a JDK 21 runner to execute `ComposerImeTest.kt` in Robolectric (compiled cleanly via `:goat-composer-editor:compileDebugUnitTestKotlin`).
