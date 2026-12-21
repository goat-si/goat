import { isJsWhitespace, trailingRunStart, type LinearScanMeter } from "./linearText.ts";

/** Replaces `/\s+(?:complete|completed)\s*$/i` with two bounded backward scans. */
export function stripGoatMcpCompletionSuffix(value: string, meter?: LinearScanMeter): string {
  const end = trailingRunStart(value, isJsWhitespace, meter);
  const word = ["completed", "complete"].find(
    (candidate) => value.slice(end - candidate.length, end).toLowerCase() === candidate,
  );
  if (word === undefined) return value;
  const wordStart = end - word.length;
  let whitespaceStart = wordStart;
  while (whitespaceStart > 0) {
    if (meter) meter.steps += 1;
    if (!isJsWhitespace(value.charAt(whitespaceStart - 1))) break;
    whitespaceStart -= 1;
  }
  return whitespaceStart === wordStart ? value : value.slice(0, whitespaceStart);
}

/** A tool label without a completion suffix, and the MCP name inside Antigravity's "Run mcp_<server>_<tool>". */
export function normalizeGoatMcpToolLabel(value: string): string {
  const label = stripGoatMcpCompletionSuffix(value).trim();
  // Antigravity also asks "Run ...?" to approve a call.
  return /^(?:Run|Running|Ran) (?<name>mcp_\S+?)\??$/.exec(label)?.groups?.name ?? label;
}
