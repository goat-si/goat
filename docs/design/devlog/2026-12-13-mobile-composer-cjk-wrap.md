# 2026-12-13 Mobile composer: CJK line wrap and growth

Owner report (iOS TestFlight 20261213.3, Korean keyboard): Hangul typed in the thread composer reaches the right
border of line 2 and the caret sits on the edge instead of the text flowing to a new line.

## Causes

- iOS `GoatComposerEditorView` had zero side insets and zero line-fragment padding, so the wrap width equalled the
  view width. Hangul, kana and Han glyphs are one em wide, so a line often ends flush with the border and the caret is
  drawn at `x = width`, on the clipped edge (the Swift harness measured the caret at 169.5-170.5 in a 169.75 wide box).
- `useCompactComposerEditor` grew the expanded editor and pill two frames late and then over 180 ms. The iOS editor
  does not scroll below four lines, so the wrapped line and its caret sat under the clipped bottom edge while typing.
- Line breaking relied on system defaults. iOS Hangul word priority / push-out and Android high-quality or phrase
  breaking move whole words or earlier lines while a syllable is composed.
- Android `EditText` had zero side padding, so its cursor at the end of a full line drew on the clipped border.

Height reports during a composition were already correct on both platforms (iOS `textViewDidChange` fires for
marked text, Android `afterTextChanged` for composing spans); the new tests pin that.

## Fix

- iOS: 2 pt caret gutter on both sides of the text container; paragraph style wraps by character
  (`lineBreakStrategy = []`, `.byWordWrapping`). Nothing writes `text`/`attributedText` during marked text.
- Android: 2 dp side padding; `BREAK_STRATEGY_SIMPLE`, no hyphenation, `LINE_BREAK_WORD_STYLE_NONE` on API 33+.
- JS: in the expanded (wide) composer a taller height applies on the next frame without easing; shrinking still eases.

## Verification

- `apps/mobile/modules/goat-composer-editor/tests/run-ios.sh`: 15/15, including the new full-Hangul-line caret
  case (red before the fix), wrapping marked-text growth with JS echoes, and syllable wrapping.
- Vitest unit: `useCompactComposerEditor*`, `GoatBotComposer`, `GoatComposerEditor.ios`,
  `reactCompilerCoverage`, `i18n/catalogs`: 2006/2006. The instant-growth case failed before the hook change.
- `pnpm --filter @goat/mobile typecheck`, oxlint on changed TS files: pass.
- NOT RUN: `:goat-composer-editor:testDebugUnitTest` (new `ComposerImeTest` cases). The build Mac has no JDK 21
  toolchain or Gradle cache, and toolchain installs are owner-only.

