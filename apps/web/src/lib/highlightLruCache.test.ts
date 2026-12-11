import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import { HIGHLIGHT_CACHE_MEMORY_LIMIT_BYTES, LRUCache } from "./highlightLruCache";

describe("highlightLruCache (perf.md #10: 50MB -> 16MB cap)", () => {
  it("clamps a 50MB requested budget to 16MB", () => {
    expect(HIGHLIGHT_CACHE_MEMORY_LIMIT_BYTES).toBe(16 * 1024 * 1024);
    const cache = new LRUCache<string>(500, 50 * 1024 * 1024);

    // An entry larger than 16MB is rejected immediately (would have fit in 50MB).
    cache.set("oversize", "x", 17 * 1024 * 1024);
    expect(cache.get("oversize")).toBeNull();

    // Two 10MB entries exceed 16MB, so the second evicts the first.
    cache.set("first", "a", 10 * 1024 * 1024);
    expect(cache.get("first")).toBe("a");
    cache.set("second", "b", 10 * 1024 * 1024);
    expect(cache.get("first")).toBeNull();
    expect(cache.get("second")).toBe("b");
  });

  it("preserves budgets smaller than 16MB", () => {
    const cache = new LRUCache<string>(10, 4 * 1024 * 1024);
    cache.set("big", "a", 5 * 1024 * 1024);
    expect(cache.get("big")).toBeNull();
  });

  it("MarkdownCodeBlock.tsx takes its LRU from highlightLruCache.ts, other lifted files keep lruCache.ts", () => {
    const source = (file: string) => readFileSync(new URL(file, import.meta.url), "utf8");
    const markdownCodeBlock = source("../components/chat/MarkdownCodeBlock.tsx");
    expect(markdownCodeBlock).toContain('import { LRUCache } from "~/lib/highlightLruCache.ts";');
    expect(markdownCodeBlock).not.toMatch(/lib\/lruCache["']/);
    expect(source("../components/chat/MathTypeset.tsx")).toMatch(/from "\.\.\/\.\.\/lib\/lruCache"/);
  });
});
