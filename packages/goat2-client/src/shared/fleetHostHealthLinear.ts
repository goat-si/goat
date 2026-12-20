import type { LinearScanMeter } from "./linearText.ts";

const PREFIX = "did not answer ";
const WITHIN = " within ";

function visit(meter: LinearScanMeter | undefined, count: number): void {
  if (meter) meter.steps += Math.max(0, count);
}

/** /did not answer .* within \d+s\.?$/u, using one suffix parse and a bounded set of backward searches. */
export function hasHostAnswerTimeout(text: string, meter?: LinearScanMeter): boolean {
  let suffixEnd = text.length;
  if (text.charAt(suffixEnd - 1) === ".") suffixEnd -= 1;
  if (text.charAt(suffixEnd - 1) !== "s") return false;
  const digitsEnd = suffixEnd - 1;
  let digitsStart = digitsEnd;
  while (digitsStart > 0) {
    visit(meter, 1);
    const ch = text.charAt(digitsStart - 1);
    if (ch < "0" || ch > "9") break;
    digitsStart -= 1;
  }
  if (digitsStart === digitsEnd) return false;
  const withinStart = digitsStart - WITHIN.length;
  if (withinStart < 0 || !text.startsWith(WITHIN, withinStart)) return false;
  const prefixIndex = text.lastIndexOf(PREFIX, withinStart - PREFIX.length);
  visit(meter, withinStart - Math.max(0, prefixIndex));
  if (prefixIndex < 0 || prefixIndex + PREFIX.length > withinStart) return false;
  let lastLineBreak = -1;
  for (const lineBreak of ["\n", "\r", "\u2028", "\u2029"]) {
    const found = text.lastIndexOf(lineBreak, withinStart - 1);
    visit(meter, withinStart - Math.max(0, found));
    lastLineBreak = Math.max(lastLineBreak, found);
  }
  return prefixIndex > lastLineBreak;
}
