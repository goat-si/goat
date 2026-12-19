import { describe, expect, it } from "vite-plus/test";
import { trimEndChars } from "@goat2/client/linear-text";

describe("assistant insight line endings", () => {
  it("matches the original trailing CR/LF trim with bounded scanning", () => {
    const original = /[\r\n]+$/u;
    const atoms = ["\r", "\n", "x", "🙂", "\u2028", " "];
    const vectors = ["", "normal text", "\r\n", "\r", "🙂", "\r".repeat(65_000)];
    let seed = 0x1a51;
    for (let index = 0; index < 500; index += 1) {
      let value = "";
      for (let part = 0; part < 80; part += 1) {
        seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0;
        value += atoms[seed % atoms.length] ?? "";
      }
      vectors.push(value);
    }
    for (const value of vectors) {
      const meter = { steps: 0 };
      expect(trimEndChars(value, "\r\n", meter)).toBe(value.replace(original, ""));
      expect(meter.steps).toBeLessThanOrEqual(value.length + 1);
    }
  });
});
