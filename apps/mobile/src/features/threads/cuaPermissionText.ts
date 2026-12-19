import { isJsWhitespace, JS_WHITESPACE, type LinearScanMeter } from "@goat2/client/linear-text";

const WHITESPACE_OR_DASH = `${JS_WHITESPACE}-`;
const WHITESPACE_UNDERSCORE_DASH = `_${WHITESPACE_OR_DASH}`;

function lower(ch: string): string {
  const code = ch.charCodeAt(0);
  return code >= 65 && code <= 90 ? String.fromCharCode(code + 32) : ch;
}

function literal(text: string, from: number, word: string, meter?: LinearScanMeter): number {
  for (let offset = 0; offset < word.length; offset += 1) {
    if (meter) meter.steps += 1;
    if (lower(text.charAt(from + offset)) !== word.charAt(offset)) return -1;
  }
  return from + word.length;
}

function separators(
  text: string,
  from: number,
  set: string,
  minimum: number,
  meter?: LinearScanMeter,
): number {
  let end = from;
  while (end < text.length) {
    if (meter) meter.steps += 1;
    const ch = text.charAt(end);
    if (!(set === "space" ? isJsWhitespace(ch) : set.includes(ch))) break;
    end += 1;
  }
  return end - from >= minimum ? end : -1;
}

function sequence(
  text: string,
  from: number,
  parts: ReadonlyArray<string | readonly [string, number]>,
  meter?: LinearScanMeter,
): number {
  let end = from;
  for (const part of parts) {
    if (end < 0) return -1;
    if (typeof part === "string") end = literal(text, end, part, meter);
    else end = separators(text, end, part[0], part[1], meter);
  }
  return end;
}

function screenRecording(text: string, from: number, meter?: LinearScanMeter): number {
  let end = sequence(text, from, ["screen", ["space", 0]], meter);
  if (end < 0) return -1;
  const ampersand = literal(text, end, "&", meter);
  if (ampersand >= 0) end = ampersand;
  else {
    const and = literal(text, end, "and", meter);
    if (and >= 0) end = and;
  }
  end = separators(text, end, "space", 0, meter);
  const systemAudio = sequence(text, end, ["system", ["space", 1], "audio", ["space", 1]], meter);
  if (systemAudio >= 0) end = systemAudio;
  return literal(text, end, "recording", meter);
}

function helperResponse(text: string, from: number, meter?: LinearScanMeter): number {
  let end = sequence(text, from, ["helper", ["space", 1]], meter);
  if (end < 0) return -1;
  const didNot = sequence(text, end, ["did", ["space", 1], "not"], meter);
  const didNotContracted = literal(text, end, "didn't", meter);
  end = didNot >= 0 ? didNot : didNotContracted;
  if (end < 0) return -1;
  end = separators(text, end, "space", 1, meter);
  if (end < 0) return -1;
  const answer = literal(text, end, "answer", meter);
  return answer >= 0 ? answer : literal(text, end, "respond", meter);
}

function uacDesktop(text: string, from: number, meter?: LinearScanMeter): number {
  return sequence(
    text,
    from,
    ["uac", [WHITESPACE_UNDERSCORE_DASH, 0], "secure", [WHITESPACE_UNDERSCORE_DASH, 0], "desktop"],
    meter,
  );
}

function computerPermission(text: string, from: number, meter?: LinearScanMeter): number {
  let end = literal(text, from, "computer", meter);
  if (end < 0 || !(isJsWhitespace(text.charAt(end)) || text.charAt(end) === "-")) return -1;
  end = literal(text, end + 1, "use", meter);
  if (end < 0) return -1;
  end = separators(text, end, "space", 1, meter);
  return end < 0 ? -1 : literal(text, end, "permission", meter);
}

/** Linear replacement for the CUA permission-text regex. Every separator run is visited once. */
export function hasCuaPermissionText(text: string, meter?: LinearScanMeter): boolean {
  for (let index = 0; index < text.length; index += 1) {
    if (meter) meter.steps += 1;
    switch (lower(text.charAt(index))) {
      case "a":
        if (literal(text, index, "accessibility", meter) >= 0) return true;
        if (sequence(text, index, ["at", [WHITESPACE_UNDERSCORE_DASH, 0], "spi"], meter) >= 0) return true;
        break;
      case "s":
        if (screenRecording(text, index, meter) >= 0) return true;
        if (sequence(text, index, ["secure", ["space", 1], "desktop"], meter) >= 0) return true;
        if (sequence(text, index, ["session", [WHITESPACE_UNDERSCORE_DASH, 0], "0"], meter) >= 0) return true;
        break;
      case "c":
        if (computerPermission(text, index, meter) >= 0) return true;
        break;
      case "h":
        if (helperResponse(text, index, meter) >= 0) return true;
        break;
      case "w":
        if (sequence(text, index, ["wayland", [WHITESPACE_UNDERSCORE_DASH, 0], "portal"], meter) >= 0) return true;
        break;
      case "d":
        if (sequence(text, index, ["desktop", ["space", 1], "portal"], meter) >= 0) return true;
        break;
      case "t":
        if (literal(text, index, "toolkit-accessibility", meter) >= 0) return true;
        break;
      case "u":
        if (uacDesktop(text, index, meter) >= 0) return true;
        if (sequence(text, index, ["uia", [WHITESPACE_UNDERSCORE_DASH, 0], "helper"], meter) >= 0) return true;
        if (sequence(text, index, ["ui", ["space", 1], "automation"], meter) >= 0) return true;
        break;
    }
  }
  return false;
}
