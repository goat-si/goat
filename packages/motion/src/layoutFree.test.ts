import { describe, expect, it } from "vitest";

// node: modules through a cast, as the package's ESNext-only tsconfig has no Node types (see @goat2/client tests).
const fs = (await import("node:fs" as string)) as {
  readdirSync(path: string): string[];
  readFileSync(path: string, encoding: "utf8"): string;
};
const { fileURLToPath } = (await import("node:url" as string)) as { fileURLToPath(url: string): string };
const SOURCE_DIR = fileURLToPath((import.meta as unknown as { readonly url: string }).url).replace(/[/\\][^/\\]+$/, "");
const sources = fs
  .readdirSync(SOURCE_DIR)
  .filter((name) => name.endsWith(".ts") && !name.endsWith(".test.ts"))
  .map((name) => ({ name, text: fs.readFileSync(SOURCE_DIR + "/" + name, "utf8") }));

// Layout reads and platform globals that would tie the core to a DOM or force a reflow.
const FORBIDDEN =
  /\b(?:document|window|navigator|getBoundingClientRect|getClientRects|getComputedStyle|scrollHeight|scrollWidth|offsetHeight|offsetWidth|clientHeight|clientWidth|requestAnimationFrame|cancelAnimationFrame|ResizeObserver|IntersectionObserver|MutationObserver)\b/;

describe("@goat2/motion stays pure and layout-free", () => {
  it("has sources", () => {
    expect(sources.map((source) => source.name)).toContain("motionClock.ts");
  });

  it.each(sources)("$name imports only its own files and touches no DOM or layout API", ({ text }) => {
    const code = text.replace(/\/\*[\s\S]*?\*\//g, "").replace(/\/\/.*$/gm, "");
    for (const match of code.matchAll(/\bfrom\s+"([^"]+)"|\bimport\s*\(\s*"([^"]+)"/g)) {
      expect(match[1] ?? match[2]).toMatch(/^\.\/[\w.]+\.ts$/);
    }
    expect(code).not.toMatch(FORBIDDEN);
  });
});
