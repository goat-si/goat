import { hasTableDelimiterRow } from "@goat2/shared/markdownCjkEmphasis";
import { findSafeSettledPrefixEnd, tailStartsWithSafeNonContinuation } from "../lib/markdownDocument";
import { nativeMathMarkdown, nativeMathRepairs, nativeMathSettles } from "./nativeMathMarkdown";

type SettledDisplay = { readonly source: string; readonly output: string };

const SETTLED_CAPACITY = 4;
const settled: SettledDisplay[] = [];

/**
 * The copy MD4C draws. With math off it is the source. With math on the pass starts over at a block
 * boundary the native stream cache treats as safe, once the math scan has no code span or fence
 * open there, so a streamed reply transforms only what follows its settled prefix. A copy that
 * keeps its own repaired source (notes) gets formulas only, as the caller verifies taps against it.
 */
export function nativeDisplayMarkdown(
  markdown: string,
  mathRenderingEnabled: boolean,
  preserveMarkdownSource = false,
): string {
  if (!mathRenderingEnabled || !/\$|\\[()[\]]/.test(markdown)) return markdown;
  if (preserveMarkdownSource) return nativeMathMarkdown(markdown, false);
  // Some guards read the whole reply (an ambiguous indent or skipped opener turns the repair off,
  // a table delimiter row makes pipes cautious), so such a reply takes one whole pass. Without
  // one, no settled piece has one either.
  if (!nativeMathRepairs(markdown) || hasTableDelimiterRow(markdown)) return nativeMathMarkdown(markdown);
  // As in the native stream cache, a settled prefix holds only when the next line starts a new
  // block (a list continuation would reopen the last one).
  const index = settled.findIndex(
    (entry) =>
      markdown.startsWith(entry.source) &&
      tailStartsWithSafeNonContinuation(markdown, entry.source.length),
  );
  let entry = index < 0 ? undefined : settled.splice(index, 1)[0];
  const from = entry?.source.length ?? 0;
  const end = findSafeSettledPrefixEnd(markdown, from);
  // A reference definition (or another whole-document construct) can change any earlier block.
  if (end < from) return nativeMathMarkdown(markdown);
  // The math scan can carry an open code span across a blank line; settle only where it closed.
  const piece = markdown.slice(from, end);
  if (end > from && nativeMathSettles(piece)) {
    entry = {
      source: markdown.slice(0, end),
      output: (entry?.output ?? "") + nativeMathMarkdown(piece),
    };
  }
  if (!entry) return nativeMathMarkdown(markdown);
  settled.push(entry);
  if (settled.length > SETTLED_CAPACITY) settled.shift();
  return entry.output + nativeMathMarkdown(markdown.slice(entry.source.length));
}
