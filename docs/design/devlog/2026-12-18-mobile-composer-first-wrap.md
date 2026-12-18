# 2026-12-18 Mobile composer: one-row to two-row switch under load

Owner report: on mobile the composer still does not switch cleanly from one line to two, most visibly while the
app is busy (a streaming turn, fast typing).

## Causes

- **Android collapse loop.** `useCompactComposerEditor` read a one-line draft as overflowing the compact slot when
  its width passed `slot width - 8`. Since #5896 both native editors keep 2 pt/dp beside the text for the caret, so
  the compact editor wraps 4 pt earlier (14 pt earlier when no button sits left of the slot and the editor keeps its
  14 pt edge). A line in that gap wrapped in the slot, expanded, widened, measured as fitting, collapsed and wrapped
  again, for as long as it stayed that wide. Android reports the line's real width (`getLineMax`), so this looped.
- **iOS reported the editor's width as the line's width.** `usedRect(for:)` spans the whole text container on
  current UIKit (a plain `UITextView` does the same), so every one-line draft measured exactly as wide as the
  editor. That hid the loop on iOS, and kept the expanded composer open until the draft was emptied.
- **iOS first wrap waited on the JS thread.** Expanding waited two JS animation frames before the rise, the pill's
  growth and the editor's growth started, then eased the editor's height. The iOS editor does not scroll below four
  lines, so the syllable that wrapped and its caret sat under the clipped edge until then. Those frames are what a
  busy JS thread delays. The wait is there so a narrowing editor can rewrap first; a rising editor keeps its
  compact width, so there is nothing to wait for.

## Fix

- `compactEditorWrapWidth` (`apps/mobile/src/features/threads/compactEditorInsets.ts`) derives the compact wrap
  width from the same geometry that places the editor, less 4 pt per side (the caret room, up to 2.7 dp on Android
  at low densities, plus pixel snapping and Android's truncated width). The hook compares the one-line width with
  it; before the row is measured it is unknown, and a slot with no room at all gives 0. Slack only expands a few
  points early; it cannot loop, because a line never measures narrower in a wider editor.
- iOS `GoatComposerEditorView` reports the laid-out glyph extent of its one line.
- A newline in the draft expands at once, without waiting for the size report.
- On iOS the rise, the pill's growth and the editor's growth start on the commit that expands. A taller editor
  applies at once while it rises, as it already did once wide; the pill still eases, so its clipped top edge passes
  over the first line, never the line being typed. Collapsing and shrinking still wait for the rewrap.

Behaviour change on iOS: deleting the draft back to a line that fits the compact slot returns to one row, as on
Android. Before, iOS stayed in two rows until the draft was empty.

## Verification

- `useCompactComposerEditor.wrap.test.tsx` (new, iOS) drives the hook through a model of the native editor with
  stalled frames, for both slot layouts and every line width from 8 pt below to 16 pt past the wrap point in
  0.25 pt steps. On `origin/goat2` 5 of its 7 cases failed (flip-flop at 188.25 and 228.25 pt, no newline
  expansion, first wrap not shown before two frames); the Android case in `useCompactComposerEditor.test.tsx`
  failed too. The interrupted-rise case passed before and after: a rise cut short by a newer one does not leave the
  composer narrow.
- `modules/goat-composer-editor/tests/run-ios.sh`: a one-glyph line reports its own width (failed before, 188 pt in
  a 192 pt editor); a line that wrapped in a 192 pt editor reports more than the JS wrap width once widened, checked
  for Hangul, Han and Latin glyphs. With JS's old threshold the same check fails (189 pt within 192 pt).
