import {
  isJsWhitespace,
  leadingRunEnd,
  trailingRunStart,
  type LinearScanMeter,
} from "@goat2/client/linear-text";

/** Linear replacement for /^(\s*)([\s\S]*?)(\s*)$/ in the inline marker wrapper. */
export function wrapInlineMarker(content: string, marker: string, meter?: LinearScanMeter): string {
  const leadingEnd = leadingRunEnd(content, isJsWhitespace, 0, meter);
  if (leadingEnd === content.length) return content;
  const trailingStart = trailingRunStart(content, isJsWhitespace, meter);
  const core = content.slice(leadingEnd, trailingStart);
  return `${content.slice(0, leadingEnd)}${marker}${core}${marker}${content.slice(trailingStart)}`;
}

/** Linear replacement for global /[ \t]+(?=\n)/g. Every character is visited once. */
export function removeHorizontalSpaceBeforeNewlines(text: string, meter?: LinearScanMeter): string {
  let cursor = 0;
  let i = 0;
  const output: string[] = [];
  while (i < text.length) {
    if (meter) meter.steps += 1;
    const ch = text.charAt(i);
    if (ch !== " " && ch !== "\t") {
      i += 1;
      continue;
    }
    const runStart = i;
    i += 1;
    while (i < text.length) {
      if (meter) meter.steps += 1;
      const next = text.charAt(i);
      if (next !== " " && next !== "\t") break;
      i += 1;
    }
    if (text.charAt(i) === "\n") {
      output.push(text.slice(cursor, runStart));
      cursor = i;
    }
  }
  return cursor === 0 ? text : output.join("") + text.slice(cursor);
}

/** Length of text.replace(/ +$/, ""), using one backward pass. */
export function lengthAfterTrimmingTrailingSpaces(text: string, meter?: LinearScanMeter): number {
  return trailingRunStart(text, " ", meter);
}
