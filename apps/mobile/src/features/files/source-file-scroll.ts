/** The part of a LegendList ref a line jump reads and drives. */
interface SourceLineList {
  getState(): {
    readonly data: { readonly length: number };
    positionAtIndex(index: number): number | undefined;
    sizeAtIndex(index: number): number | undefined;
  };
  scrollToIndex(params: { index: number; animated: boolean; viewPosition: number }): unknown;
}

const RETRY_DELAY_MS = 100;
const MAX_RETRIES = 5;

// LegendList places rows it has not measured at an estimated size, so a jump to a wrapped line
// lands near it and the rows above measure as they render. Re-aim until the target is measured
// and its position holds between two checks, or the budget runs out.
export function createSourceLineScroll() {
  let list: SourceLineList | null = null;
  let target: number | null = null;
  let aimedAt: number | undefined;
  let retries = 0;
  let cancelPending: (() => void) | null = null;

  const cancel = () => {
    cancelPending?.();
    cancelPending = null;
    target = null;
  };

  const attempt = () => {
    cancelPending = null;
    if (target === null || !list) return;
    const state = list.getState();
    if (target >= state.data.length) {
      target = null;
      return;
    }
    const position =
      state.sizeAtIndex(target) === undefined ? undefined : state.positionAtIndex(target);
    if (position !== undefined && position === aimedAt) {
      target = null;
      return;
    }
    aimedAt = position;
    void list.scrollToIndex({ index: target, animated: false, viewPosition: 0.3 });
    if (retries >= MAX_RETRIES) {
      target = null;
      return;
    }
    retries += 1;
    const timer = setTimeout(attempt, RETRY_DELAY_MS);
    cancelPending = () => clearTimeout(timer);
  };

  return {
    scrollToLine(nextList: SourceLineList | null, index: number) {
      cancel();
      list = nextList;
      if (!Number.isInteger(index) || index < 0) return;
      target = index;
      aimedAt = undefined;
      retries = 0;
      const frame = requestAnimationFrame(attempt);
      cancelPending = () => cancelAnimationFrame(frame);
    },
    cancel,
  };
}
// Monospace advance as a share of the font size (SF Mono and Android's monospace are about 0.6).
const MONO_ADVANCE_EM = 0.62;
const NON_ASCII = /[^\u0000-\u007f]/u;

function lineColumns(line: string): number {
  let columns = line.length;
  for (let tab = line.indexOf("\t"); tab !== -1; tab = line.indexOf("\t", tab + 1)) columns += 3;
  if (!NON_ASCII.test(line)) return columns;
  for (let index = 0; index < line.length; index += 1) {
    const code = line.charCodeAt(index);
    // Wide BMP characters take two columns; a surrogate pair already counts two code units.
    if (code >= 0x1100 && (code < 0xd800 || code > 0xdfff)) columns += 1;
  }
  return columns;
}

/**
 * Width of the unwrapped line list. LegendList positions rows absolutely, so the rows cannot
 * size the list inside its horizontal scroll view the way FlatList rows did; the longest
 * line sets it instead, never narrower than the viewport and never wider than `maxWidth`.
 */
export function sourceLineListWidth(input: {
  readonly lines: ReadonlyArray<string>;
  readonly fontSize: number;
  readonly gutterWidth: number;
  readonly viewportWidth: number;
  readonly maxWidth: number;
}): number {
  let columns = 0;
  for (const line of input.lines) columns = Math.max(columns, lineColumns(line));
  // Two spare columns keep the last glyph clear of the edge after rounding.
  const content = input.gutterWidth + Math.ceil((columns + 2) * input.fontSize * MONO_ADVANCE_EM);
  return Math.min(input.maxWidth, Math.max(input.viewportWidth, content));
}
