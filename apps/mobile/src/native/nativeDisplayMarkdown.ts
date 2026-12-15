import { findSafeSettledPrefixEnd } from "../lib/markdownDocument";
import { nativeDollarTextMarkdown, nativeMathMarkdown } from "./nativeMathMarkdown";

type SettledDisplay = { readonly math: boolean; readonly source: string; readonly output: string };

const SETTLED_CAPACITY = 4;
const settled: SettledDisplay[] = [];

/**
 * The copy MD4C draws: with math on, typeset formulas; with math off, every dollar as text. Both
 * passes start over at a blank line outside code, so a streamed reply transforms only what follows
 * its settled prefix (the boundaries the native stream cache treats as safe). A copy that keeps its
 * own repaired source (notes) gets formulas only, as the caller verifies taps against that source.
 */
export function nativeDisplayMarkdown(
  markdown: string,
  mathRenderingEnabled: boolean,
  preserveMarkdownSource = false,
): string {
  if (!/\$|\\[()[\]]/.test(markdown)) return markdown;
  if (preserveMarkdownSource) {
    return mathRenderingEnabled ? nativeMathMarkdown(markdown, false) : markdown;
  }
  const transform = mathRenderingEnabled ? nativeMathMarkdown : nativeDollarTextMarkdown;
  const index = settled.findIndex(
    (entry) => entry.math === mathRenderingEnabled && markdown.startsWith(entry.source),
  );
  let entry = index < 0 ? undefined : settled.splice(index, 1)[0];
  const from = entry?.source.length ?? 0;
  const end = findSafeSettledPrefixEnd(markdown, from);
  // A reference definition (or another whole-document construct) can change any earlier block.
  if (end < from) return transform(markdown);
  if (end > from) {
    entry = {
      math: mathRenderingEnabled,
      source: markdown.slice(0, end),
      output: (entry?.output ?? "") + transform(markdown.slice(from, end)),
    };
  }
  if (!entry) return transform(markdown);
  settled.push(entry);
  if (settled.length > SETTLED_CAPACITY) settled.shift();
  return entry.output + transform(markdown.slice(entry.source.length));
}
