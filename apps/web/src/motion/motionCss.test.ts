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

  it("pauses and disables motion-safe:animate-status-pulse under 20s idle rest and reduced motion", () => {
    const css = readFileSync(cssPath, "utf8");
    expect(css).toContain('html[data-motion-rest="true"] [class*="animate-status-pulse"]');
    expect(css).toContain('html[data-reduced-motion="true"] [class*="animate-status-pulse"]');
  });

  it("pauses infinite Tailwind and ambient animations under data-motion-rest for 0% idle GPU", () => {
    const css = readFileSync(cssPath, "utf8");
    const restStart = css.indexOf('html[data-motion-rest="true"]');
    const restEnd = css.indexOf("}", restStart);
    const restBlock = css.slice(restStart, restEnd + 1);
    for (const token of [
      ".animate-pulse",
      ".animate-spin",
      ".animate-ping",
      ".animate-skeleton",
      ".animate-status-ping",
      '[class*="animate-pulse"]',
      '[class*="animate-spin"]',
      '[class*="animate-ping"]',
      '[class*="animate-skeleton"]',
      '[class*="animate-status-ping"]',
    ]) {
      expect(restBlock).toContain(token);
    }
    expect(restBlock).toContain("animation-play-state: paused !important;");
    expect(restBlock).toContain("will-change: auto !important;");
  });
});

describe("microMotion.css view, hover card and placeholder invariants", () => {
  const css = readFileSync(resolve(import.meta.dirname, "./microMotion.css"), "utf8");
  it("animates only compositor properties, once, with no standing will-change", () => {
    const keyframes = [...css.matchAll(/@keyframes\s+[\w-]+\s*\{([\s\S]*?)\n\}/g)];
    expect(keyframes.length).toBeGreaterThanOrEqual(3);
    for (const [, body = ""] of keyframes) {
      expect(body).not.toMatch(/\b(?:height|width|top|left|right|bottom|margin|padding|box-shadow|filter|backdrop-filter)\s*:/);
      expect(body).toMatch(/\b(?:transform|opacity)\s*:/);
    }
    expect(css.replace(/\/\*[\s\S]*?\*\//g, "")).not.toMatch(/will-change|infinite|transition\s*:/);
  });
  it("turns every animated selector off under both reduced-motion switches", () => {
    for (const selector of ["[data-goat-view-enter]", "[data-thread-hover-preview-card]", "[data-goat-skeleton-delay]"]) {
      const media = css.slice(css.indexOf("@media (prefers-reduced-motion: reduce)"));
      expect(media).toContain(selector);
      expect(css).toContain('html[data-reduced-motion="true"] ' + selector);
    }
  });
});

