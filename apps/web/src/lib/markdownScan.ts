// Character tests and escaping shared by the linear-time markdown scanners and codecs (composer, files, memory, speech).

/** A JavaScript line terminator: LF, CR, U+2028 or U+2029. */
export function isLineTerminator(ch: string): boolean {
  return ch === "\n" || ch === "\r" || ch === "\u2028" || ch === "\u2029";
}

/** An ASCII letter (a-z or A-Z). */
export function isAsciiLetter(ch: string): boolean {
  return (ch >= "a" && ch <= "z") || (ch >= "A" && ch <= "Z");
}

/** A search hit (indexOf result) that lies before end. */
export function hasBefore(found: number, end: number): boolean {
  return found !== -1 && found < end;
}

/** Escapes &, <, > and " for HTML text and attribute values. */
export function escapeHtml(raw: string): string {
  return raw
    .replaceAll("&", "&amp;")
    .replaceAll("<", "&lt;")
    .replaceAll(">", "&gt;")
    .replaceAll('"', "&quot;");
}
