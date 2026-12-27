import { type LinearScanMeter, trailingRunStart } from "@goat2/client/linear-text";

/** /[ \t]*(?:\r\n|\r|\n)[ \t]*$/, with each edge scanned backward once. */
export function trimTrailingMarkdownLineBreak(text: string, meter?: LinearScanMeter): string {
  const breakEnd = trailingRunStart(text, " \t", meter);
  let breakStart = breakEnd;
  if (breakStart > 0 && text.charAt(breakStart - 1) === "\n") {
    breakStart -= 1;
    if (breakStart > 0 && text.charAt(breakStart - 1) === "\r") breakStart -= 1;
  } else if (breakStart > 0 && text.charAt(breakStart - 1) === "\r") {
    breakStart -= 1;
  } else {
    return text;
  }
  return text.slice(0, trailingRunStart(text.slice(0, breakStart), " \t", meter));
}
