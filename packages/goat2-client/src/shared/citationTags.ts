// Code-aware, linear-time stripper for internal Aside / Anthropic inline XML citation tags
// (`<citation ...>`, `<cite ...>`, `<antml:citation ...>`, `<antml:cite ...>`) in assistant text
// and persisted excerpts. Preserves fenced code blocks (``` / ~~~), inline code spans (`...`),
// backslash-escaped `\<...`, ordinary `<` comparisons/HTML/autolinks, and unclosed/malformed tags.

const CITATION_TAG_NAMES = new Set(["citation", "cite", "antml:citation", "antml:cite"]);
const MAX_TAG_LENGTH = 4096;

const isInlineSpace = (c: number) => c === 0x20 || c === 0x09;
const isTagNameChar = (c: number) =>
  (c >= 0x41 && c <= 0x5a) || (c >= 0x61 && c <= 0x7a) || (c >= 0x30 && c <= 0x39) || c === 0x3a || c === 0x2d || c === 0x5f;

function matchCitationTagEnd(text: string, at: number): number {
  const len = text.length;
  if (at >= len || text.charCodeAt(at) !== 0x3c) return -1;
  const limit = Math.min(len, at + MAX_TAG_LENGTH);
  let i = at + 1;
  if (i >= limit) return -1;

  const closing = text.charCodeAt(i) === 0x2f;
  if (closing) i += 1;

  const nameStart = i;
  while (i < limit && isTagNameChar(text.charCodeAt(i))) i += 1;
  if (i === nameStart || !CITATION_TAG_NAMES.has(text.slice(nameStart, i).toLowerCase())) return -1;

  if (closing) {
    while (i < limit && isInlineSpace(text.charCodeAt(i))) i += 1;
    return i < limit && text.charCodeAt(i) === 0x3e ? i + 1 : -1;
  }

  if (i >= limit) return -1;
  const boundary = text.charCodeAt(i);
  if (boundary === 0x3e) return i + 1;
  if (boundary === 0x2f) return i + 1 < limit && text.charCodeAt(i + 1) === 0x3e ? i + 2 : -1;
  if (!isInlineSpace(boundary)) return -1;

  let quote = 0;
  for (; i < limit; i += 1) {
    const ch = text.charCodeAt(i);
    if (ch === 0x0a || ch === 0x0d) return -1;
    if (quote !== 0) {
      if (ch === quote) quote = 0;
    } else if (ch === 0x22 || ch === 0x27) {
      quote = ch;
    } else if (ch === 0x3c) {
      return -1;
    } else if (ch === 0x3e) {
      return i + 1;
    } else if (ch === 0x2f) {
      return i + 1 < limit && text.charCodeAt(i + 1) === 0x3e ? i + 2 : -1;
    }
  }
  return -1;
}

function runLength(text: string, from: number, ch: number): number {
  let i = from;
  while (i < text.length && text.charCodeAt(i) === ch) i += 1;
  return i - from;
}

/**
 * Indexes the current paragraph up to the next blank line (or EOF), recording the last index of
 * each backtick run length so unmatched backtick runs skip in O(1) (strictly linear overall).
 */
function indexParagraphBackticks(
  text: string,
  from: number,
): { readonly end: number; readonly lastRuns: Map<number, number> } {
  const len = text.length;
  const lastRuns = new Map<number, number>();
  let i = from;
  let sawNewline = false;
  while (i < len) {
    const ch = text.charCodeAt(i);
    if (ch === 0x60 /* '`' */) {
      const run = runLength(text, i, 0x60);
      lastRuns.set(run, i);
      i += run;
      sawNewline = false;
      continue;
    }
    if (ch === 0x0a /* '\n' */) {
      if (sawNewline) return { end: i, lastRuns };
      sawNewline = true;
      i += 1;
      continue;
    }
    if (ch !== 0x0d && ch !== 0x20 && ch !== 0x09) {
      sawNewline = false;
    }
    i += 1;
  }
  return { end: len, lastRuns };
}

function findBacktickClose(text: string, from: number, end: number, ticks: number): number {
  let i = from;
  while (i < end) {
    if (text.charCodeAt(i) === 0x60 /* '`' */) {
      const run = runLength(text, i, 0x60);
      if (run === ticks) return i + run;
      i += run;
    } else {
      i += 1;
    }
  }
  return -1;
}

