import { isJsWhitespace, trailingRunStart, type LinearScanMeter } from "@goat2/client/linear-text";

function execMatch(text: string, index: number, input: string): RegExpExecArray {
  return Object.assign([text], { index, input, groups: undefined }) as RegExpExecArray;
}

function asciiLetter(ch: string): boolean {
  const code = ch.charCodeAt(0);
  return (code >= 65 && code <= 90) || (code >= 97 && code <= 122);
}

/**
 * Replaces HTML_TAG. A backward pass computes each tag suffix and comment closer, so a failed
 * outer tag cannot make every nested '<' rescan the same suffix.
 */
export function htmlTagMatches(content: string, meter?: LinearScanMeter): RegExpExecArray[] {
  if (!content.includes("<")) return [];
  const tagEnd = new Int32Array(content.length + 1);
  const commentClose = new Int32Array(content.length + 1);
  tagEnd[content.length] = -1;
  commentClose[content.length] = -1;
  let nextDoubleQuote = -1;
  let nextSingleQuote = -1;
  let nextCommentClose = -1;
  for (let index = content.length - 1; index >= 0; index -= 1) {
    if (meter) meter.steps += 1;
    const ch = content.charAt(index);
    if (content.startsWith("-->", index)) nextCommentClose = index;
    commentClose[index] = nextCommentClose;
    if (ch === ">") tagEnd[index] = index + 1;
    else if (ch === '"') {
      tagEnd[index] = nextDoubleQuote >= 0 ? (tagEnd[nextDoubleQuote + 1] ?? -1) : -1;
      nextDoubleQuote = index;
    } else if (ch === "'") {
      tagEnd[index] = nextSingleQuote >= 0 ? (tagEnd[nextSingleQuote + 1] ?? -1) : -1;
      nextSingleQuote = index;
    } else tagEnd[index] = tagEnd[index + 1] ?? -1;
  }

  const matches: RegExpExecArray[] = [];
  let index = 0;
  while (index < content.length) {
    if (meter) meter.steps += 1;
    if (content.charAt(index) !== "<") {
      index += 1;
      continue;
    }
    if (content.startsWith("<!--", index)) {
      const close = commentClose[index + 4] ?? -1;
      if (close >= 0) {
        const end = close + 3;
        matches.push(execMatch(content.slice(index, end), index, content));
        index = end;
        continue;
      }
    }
    let name = index + 1;
    if (content.charAt(name) === "/") name += 1;
    if (asciiLetter(content.charAt(name))) {
      const end = tagEnd[name + 1] ?? -1;
      if (end >= 0) {
        matches.push(execMatch(content.slice(index, end), index, content));
        index = end;
        continue;
      }
    }
    index += 1;
  }
  return matches;
}

function attributeName(ch: string): boolean {
  const code = ch.charCodeAt(0);
  return (
    (code >= 48 && code <= 57) ||
    (code >= 65 && code <= 90) ||
    (code >= 97 && code <= 122) ||
    ch === "_" || ch === ":" || ch === "-"
  );
}

function whitespaceEnd(text: string, from: number, meter?: LinearScanMeter): number {
  let end = from;
  while (isJsWhitespace(text.charAt(end))) {
    if (meter) meter.steps += 1;
    end += 1;
  }
  return end;
}

/** Returns the raw captured value from the first matching attribute, or null when there is none. */
export function htmlAttributeValue(tag: string, name: string, meter?: LinearScanMeter): string | null {
  let index = 0;
  while (index < tag.length) {
    if (meter) meter.steps += 1;
    if (!attributeName(tag.charAt(index))) {
      index += 1;
      continue;
    }
    const nameStart = index;
    while (attributeName(tag.charAt(index))) {
      if (meter) meter.steps += 1;
      index += 1;
    }
    const nameEnd = index;
    let cursor = whitespaceEnd(tag, index, meter);
    if (tag.charAt(cursor) !== "=") continue;
    cursor = whitespaceEnd(tag, cursor + 1, meter);
    const quote = tag.charAt(cursor);
    let value = "";
    let end = cursor;
    if (quote === '"' || quote === "'") {
      let close = cursor + 1;
      while (close < tag.length && tag.charAt(close) !== quote) {
        if (meter) meter.steps += 1;
        close += 1;
      }
      if (close < tag.length) {
        value = tag.slice(cursor + 1, close);
        end = close + 1;
      }
    }
    if (end === cursor) {
      while (end < tag.length && !isJsWhitespace(tag.charAt(end)) && tag.charAt(end) !== ">") {
        if (meter) meter.steps += 1;
        end += 1;
      }
      if (end === cursor) continue;
      value = tag.slice(cursor, end);
    }
    if (tag.slice(nameStart, nameEnd).toLowerCase() === name) return value;
    index = end;
  }
  return null;
}

interface TickRun {
  readonly start: number;
  readonly end: number;
}

function tickRuns(text: string, meter?: LinearScanMeter): TickRun[] {
  const runs: TickRun[] = [];
  let index = 0;
  while (index < text.length) {
    if (meter) meter.steps += 1;
    if (text.charAt(index) !== "`") {
      index += 1;
      continue;
    }
    const start = index;
    while (text.charAt(index) === "`") {
      if (meter) meter.steps += 1;
      index += 1;
    }
    runs.push({ start, end: index });
  }
  return runs;
}

