const COMPACT_EDITOR_SLOT_INSET = 4;
/** Match the expanded composer's horizontal pill inset when no leading/trailing button sits next to the editor. */
const COMPACT_EDITOR_EDGE_INSET = 14;
/**
 * Room the native editors keep beside the text on each side for the caret (iOS
 * `ComposerTextView.caretGutter` 2 pt, Android `composerCaretGutterPx` ceil(2 dp) px, up to 2.7 dp at
 * low densities), plus room for pixel snapping and Android's truncated line width.
 */
const COMPACT_EDITOR_TEXT_SIDE_ROOM = 4;

/**
 * Places the floating editor over its slot. Layout x is measured from the left,
 * but React Native swaps left and right styles in RTL, so the insets trade places.
 */
export function compactEditorInsets(input: {
  readonly slotX: number;
  readonly slotWidth: number;
  readonly rowWidth: number;
  readonly isRTL: boolean;
}): { left: number; right: number } {
  "worklet";
  const fromLeft = Math.max(COMPACT_EDITOR_EDGE_INSET, input.slotX + COMPACT_EDITOR_SLOT_INSET);
  const fromRight = Math.max(
    COMPACT_EDITOR_EDGE_INSET,
    input.rowWidth - input.slotX - input.slotWidth + COMPACT_EDITOR_SLOT_INSET,
  );
  return input.isRTL ? { left: fromRight, right: fromLeft } : { left: fromLeft, right: fromRight };
}

/**
 * The width at which the compact editor wraps its text, or null before the row and slot are
 * measured. A slot too narrow for any text gives 0, so every line overflows it.
 * A single line wider than this has wrapped in the compact slot. Measuring against anything wider
 * lets a line that wrapped in the slot read as fitting once the editor widens, so the composer
 * collapses, wraps again and rises again for as long as the line stays that wide.
 */
export function compactEditorWrapWidth(input: {
  readonly slotX: number;
  readonly slotWidth: number;
  readonly rowWidth: number;
}): number | null {
  if (input.slotWidth <= 0 || input.rowWidth <= 0) return null;
  const { left, right } = compactEditorInsets({ ...input, isRTL: false });
  return Math.max(0, input.rowWidth - left - right - 2 * COMPACT_EDITOR_TEXT_SIDE_ROOM);
}