function hasBackslashEscapeBefore(text: string, at: number): boolean {
  let slashes = 0;
  let i = at - 1;
  while (i >= 0 && text.charCodeAt(i) === 0x5c /* '\\' */) {
    slashes += 1;
    i -= 1;
  }
  return (slashes & 1) === 1;
}

/**
 * Unwraps `<citation ...>inner</citation>` (plus `<cite>`, `<antml:cite>`, `<antml:citation>`)
 * to `inner` and removes self-closing variants outside Markdown fenced and inline code.
 *
 * Returns the original string reference unchanged when no citation tags are removed.
 */
export function stripCitationTags(text: string): string {
  if (!text.includes("<")) return text;

  const len = text.length;
  let parts: string[] | null = null;
  let copied = 0;
  let i = 0;
  let atLineStart = true;
  let lineIndent = 0;
  let fenceChar = 0;
  let fenceLen = 0;
  let paraCache: { readonly end: number; readonly lastRuns: Map<number, number> } | null = null;

  while (i < len) {
    const ch = text.charCodeAt(i);

    if (fenceChar !== 0) {
      if (atLineStart) {
        if (ch === 0x20 && lineIndent < 3) {
          lineIndent += 1;
          i += 1;
          continue;
        }
        if (ch === fenceChar) {
          const run = runLength(text, i, fenceChar);
          if (run >= fenceLen) {
            let tail = i + run;
            while (tail < len && (text.charCodeAt(tail) === 0x20 || text.charCodeAt(tail) === 0x09)) {
              tail += 1;
            }
            if (tail === len || text.charCodeAt(tail) === 0x0a || text.charCodeAt(tail) === 0x0d) {
              fenceChar = 0;
              fenceLen = 0;
              i = tail;
              if (i < len && text.charCodeAt(i) === 0x0d) i += 1;
              if (i < len && text.charCodeAt(i) === 0x0a) i += 1;
              atLineStart = true;
              lineIndent = 0;
              paraCache = null;
              continue;
            }
          }
        }
      }
      const nl = text.indexOf("\n", i);
      if (nl < 0) break;
      i = nl + 1;
      atLineStart = true;
      lineIndent = 0;
      continue;
    }

    if (atLineStart) {
      if (ch === 0x20 && lineIndent < 3) {
        lineIndent += 1;
        i += 1;
        continue;
      }
      if (ch === 0x60 /* '`' */ || ch === 0x7e /* '~' */) {
        const run = runLength(text, i, ch);
        if (run >= 3) {
          const nl = text.indexOf("\n", i + run);
          const infoEnd = nl < 0 ? len : nl;
          // Backtick fence info strings cannot contain backticks (CommonMark §4.5).
          const infoHasBacktick = ch === 0x60 && text.slice(i + run, infoEnd).includes("`");
          if (!infoHasBacktick) {
            fenceChar = ch;
            fenceLen = run;
            paraCache = null;
            if (nl < 0) break;
            i = nl + 1;
            atLineStart = true;
            lineIndent = 0;
            continue;
          }
        }
      }
      atLineStart = false;
    }

    if (ch === 0x0a /* '\n' */) {
      atLineStart = true;
      lineIndent = 0;
      i += 1;
      continue;
    }

    if (ch === 0x60 /* '`' */) {
      if (hasBackslashEscapeBefore(text, i)) {
        i += 1;
        continue;
      }
      const run = runLength(text, i, 0x60);
      if (paraCache === null || i >= paraCache.end) {
        paraCache = indexParagraphBackticks(text, i);
      }
      if ((paraCache.lastRuns.get(run) ?? -1) > i) {
        const close = findBacktickClose(text, i + run, paraCache.end, run);
        if (close > 0) {
          i = close;
          continue;
        }
      }
      i += run;
      continue;
    }

    if (ch === 0x3c /* '<' */ && (text.charCodeAt(i + 1) === 0x2f || !hasBackslashEscapeBefore(text, i))) {
      const tagEnd = matchCitationTagEnd(text, i);
      if (tagEnd > 0) {
        if (parts === null) parts = [];
        if (i > copied) parts.push(text.slice(copied, i));
        copied = tagEnd;
        i = tagEnd;
        continue;
      }
    }

    i += 1;
  }

  if (parts === null) return text;
  if (copied < len) parts.push(text.slice(copied));
  return parts.join("");
}
