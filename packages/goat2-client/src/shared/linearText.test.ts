import { describe, expect, it } from "vitest";
import {
  ForwardFinder,
  JS_WHITESPACE,
  type LinearScanMeter,
  NextCharIndex,
  isJsWhitespace,
  leadingRunEnd,
  trailingRunStart,
  trimEdgeChars,
  trimEndChars,
  trimStartChars,
} from "./linearText.ts";

// A fixed-seed generator, so the random cases are the same on every run.
function randomTexts(alphabet: string, count: number, seed = 7): string[] {
  let state = seed;
  const next = () => {
    state = (state * 1103515245 + 12345) % 2147483648;
    return state;
  };
  return Array.from({ length: count }, () => {
    const length = next() % 24;
    let text = "";
    for (let i = 0; i < length; i += 1) text += alphabet.charAt(next() % alphabet.length);
    return text;
  });
}

describe("linear text scans", () => {
  it("JS_WHITESPACE is exactly what \\s matches", () => {
    const matched: string[] = [];
    for (let code = 0; code <= 0xffff; code += 1) if (/\s/.test(String.fromCharCode(code))) matched.push(String.fromCharCode(code));
    expect(matched.join("")).toBe(JS_WHITESPACE);
    expect(isJsWhitespace("\u3000")).toBe(true);
    expect(isJsWhitespace("\u200b")).toBe(false);
  });

  it("trims match the regexes they replace", () => {
    for (const text of randomTexts("/\\ab .\n\t-", 400)) {
      expect(trimEndChars(text, "/\\")).toBe(text.replace(/[/\\]+$/, ""));
      expect(trimStartChars(text, "-")).toBe(text.replace(/^-+/, ""));
      expect(trimEdgeChars(text, "-")).toBe(text.replace(/^-+|-+$/g, ""));
      expect(trimEdgeChars(text, isJsWhitespace)).toBe(text.replace(/^\s+|\s+$/g, ""));
      expect(trailingRunStart(text, isJsWhitespace)).toBe(text.length - (/\s+$/.exec(text)?.[0].length ?? 0));
      expect(leadingRunEnd(text, "ab", 0)).toBe(/^[ab]*/.exec(text)?.[0].length ?? 0);
    }
  });

  it("visits each character at most once", () => {
    for (const text of ["/".repeat(65000) + "\u0001", " ".repeat(65000) + "x", "-".repeat(65000)]) {
      for (const scan of [
        (meter: LinearScanMeter) => trimEndChars(text, "/ -", meter),
        (meter: LinearScanMeter) => trimStartChars(text, "/ -", meter),
        (meter: LinearScanMeter) => trimEdgeChars(text, "/ -", meter),
      ]) {
        const meter = { steps: 0 };
        scan(meter);
        expect(meter.steps).toBeLessThanOrEqual(text.length + 1);
      }
    }
  });

  it("NextCharIndex answers indexOf from every start in one pass", () => {
    for (const text of randomTexts("[]()x", 200)) {
      const index = new NextCharIndex(text);
      for (let from = 0; from <= text.length; from += 1) {
        expect(index.next("]", from)).toBe(text.indexOf("]", from));
        expect(index.next(")", from)).toBe(text.indexOf(")", from));
      }
    }
    const text = "[".repeat(65000);
    const meter = { steps: 0 };
    const index = new NextCharIndex(text, meter);
    for (let from = 0; from < text.length; from += 1) index.next("]", from);
    expect(meter.steps).toBeLessThanOrEqual(text.length);
  });

  it("ForwardFinder searches the text once for forward-moving calls", () => {
    for (const text of randomTexts("<!->a", 200)) {
      const finder = new ForwardFinder(text, "-->");
      for (let from = 0; from <= text.length; from += 1) expect(finder.find(from)).toBe(text.indexOf("-->", from));
    }
    const text = "<!--".repeat(16000);
    const meter = { steps: 0 };
    const finder = new ForwardFinder(text, "-->", meter);
    for (let from = 0; from < text.length; from += 4) finder.find(from);
    expect(meter.steps).toBeLessThanOrEqual(text.length);
  });
});
