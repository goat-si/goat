// Host-backed workspace path search port & short-TTL LRU cache for `@` file mentions.
import type { ProjectSearchEntriesInput } from "@goat2/contracts-rs";

export interface WorkspacePathEntry {
  readonly path: string;
  readonly kind: "file" | "directory";
}

export interface WorkspacePathSearchResult {
  readonly entries: ReadonlyArray<WorkspacePathEntry>;
  readonly truncated: boolean;
}

export interface WorkspacePathSearchPort {
  search(input: {
    readonly cwd: string;
    readonly query: string;
    readonly signal?: AbortSignal;
  }): Promise<WorkspacePathSearchResult>;
}

export const HOST_WORKSPACE_SEARCH_LIMIT = 50;
export const HOST_WORKSPACE_SEARCH_CACHE_TTL_MS = 2_000;
export const HOST_WORKSPACE_SEARCH_MAX_QUERY_CHARS = 256;
const HOST_WORKSPACE_SEARCH_DEFAULT_MAX_CACHE_ENTRIES = 64;

export function normalizePathSearchQuery(query: string): string {
  return query.trim().slice(0, HOST_WORKSPACE_SEARCH_MAX_QUERY_CHARS);
}

interface CachedHostWorkspaceSearch {
  readonly entries: ReadonlyArray<WorkspacePathEntry>;
  readonly truncated: boolean;
  readonly fetchedAt: number;
}

export const hostWorkspaceSearchCache = new Map<string, CachedHostWorkspaceSearch>();

export function hostSearchCacheKey(cwd: string, trimmedQuery: string, scopeKey?: string): string {
  return scopeKey ? `${scopeKey}\0${cwd}\0${trimmedQuery}` : `${cwd}\0${trimmedQuery}`;
}

export type WorkspaceSearchEntriesFn = (
  input: ProjectSearchEntriesInput,
) => Promise<{
  readonly ok: boolean;
  readonly error?: { readonly message?: string };
  readonly value?: {
    readonly workspaceSearchEntries?: {
      readonly entries: ReadonlyArray<{
        readonly path: string;
        readonly kind: string;
        readonly ignored?: boolean;
      }>;
      readonly truncated?: boolean;
    };
  };
}>;

/**
 * Host-backed workspace path search port over `client.workspaceSearchEntries(input)`.
 * Normalizes and clamps queries to 256 chars, caches successful `(cwd, query)` results in a
 * bounded short-TTL LRU map, and never caches failed, missing-payload, thrown, or aborted calls.
 */
export function createHostWorkspacePathSearchPort(
  searchEntries: WorkspaceSearchEntriesFn,
  options?: {
    readonly limit?: number;
    readonly cacheTtlMs?: number;
    readonly maxCacheEntries?: number;
    readonly now?: () => number;
    readonly throwOnError?: boolean;
    readonly scopeKey?: string;
  },
): WorkspacePathSearchPort {
  const limit = Math.max(1, options?.limit ?? HOST_WORKSPACE_SEARCH_LIMIT);
  const cacheTtlMs = Math.max(0, options?.cacheTtlMs ?? HOST_WORKSPACE_SEARCH_CACHE_TTL_MS);
  const maxCacheEntries = Math.max(
    1,
    options?.maxCacheEntries ?? HOST_WORKSPACE_SEARCH_DEFAULT_MAX_CACHE_ENTRIES,
  );
  const now = options?.now ?? (() => Date.now());
  const throwOnError = options?.throwOnError === true;
  const scopeKey = options?.scopeKey;

  return {
    async search({ cwd, query, signal }): Promise<WorkspacePathSearchResult> {
      if (!cwd) return { entries: [], truncated: false };
      if (signal?.aborted) {
        throw new DOMException("Aborted", "AbortError");
      }

      const trimmedQuery = query.trim().slice(0, HOST_WORKSPACE_SEARCH_MAX_QUERY_CHARS);
      const cacheKey = hostSearchCacheKey(cwd, trimmedQuery, scopeKey);
      const cached = hostWorkspaceSearchCache.get(cacheKey);
      if (cached && now() - cached.fetchedAt < cacheTtlMs) {
        return {
          entries: cached.entries,
          truncated: cached.truncated,
        };
      }

      let res: Awaited<ReturnType<WorkspaceSearchEntriesFn>>;
      try {
        res = await searchEntries({ cwd, query: trimmedQuery, limit });
      } catch (err) {
        if (signal?.aborted) {
          throw new DOMException("Aborted", "AbortError");
        }
        if (throwOnError) {
          throw err instanceof Error ? err : new Error("Workspace search failed.");
        }
        return { entries: [], truncated: false };
      }

      if (signal?.aborted) {
        throw new DOMException("Aborted", "AbortError");
      }

      const payload = res.ok ? res.value?.workspaceSearchEntries : undefined;
      if (!payload || !Array.isArray(payload.entries)) {
        if (throwOnError) {
          throw new Error(res.error?.message || "Workspace search failed.");
        }
        return { entries: [], truncated: false };
      }

      const entries: WorkspacePathEntry[] = [];
      const seenPaths = new Set<string>();
      for (const entry of payload.entries) {
        if (entry.ignored) continue;
        const cleanPath = entry.path.replace(/^\/+/, "").replace(/\/+$/, "");
        if (!cleanPath || seenPaths.has(cleanPath)) continue;
        seenPaths.add(cleanPath);
        entries.push({
          path: cleanPath,
          kind: entry.kind === "directory" ? "directory" : "file",
        });
      }

      const truncated = Boolean(payload.truncated);
      if (cacheTtlMs > 0) {
        if (hostWorkspaceSearchCache.has(cacheKey)) {
          hostWorkspaceSearchCache.delete(cacheKey);
        }
        hostWorkspaceSearchCache.set(cacheKey, {
          entries,
          truncated,
          fetchedAt: now(),
        });
        while (hostWorkspaceSearchCache.size > maxCacheEntries) {
          const oldestKey = hostWorkspaceSearchCache.keys().next().value;
          if (oldestKey === undefined) break;
          hostWorkspaceSearchCache.delete(oldestKey);
        }
      }

      return { entries, truncated };
    },
  };
}
