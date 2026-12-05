export interface CacheEntry<T> { readonly value: T; readonly expiresAt: number }
const PR_DETAIL_CACHE_TTL_MS = 60_000;
// Bound the potentially large patch and full-file caches; reads update recency and each write
// drops expired entries before enforcing the limit.
export function readFreshLru<T>(cache: Map<string, CacheEntry<T>>, key: string): T | undefined {
  const entry = cache.get(key);
  if (!entry) return undefined;
  if (entry.expiresAt <= Date.now()) { cache.delete(key); return undefined; }
  cache.delete(key);
  cache.set(key, entry);
  return entry.value;
}

export function writeLru<T>(cache: Map<string, CacheEntry<T>>, key: string, value: T, limit: number): void {
  const now = Date.now();
  for (const [entryKey, entry] of cache) if (entry.expiresAt <= now) cache.delete(entryKey);
  cache.delete(key);
  cache.set(key, { value, expiresAt: now + PR_DETAIL_CACHE_TTL_MS });
  while (cache.size > limit) {
    const oldest = cache.keys().next().value;
    if (oldest === undefined) break;
    cache.delete(oldest);
  }
}
