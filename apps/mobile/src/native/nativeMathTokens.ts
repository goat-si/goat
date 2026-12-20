import { isJsWhitespace, type LinearScanMeter } from "@goat2/client/linear-text";

interface FenceToken {
  readonly end: number;
  readonly marker: string;
  readonly rest: string;
}

function lineStart(text: string, index: number): boolean {
  if (index === 0) return true;
  const previous = text.charAt(index - 1);
  if (previous === "\r") return text.charAt(index) !== "\n";
  return previous === "\n" || previous === "\u2028" || previous === "\u2029";
}

function lineTerminator(ch: string): boolean {
  return ch === "\n" || ch === "\r" || ch === "\u2028" || ch === "\u2029";
}

function asciiInsensitiveAt(text: string, from: number, word: string): number {
  for (let offset = 0; offset < word.length; offset += 1) {
    const code = text.charCodeAt(from + offset);
    const ch = code >= 65 && code <= 90 ? String.fromCharCode(code + 32) : text.charAt(from + offset);
    if (ch !== word.charAt(offset)) return -1;
  }
  return from + word.length;
}

function spaceEnd(text: string, from: number, meter?: LinearScanMeter): number {
  let end = from;
  while (text.charAt(end) === " " || text.charAt(end) === "\t") {
    if (meter) meter.steps += 1;
    end += 1;
  }
  return end;
}

function fenceToken(text: string, start: number, meter?: LinearScanMeter): FenceToken | null {
  let cursor = spaceEnd(text, start, meter);
  while (cursor < text.length) {
    if (text.charAt(cursor) === ">") {
      cursor = spaceEnd(text, cursor + 1, meter);
      continue;
    }
    if ("-+*".includes(text.charAt(cursor))) {
      const markerEnd = spaceEnd(text, cursor + 1, meter);
      if (markerEnd === cursor + 1) break;
      cursor = markerEnd;
      continue;
    }
    const code = text.charCodeAt(cursor);
    if (code >= 48 && code <= 57) {
      let digits = cursor;
      while (text.charCodeAt(digits) >= 48 && text.charCodeAt(digits) <= 57) digits += 1;
      if (meter) meter.steps += digits - cursor;
      if (digits - cursor > 9 || (text.charAt(digits) !== "." && text.charAt(digits) !== ")")) break;
      const markerEnd = spaceEnd(text, digits + 1, meter);
      if (markerEnd === digits + 1) break;
      cursor = markerEnd;
      continue;
    }
    break;
  }
  const markerCharacter = text.charAt(cursor);
  if (markerCharacter !== "`" && markerCharacter !== "~") return null;
  let markerEnd = cursor;
  while (text.charAt(markerEnd) === markerCharacter) {
    if (meter) meter.steps += 1;
    markerEnd += 1;
  }
  if (markerEnd - cursor < 3) return null;
  let end = markerEnd;
  while (end < text.length && text.charAt(end) !== "\n") {
    if (meter) meter.steps += 1;
    end += 1;
  }
  return { end, marker: text.slice(cursor, markerEnd), rest: text.slice(markerEnd, end) };
}

function destinationOutcomes(text: string, meter?: LinearScanMeter): Int32Array {
  // outcome[i] is the final ')' end when the deterministic destination body starts at i.
  const outcome = new Int32Array(text.length + 1);
  outcome[text.length] = -1;
  let innerBarrier = text.length;
  for (let index = text.length - 1; index >= 0; index -= 1) {
    if (meter) meter.steps += 1;
    const ch = text.charAt(index);
    const barrierAfter = innerBarrier;
    if (ch === ")") outcome[index] = index + 1;
    else if (ch === "\\") {
      outcome[index] = index + 1 < text.length && !lineTerminator(text.charAt(index + 1))
        ? (outcome[index + 2] ?? -1)
        : -1;
    } else if (ch === "(") {
      outcome[index] = text.charAt(barrierAfter) === ")" ? (outcome[barrierAfter + 1] ?? -1) : -1;
    } else if (ch === "\n") outcome[index] = -1;
    else outcome[index] = outcome[index + 1] ?? -1;
    if (ch === "(" || ch === ")" || ch === "\\" || ch === "\n") innerBarrier = index;
  }
  return outcome;
}

