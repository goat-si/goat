import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { describe, expect, it } from "vitest";

const cssPath = resolve(import.meta.dirname, "./motion.css");

describe("motion.css compositor & reduced-motion invariants", () => {
  it("keeps keyframes strictly compositor-only (transform and opacity only)", () => {
    const css = readFileSync(cssPath, "utf8");
    const keyframesBlocks = [...css.matchAll(/@keyframes\s+[\w-]+\s*\{([\s\S]*?)\n\}/g)];
    expect(keyframesBlocks.length).toBeGreaterThanOrEqual(2);

    for (const [, body = ""] of keyframesBlocks) {
      expect(body).not.toMatch(/\b(?:height|width|top|left|right|bottom|margin|padding|background-position|box-shadow|filter)\s*:/);
      expect(body).toMatch(/\b(?:transform|opacity)\s*:/);
    }
  });

  it("never declares standing will-change or @starting-style block opacity replay", () => {
    const css = readFileSync(cssPath, "utf8");
    // Only CSS-variable gated will-change or explicit auto reset is allowed.
    const willChangeDecls = [...css.matchAll(/will-change\s*:\s*([^;]+);/g)].map((m) => m[1]?.trim());
    for (const value of willChangeDecls) {
      expect(
        value === "auto" ||
          value === "auto !important" ||
          value?.startsWith("var(--visible-animation-will-change"),
      ).toBe(true);
    }
    expect(css).not.toContain("@starting-style");
  });

  it("defines 0fr <-> 1fr disclosure grid choreography, 20s idle freeze, and reduced-motion rules", () => {
    const css = readFileSync(cssPath, "utf8");
    expect(css).toContain("grid-template-rows: 0fr");
    expect(css).toContain("grid-template-rows: 1fr");
    expect(css).toContain('html[data-motion-rest="true"]');
    expect(css).toContain("@media (prefers-reduced-motion: reduce)");
    expect(css).toContain('html[data-reduced-motion="true"]');
  });
});
