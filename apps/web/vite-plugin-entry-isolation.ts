import type { Plugin } from "vite";
import { ENTRY_FORBIDDEN_MODULES } from "./entryIsolation.ts";

export interface EntryChunkLike {
  readonly type: string;
  readonly isEntry?: boolean;
  readonly modules?: Readonly<Record<string, unknown>>;
}

/** Modules in an entry chunk that ENTRY_FORBIDDEN_MODULES keeps out (P4-C: the fake host and deferred surfaces). */
export function findEntryLeaks(bundle: Readonly<Record<string, EntryChunkLike>>, forbidden = ENTRY_FORBIDDEN_MODULES): string[] {
  const leaks: string[] = [];
  for (const [fileName, chunk] of Object.entries(bundle)) {
    if (chunk.type !== "chunk" || !chunk.isEntry) continue;
    for (const id of Object.keys(chunk.modules ?? {})) {
      if (forbidden.some((pattern) => pattern.test(id))) leaks.push(fileName + ": " + id);
    }
  }
  return leaks;
}

// The production entry chunk must not carry the fake host or a deferred surface: fail the build instead of shipping a
// boot bundle that parses them on every start (src/test/entryIsolation.test.ts proves the same on the source graph).
export function entryIsolationPlugin(): Plugin {
  return {
    name: "goat2-entry-isolation",
    apply: "build",
    generateBundle(_options, bundle) {
      const leaks = findEntryLeaks(bundle as unknown as Record<string, EntryChunkLike>);
      if (leaks.length > 0) this.error("Entry chunk holds modules that must load on demand (entryIsolation.ts):\n" + leaks.join("\n"));
    },
  };
}
