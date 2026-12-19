import {
  JS_WHITESPACE,
  type LinearScanMeter,
  NextCharIndex,
  trimEndChars,
  trimStartChars,
} from "./linearText.ts";

/** /\[([^\]]*)\]\([^)]*\)/g with a label replacement, using constant-time delimiter lookups. */
export function replaceRemoteReportLinks(
  text: string,
  replacement: (label: string) => string,
  meter?: LinearScanMeter,
): string {
  const openings = new NextCharIndex(text, meter);
  const labels = new NextCharIndex(text, meter);
  const destinations = new NextCharIndex(text, meter);
  const parts: string[] = [];
  let consumed = 0;
  let from = 0;
  while (from < text.length) {
    const index = openings.next("[", from);
    if (index < 0) break;
    const labelEnd = labels.next("]", index + 1);
    if (labelEnd < 0) break;
    if (text.charAt(labelEnd + 1) !== "(") {
      from = index + 1;
      continue;
    }
    const end = destinations.next(")", labelEnd + 2);
    if (end < 0) break;
    parts.push(text.slice(consumed, index), replacement(text.slice(index + 1, labelEnd)));
    consumed = end + 1;
    from = consumed;
  }
  if (consumed === 0) return text;
  parts.push(text.slice(consumed));
  return parts.join("");
}

/** /^\n+|\s+$/g: only newlines lead, while JavaScript whitespace trails. */
export function trimRemoteReportBody(text: string, meter?: LinearScanMeter): string {
  return trimEndChars(trimStartChars(text, "\n", meter), JS_WHITESPACE, meter);
}
