import { describe, expect, it } from "vitest";
import { trimEdgeChars } from "@goat2/client/linear-text";
import { buildProposedPlanMarkdownFilename } from "./proposedPlan";

describe("plan filename edge trimming", () => {
  it("matches the original expression on sanitized segments", () => {
    const original = (value: string) => value.replace(/^-+|-+$/g, "");
    const inputs = ["", "# Hello world", "\r\n", "\r", "😀 café", "-".repeat(100)];
    const vectors = ["", "-", "---", "a", "-a-", "a--b", "a-".repeat(100), ...inputs.map((value) =>
      value.toLowerCase().replace(/[`'".,!?()[\]{}]+/g, "").replace(/[^a-z0-9]+/g, "-"),
    )];
    let seed = 821;
    for (let i = 0; i < 1000; i += 1) {
      let value = "";
      for (let j = 0; j < i % 80; j += 1) {
        seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0;
        value += "-abc123"[seed % 7];
      }
      vectors.push(value);
    }
    for (const value of vectors) expect(trimEdgeChars(value, "-")).toBe(original(value));
  });

  it("bounds work on a long hyphen run", () => {
    const meter = { steps: 0 };
    expect(trimEdgeChars("-".repeat(65_000), "-", meter)).toBe("");
    expect(meter.steps).toBeLessThanOrEqual(65_001);
  });

  it("produces filenames from markdown titles", () => {
    expect(buildProposedPlanMarkdownFilename("# --Hello, world!--")).toBe("hello-world.md");
    expect(buildProposedPlanMarkdownFilename("# 😀")).toBe("plan.md");
  });
});
