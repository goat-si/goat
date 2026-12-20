import { NextCharIndex, type LinearScanMeter } from "@goat2/client/linear-text";

// Replaces the image and link regexes without restarting a suffix search at every opening bracket.
// The next closing delimiter is precomputed once, and the two passes retain the original replacement order.
function replaceLinks(markdown: string, image: boolean, meter?: LinearScanMeter): string {
  const nextBracket = new NextCharIndex(markdown, meter);
  const nextParenthesis = new NextCharIndex(markdown, meter);
  const parts: string[] = [];
  let copiedThrough = 0;
  let index = 0;
  while (index < markdown.length) {
    if (meter) meter.steps += 1;
    const openingLength = image ? 2 : 1;
    if (
      markdown.charAt(index) === (image ? "!" : "[") &&
      (!image || markdown.charAt(index + 1) === "[")
    ) {
      const labelStart = index + openingLength;
      const labelEnd = nextBracket.next("]", labelStart);
      if (labelEnd >= (image ? labelStart : labelStart + 1) && markdown.charAt(labelEnd + 1) === "(") {
        const targetEnd = nextParenthesis.next(")", labelEnd + 2);
        if (targetEnd >= 0) {
          parts.push(markdown.slice(copiedThrough, index), markdown.slice(labelStart, labelEnd));
          index = targetEnd + 1;
          copiedThrough = index;
          continue;
        }
      }
    }
    index += 1;
  }
  if (copiedThrough === 0) return markdown;
  parts.push(markdown.slice(copiedThrough));
  return parts.join("");
}

/** Equivalent to the original image replacement followed by the link replacement. */
export function stripConversationLinkTargets(markdown: string, meter?: LinearScanMeter): string {
  return replaceLinks(replaceLinks(markdown, true, meter), false, meter);
}