/** Replaces the code-span/bracket regex and then the trailing-backslash parity replacement. */
export function escapeMarkdownLinkLabel(text: string, meter?: LinearScanMeter): string {
  const runs = tickRuns(text, meter);
  const suffixMaximum = new Int32Array(runs.length);
  const suffixFirstMaximum = new Int32Array(runs.length);
  let maximum = 0;
  let firstMaximum = -1;
  for (let index = runs.length - 1; index >= 0; index -= 1) {
    suffixMaximum[index] = maximum;
    suffixFirstMaximum[index] = firstMaximum;
    const length = (runs[index]?.end ?? 0) - (runs[index]?.start ?? 0);
    if (length >= maximum) {
      maximum = length;
      firstMaximum = index;
    }
  }
  const parts: string[] = [];
  const appendPlain = (start: number, end: number) => {
    let copied = start;
    let index = start;
    while (index < end) {
      if (meter) meter.steps += 1;
      if (text.charAt(index) !== "[" && text.charAt(index) !== "]") {
        index += 1;
        continue;
      }
      let slashes = index;
      while (slashes > start && text.charAt(slashes - 1) === "\\") slashes -= 1;
      parts.push(text.slice(copied, slashes), text.slice(slashes, index));
      if ((index - slashes) % 2 === 0) parts.push("\\");
      parts.push(text.charAt(index));
      copied = index + 1;
      index += 1;
    }
    parts.push(text.slice(copied, end));
  };

  let cursor = 0;
  let runIndex = 0;
  while (cursor < text.length) {
    while (runIndex < runs.length && (runs[runIndex]?.end ?? 0) <= cursor) runIndex += 1;
    const run = runs[runIndex];
    if (!run) {
      appendPlain(cursor, text.length);
      cursor = text.length;
      break;
    }
    const opening = Math.max(cursor, run.start);
    const width = run.end - opening;
    let end = opening;
    let closeIndex = runIndex;
    const half = Math.floor(width / 2);
    const laterMaximum = suffixMaximum[runIndex] ?? 0;
    if (laterMaximum > half) {
      const closeWidth = Math.min(width, laterMaximum);
      if (closeWidth === laterMaximum && laterMaximum < width) {
        closeIndex = suffixFirstMaximum[runIndex] ?? runIndex + 1;
      } else {
        closeIndex = runIndex + 1;
        while (closeIndex < runs.length) {
          const candidate = runs[closeIndex];
          if (candidate && candidate.end - candidate.start >= closeWidth) break;
          closeIndex += 1;
        }
      }
      end = (runs[closeIndex]?.start ?? opening) + closeWidth;
    } else if (width >= 2) {
      end = opening + 2 * half;
    } else {
      appendPlain(cursor, text.length);
      cursor = text.length;
      break;
    }
    appendPlain(cursor, opening);
    parts.push(text.slice(opening, end));
    cursor = end;
    runIndex = closeIndex;
  }
  if (text.length === 0) return "";
  const escaped = parts.join("");
  const slashes = trailingRunStart(escaped, "\\", meter);
  return (escaped.length - slashes) % 2 === 1 ? `${escaped}\\` : escaped;
}

/** Captures of the former table-continuation regex, read from source without slicing its suffix. */
export function tableContinuation(
  source: string,
  lineStart: number,
  meter?: LinearScanMeter,
): readonly [string, string, string, string] | null {
  let index = lineStart;
  while (source.charAt(index) === " " || source.charAt(index) === "\t" || source.charAt(index) === ">") {
    if (meter) meter.steps += 1;
    index += 1;
  }
  const headerEnd = index;
  while (index < source.length && source.charAt(index) !== "\r" && source.charAt(index) !== "\n") {
    if (meter) meter.steps += 1;
    index += 1;
  }
  if (index === source.length) return null;
  const bodyEnd = index;
  let endingLength = 1;
  if (source.charAt(index) === "\r" && source.charAt(index + 1) === "\n") endingLength = 2;
  const ending = source.slice(index, index + endingLength);
  index += endingLength;
  const markersStart = index;
  while (source.charAt(index) === " " || source.charAt(index) === "\t" || source.charAt(index) === ">") {
    if (meter) meter.steps += 1;
    index += 1;
  }
  return [
    source.slice(lineStart, headerEnd),
    source.slice(headerEnd, bodyEnd),
    ending,
    source.slice(markersStart, index),
  ];
}

/** The trailing gap formerly found by /[ \t]*(?:\\?(?:\r\n?|\n)[ \t]*)?$/. */
export function trailingImageGap(text: string, meter?: LinearScanMeter): string {
  const trailingSpace = trailingRunStart(text, " \t", meter);
  let newlineStart = trailingSpace;
  if (text.charAt(trailingSpace - 1) === "\n") {
    newlineStart = trailingSpace - 1;
    if (text.charAt(newlineStart - 1) === "\r") newlineStart -= 1;
  } else if (text.charAt(trailingSpace - 1) === "\r") newlineStart = trailingSpace - 1;
  else return text.slice(trailingSpace);
  let start = newlineStart;
  if (text.charAt(start - 1) === "\\") start -= 1;
  while (start > 0 && (text.charAt(start - 1) === " " || text.charAt(start - 1) === "\t")) {
    if (meter) meter.steps += 1;
    start -= 1;
  }
  return text.slice(start);
}
