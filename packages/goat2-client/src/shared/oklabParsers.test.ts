import { describe, expect, it } from "vitest";

import { parseOklchColor, parseRgbColor } from "./oklabParsers.ts";

const OKLCH =
  /^oklch\(\s*([\d.]+)(%?)\s+([\d.]+)\s+(-?[\d.]+)(?:deg)?(?:\s*\/[^)]+)?\s*\)$/i;
const RGB = /^rgba?\(\s*([\d.]+%?)[,\s]+([\d.]+%?)[,\s]+([\d.]+%?)(?:\s*[,/][^)]+)?\s*\)$/i;

function vectors(): string[] {
  const atoms = [
    "oklch(",
    "rgb(",
    "rgba(",
    "0",
    "1.",
    ".5",
    "%",
    "-",
    "deg",
    "DEG",
    ",",
    "/",
    ")",
    " ",
    "\t",
    "\r\n",
    "\u00a0",
    "x",
    "🙂",
  ];
  const out = [
    "",
    "normal text",
    "oklch(0.7 0.1 25)",
    "OKLCH(70%\u00a00.1\t-25DEG / 50%)",
    "rgb(1, 2, 3)",
    "RGBA(1% 2% 3% / 50%)",
    "rgb(1,,\r\n2\t3)",
  ];
  let seed = 0x0c1a;
  for (let index = 0; index < 500; index += 1) {
    let value = "";
    for (let part = 0; part < 80; part += 1) {
      seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0;
      value += atoms[seed % atoms.length] ?? "";
    }
    out.push(value);
  }
  return out;
}

describe("linear OKLCH and RGB parsers", () => {
  it("matches every original oklch capture exactly", () => {
    for (const value of vectors()) {
      const match = OKLCH.exec(value);
      const actual = parseOklchColor(value);
      expect(actual, JSON.stringify(value)).toEqual(
        match === null
          ? null
          : { lightness: match[1], percent: match[2], chroma: match[3], hue: match[4] },
      );
    }
    const hostile = `oklch(${" ".repeat(65_000)}`;
    const meter = { steps: 0 };
    expect(parseOklchColor(hostile, meter)).toBeNull();
    expect(meter.steps).toBeLessThanOrEqual(hostile.length + 2);
  });

  it("matches every original rgb capture exactly", () => {
    for (const value of vectors()) {
      const match = RGB.exec(value);
      expect(parseRgbColor(value), JSON.stringify(value)).toEqual(
        match === null ? null : [match[1], match[2], match[3]],
      );
    }
    const hostile = `rgba(${"1,".repeat(32_500)}`;
    const meter = { steps: 0 };
    expect(parseRgbColor(hostile, meter)).toBeNull();
    expect(meter.steps).toBeLessThanOrEqual(hostile.length + 2);
  });
});
