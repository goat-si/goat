import path from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";
import { HIGHLIGHT_CACHE_MEMORY_LIMIT_BYTES, LRUCache } from "./highlightLruCache";
import { v1Aliases } from "../../../../vite-plugin-v1.ts";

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

  it("resolves ../../lib/lruCache from MarkdownCodeBlock.tsx to highlightLruCache.ts without affecting other files", async () => {
    const webRoot = fileURLToPath(new URL("../../../../", import.meta.url));
    const plugin = v1Aliases(webRoot);
    const resolveId = typeof plugin.resolveId === "function" ? plugin.resolveId : plugin.resolveId?.handler;
    expect(resolveId).toBeTypeOf("function");

    const resolvedTargets: string[] = [];
    const ctx = {
      resolve: async (target: string) => {
        resolvedTargets.push(target);
        return { id: target };
      },
    };
    const markdownCodeBlock = path.join(webRoot, "src", "v1", "components", "chat", "MarkdownCodeBlock.tsx");
    const mathTypeset = path.join(webRoot, "src", "v1", "components", "chat", "MathTypeset.tsx");

    await resolveId!.call(ctx as never, "../../lib/lruCache", markdownCodeBlock, {} as never);
    expect(resolvedTargets).toEqual([path.join(webRoot, "src", "v1", "seam", "lib", "highlightLruCache.ts")]);

    const otherResult = await resolveId!.call(ctx as never, "../../lib/lruCache", mathTypeset, {} as never);
    expect(otherResult).toBeNull();
  });
});
