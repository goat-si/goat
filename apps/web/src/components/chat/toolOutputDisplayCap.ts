const DISPLAY_LIMIT_BYTES = 64 * 1024;
/** How far back a cut looks for the escape sequence it may have split; real sequences are far shorter. */
const ESCAPE_LOOKBACK = 4096;
const ESC = 0x1b;
const STRING_SEQUENCE_INTRODUCERS = "]PX_^";
const textEncoder = new TextEncoder();
const textDecoder = new TextDecoder();

/**
 * Keep the tail, as command output follows the most recent lines. The tail starts at a whole UTF-8 character and
 * after any escape sequence the cut split, so no partial sequence renders as text. Native encoding of a 2 MiB
 * output measured 0.1-1.8 ms, faster than counting bytes in JavaScript, so the total is still encoded per update.
 */
export function capToolOutput(input: string): { text: string; totalBytes: number; truncated: boolean } {
  if (input.length === 0) {
    return { text: input, totalBytes: 0, truncated: false };
  }
  const bytes = textEncoder.encode(input);
  if (bytes.length <= DISPLAY_LIMIT_BYTES) {
    return { text: input, totalBytes: bytes.length, truncated: false };
  }
  let start = bytes.length - DISPLAY_LIMIT_BYTES;
  for (const byte of bytes.subarray(start)) {
    if ((byte & 0xc0) !== 0x80) break;
    start++;
  }
  // Decoding from a character boundary yields as many UTF-16 units as the kept part of the input.
  const kept = textDecoder.decode(bytes.subarray(start)).length;
  const cut = afterSplitEscape(input, input.length - kept);
  return { text: input.slice(cut), totalBytes: bytes.length, truncated: true };
}

/** Moves the cut past the rest of an escape sequence that started before it. */
function afterSplitEscape(input: string, cut: number): number {
  for (let index = cut - 1; index >= Math.max(0, cut - ESCAPE_LOOKBACK); index--) {
    const code = input.charCodeAt(index);
    if (code === 0x0a) return cut;
    if (code !== ESC) continue;
    const end = escapeEnd(input, index);
    return end > cut ? end : cut;
  }
  return cut;
}

/** End of the escape sequence that starts at `index` (an ESC), or -1 when the input ends first. */
function escapeEnd(input: string, index: number): number {
  const next = input[index + 1];
  if (next === undefined) return -1;
  if (next === "\u001b") return index + 1;
  if (next === "[") {
    for (let cursor = index + 2; cursor < input.length; cursor++) {
      const code = input.charCodeAt(cursor);
      if (code === ESC) return cursor;
      if (code >= 0xd800 && code <= 0xdbff && (input.charCodeAt(cursor + 1) & 0xfc00) === 0xdc00) return cursor + 2;
      if ((code >= 0x40 && code <= 0x7e) || code === 0x18 || code === 0x1a || code >= 0x80) return cursor + 1;
    }
    return -1;
  }
  if (STRING_SEQUENCE_INTRODUCERS.includes(next)) {
    // BEL or ST ends a string sequence; a newline or another ESC also ends it, as the terminal parser does.
    for (let cursor = index + 2; cursor < input.length; cursor++) {
      const character = input[cursor];
      if (character === "\u0007" || character === "\u0018" || character === "\u001a") return cursor + 1;
      if (character === "\n") return cursor;
      if (character === "\u001b") return input[cursor + 1] === "\\" ? cursor + 2 : cursor;
    }
    return -1;
  }
  let cursor = index + 1;
  while (cursor < input.length && input.charCodeAt(cursor) >= 0x20 && input.charCodeAt(cursor) <= 0x2f) cursor++;
  return cursor < input.length ? cursor + 1 : -1;
}
