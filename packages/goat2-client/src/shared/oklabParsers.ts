import { isJsWhitespace, type LinearScanMeter } from "./linearText.ts";

export interface OklchParts {
  readonly lightness: string;
  readonly percent: string;
  readonly chroma: string;
  readonly hue: string;
}

function skipWhitespace(text: string, from: number, meter: LinearScanMeter | undefined): number {
  let cursor = from;
  while (cursor < text.length && isJsWhitespace(text.charAt(cursor))) {
    cursor += 1;
    if (meter) meter.steps += 1;
  }
  return cursor;
}

function skipDigitsAndDots(text: string, from: number, meter: LinearScanMeter | undefined): number {
  let cursor = from;
  while (cursor < text.length) {
    const ch = text.charAt(cursor);
    if ((ch < "0" || ch > "9") && ch !== ".") break;
    cursor += 1;
    if (meter) meter.steps += 1;
  }
  return cursor;
}

function closeColor(
  text: string,
  from: number,
  delimiter: string,
  meter: LinearScanMeter | undefined,
): boolean {
  let cursor = skipWhitespace(text, from, meter);
  if (text.charAt(cursor) === delimiter) {
    cursor += 1;
    const alphaStart = cursor;
    while (cursor < text.length && text.charAt(cursor) !== ")") {
      cursor += 1;
      if (meter) meter.steps += 1;
    }
    return cursor > alphaStart && cursor === text.length - 1;
  }
  return text.charAt(cursor) === ")" && cursor === text.length - 1;
}

/** The original anchored oklch() expression, parsed from left to right with no retry positions. */
export function parseOklchColor(
  value: string,
  meter?: LinearScanMeter,
): OklchParts | null {
  if (value.slice(0, 6).toLowerCase() !== "oklch(") return null;
  let cursor = skipWhitespace(value, 6, meter);
  const lightnessStart = cursor;
  cursor = skipDigitsAndDots(value, cursor, meter);
  if (cursor === lightnessStart) return null;
  const lightness = value.slice(lightnessStart, cursor);
  const percent = value.charAt(cursor) === "%" ? "%" : "";
  if (percent) cursor += 1;
  const chromaSpace = skipWhitespace(value, cursor, meter);
  if (chromaSpace === cursor) return null;
  cursor = chromaSpace;
  const chromaStart = cursor;
  cursor = skipDigitsAndDots(value, cursor, meter);
  if (cursor === chromaStart) return null;
  const chroma = value.slice(chromaStart, cursor);
  const hueSpace = skipWhitespace(value, cursor, meter);
  if (hueSpace === cursor) return null;
  cursor = hueSpace;
  const negative = value.charAt(cursor) === "-";
  if (negative) cursor += 1;
  const hueStart = cursor;
  cursor = skipDigitsAndDots(value, cursor, meter);
  if (cursor === hueStart) return null;
  const hue = value.slice(hueStart - (negative ? 1 : 0), cursor);
  if (value.slice(cursor, cursor + 3).toLowerCase() === "deg") cursor += 3;
  return closeColor(value, cursor, "/", meter)
    ? { lightness, percent, chroma, hue }
    : null;
}

function rgbChannel(
  value: string,
  from: number,
  meter: LinearScanMeter | undefined,
): { readonly value: string; readonly end: number } | null {
  const endDigits = skipDigitsAndDots(value, from, meter);
  if (endDigits === from) return null;
  const end = value.charAt(endDigits) === "%" ? endDigits + 1 : endDigits;
  return { value: value.slice(from, end), end };
}

function rgbSeparator(
  value: string,
  from: number,
  meter: LinearScanMeter | undefined,
): number {
  let cursor = from;
  while (cursor < value.length) {
    const ch = value.charAt(cursor);
    if (ch !== "," && !isJsWhitespace(ch)) break;
    cursor += 1;
    if (meter) meter.steps += 1;
  }
  return cursor;
}

/** The original rgba?() expression, including its comma-or-whitespace separators and optional alpha. */
export function parseRgbColor(
  value: string,
  meter?: LinearScanMeter,
): readonly [string, string, string] | null {
  const prefix = value.slice(0, 6).toLowerCase();
  let cursor = prefix.startsWith("rgba(") ? 5 : prefix.startsWith("rgb(") ? 4 : -1;
  if (cursor < 0) return null;
  cursor = skipWhitespace(value, cursor, meter);
  const first = rgbChannel(value, cursor, meter);
  if (first === null) return null;
  const firstSeparator = rgbSeparator(value, first.end, meter);
  if (firstSeparator === first.end) return null;
  const second = rgbChannel(value, firstSeparator, meter);
  if (second === null) return null;
  const secondSeparator = rgbSeparator(value, second.end, meter);
  if (secondSeparator === second.end) return null;
  const third = rgbChannel(value, secondSeparator, meter);
  if (third === null) return null;
  let end = skipWhitespace(value, third.end, meter);
  if (value.charAt(end) === "," || value.charAt(end) === "/") {
    end += 1;
    const alphaStart = end;
    while (end < value.length && value.charAt(end) !== ")") {
      end += 1;
      if (meter) meter.steps += 1;
    }
    if (end === alphaStart || end !== value.length - 1) return null;
  } else if (value.charAt(end) !== ")" || end !== value.length - 1) {
    return null;
  }
  return [first.value, second.value, third.value];
}
