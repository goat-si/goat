import { describe, expect, it } from "vitest";
import { trimEndChars } from "@goat2/client/linear-text";


function vectors(): string[] {
  const atoms = [
    "[",
    "]",
    "(",
    ")",
    "<",
    ">",
    "\\",
    "`",
    "~",
    " ",
    "\t",
    "\r",
    "\n",
    "\u2028",
    "x",
    "🙂",
    "t3-thread://v1/",
    "goat-thread://v1/",
    "\"",
    "'",
  ];
  const out = [
    "",
    "normal text",
    "[old](goat-thread://v1/t1)",
    "[old](<t3-thread://v1/a b>)",
    "[x](https://e.test/a_(b) \"title\") [old](goat-thread://v1/t1)",
    "[x](destination )[old](goat-thread://v1/t1)",
    "[x](destination \"title\")[old](goat-thread://v1/t1)",
    "\\[old](goat-thread://v1/t1)",
    "```md\r\n[old](goat-thread://v1/t1)\r\n```\r\n",
    "> > ~~~\r>> [old](goat-thread://v1/t1)\r>>~~~\r",
    "1. >     ```md\n    >     [old](goat-thread://v1/t1)\n    >     ```",
  ];
  let seed = 0x7a11;
  for (let index = 0; index < 500; index += 1) {
    let value = "";
    const length = index % 75;
    for (let part = 0; part < length; part += 1) {
      seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0;
      value += atoms[seed % atoms.length] ?? "";
    }
    out.push(value);
  }
  return out;
}

describe("linear thread-link scanners", () => {

  it("matches the original code-line CR/LF trim with bounded scanning", () => {
    const original = /[\r\n]+$/u;
    for (const value of vectors()) {
      const meter = { steps: 0 };
      expect(trimEndChars(value, "\r\n", meter)).toBe(value.replace(original, ""));
      expect(meter.steps).toBeLessThanOrEqual(value.length + 1);
    }
    const hostile = "\n".repeat(65_000);
    const meter = { steps: 0 };
    expect(trimEndChars(hostile, "\r\n", meter)).toBe("");
    expect(meter.steps).toBeLessThanOrEqual(hostile.length + 1);
  });
});