function urlOpaque(ch: string): boolean {
  return ch.length === 1 && !isJsWhitespace(ch) && ch !== "<" && ch !== ">" && ch !== "`";
}

function tokenMatch(
  mark: string,
  index: number,
  input: string,
  marker?: string,
  rest?: string,
): RegExpExecArray {
  return Object.assign([mark, marker, rest], { index, input, groups: undefined }) as RegExpExecArray;
}

/** Linear replacement for the native math token regex, with the same match and capture arrays. */
export function scanNativeMathTokens(source: string, meter?: LinearScanMeter): RegExpExecArray[] {
  const destinations = destinationOutcomes(source, meter);
  const matches: RegExpExecArray[] = [];
  let index = 0;
  while (index < source.length) {
    if (meter) meter.steps += 1;
    if (lineStart(source, index)) {
      const fence = fenceToken(source, index, meter);
      if (fence) {
        matches.push(tokenMatch(source.slice(index, fence.end), index, source, fence.marker, fence.rest));
        index = fence.end;
        continue;
      }
      if (source.startsWith("    ", index) || source.charAt(index) === "\t") {
        let end = index + 1;
        while (end < source.length && source.charAt(end) !== "\n") {
          if (meter) meter.steps += 1;
          end += 1;
        }
        matches.push(tokenMatch(source.slice(index, end), index, source));
        index = end;
        continue;
      }
    }
    if (source.charAt(index) === "\n") {
      let end = index + 1;
      while (source.charAt(end) === " " || source.charAt(end) === "\t") end += 1;
      if (source.charAt(end) === "\n") {
        if (meter) meter.steps += end - index;
        matches.push(tokenMatch(source.slice(index, end + 1), index, source));
        index = end + 1;
        continue;
      }
    }
    if (source.charAt(index) === "<") {
      let end = index + 1;
      let delimiter = -1;
      while (urlOpaque(source.charAt(end))) {
        if (source.charAt(end) === ":" || source.charAt(end) === "@") delimiter = end;
        end += 1;
      }
      if (meter) meter.steps += end - index - 1;
      if (delimiter > index + 1 && source.charAt(end) === ">") {
        matches.push(tokenMatch(source.slice(index, end + 1), index, source));
        index = end + 1;
        continue;
      }
    }
    let urlEnd = asciiInsensitiveAt(source, index, "https://");
    if (urlEnd < 0) urlEnd = asciiInsensitiveAt(source, index, "http://");
    if (urlEnd < 0) urlEnd = asciiInsensitiveAt(source, index, "www.");
    if (urlEnd >= 0 && urlOpaque(source.charAt(urlEnd))) {
      let end = urlEnd + 1;
      while (urlOpaque(source.charAt(end))) end += 1;
      if (meter) meter.steps += end - index;
      matches.push(tokenMatch(source.slice(index, end), index, source));
      index = end;
      continue;
    }
    if (source.charAt(index) === "]" && source.charAt(index + 1) === "(") {
      const end = destinations[index + 2] ?? -1;
      if (end >= 0) {
        matches.push(tokenMatch(source.slice(index, end), index, source));
        index = end;
        continue;
      }
    }
    const ch = source.charAt(index);
    if (ch === "`" || ch === "$") {
      let end = index + 1;
      while (source.charAt(end) === ch) end += 1;
      if (meter) meter.steps += end - index;
      matches.push(tokenMatch(source.slice(index, end), index, source));
      index = end;
      continue;
    }
    if (ch === "\\" && index + 1 < source.length && !lineTerminator(source.charAt(index + 1))) {
      matches.push(tokenMatch(source.slice(index, index + 2), index, source));
      index += 2;
      continue;
    }
    index += 1;
  }
  return matches;
}
