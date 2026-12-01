import type { Plugin } from "vite";

export interface BundleEntryLike {
  readonly type: string;
  readonly imports?: readonly string[];
}

// A static import cycle between chunks can run a chunk before the values it imports exist,
// which blanks the app at boot. Fail the build instead of shipping it.
// Adapted from goat-si/goat @ 916b5ccc1b2 (apps/web/vite.config.ts:295-315).
export function findChunkImportCycles(
  bundle: Readonly<Record<string, BundleEntryLike>>,
): ReadonlyArray<readonly string[]> {
  const done = new Set<string>();
  const cycles: Array<readonly string[]> = [];
  const seenCycles = new Set<string>();

  const canonicalKey = (cycle: readonly string[]): string => {
    const ring = cycle.slice(0, -1);
    if (ring.length === 0) return "";
    let best = ring[0] ?? "";
    let bestIndex = 0;
    for (let i = 1; i < ring.length; i++) {
      const candidate = ring[i] ?? "";
      if (candidate < best) {
        best = candidate;
        bestIndex = i;
      }
    }
    return [...ring.slice(bestIndex), ...ring.slice(0, bestIndex)].join(" -> ");
  };

  const visit = (fileName: string, path: readonly string[]): void => {
    if (done.has(fileName)) return;
    const start = path.indexOf(fileName);
    if (start !== -1) {
      const cycle = [...path.slice(start), fileName];
      const key = canonicalKey(cycle);
      if (!seenCycles.has(key)) {
        seenCycles.add(key);
        cycles.push(cycle);
      }
      return;
    }
    const entry = bundle[fileName];
    if (entry?.type !== "chunk") return;
    const nextPath = [...path, fileName];
    for (const imported of entry.imports ?? []) {
      visit(imported, nextPath);
    }
    done.add(fileName);
  };

  for (const fileName of Object.keys(bundle)) {
    visit(fileName, []);
  }
  return cycles;
}

export function chunkCycleGuardPlugin(options?: { readonly maxCycles?: number }): Plugin {
  const maxCycles = options?.maxCycles ?? 0;
  return {
    name: "goat2:chunk-cycle-guard",
    apply: "build",
    generateBundle(_options, bundle) {
      const cycles = findChunkImportCycles(bundle);
      if (cycles.length > maxCycles) {
        const formatted = cycles.map((cycle) => cycle.join(" -> ")).join("\n  ");
        this.error(
          maxCycles === 0
            ? `Chunk import cycle: ${formatted}`
            : `Chunk import cycles (${cycles.length} > max ${maxCycles}):\n  ${formatted}`,
        );
      }
    },
  };
}
