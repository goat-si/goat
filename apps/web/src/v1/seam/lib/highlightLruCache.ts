// Seam (perf.md #10): tightens v1 MarkdownCodeBlock.tsx's syntax-highlight LRU cache cap from 50MB to 16MB while
// keeping the lifted MarkdownCodeBlock.tsx and lib/lruCache.ts byte-identical (resolved by apps/web/vite-plugin-v1.ts).
// Listed in docs/PROVENANCE.md (v1 bridge table).
import { LRUCache as BaseLRUCache } from "../../lib/lruCache";

export const HIGHLIGHT_CACHE_MEMORY_LIMIT_BYTES = 16 * 1024 * 1024;

export class LRUCache<T> extends BaseLRUCache<T> {
  constructor(maxEntries: number, maxMemoryBytes: number) {
    super(maxEntries, Math.min(maxMemoryBytes, HIGHLIGHT_CACHE_MEMORY_LIMIT_BYTES));
  }
}
