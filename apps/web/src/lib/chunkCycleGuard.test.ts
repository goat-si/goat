import { describe, expect, it, vi } from "vitest";

import {
  chunkCycleGuardPlugin,
  findChunkImportCycles,
  type BundleEntryLike,
} from "../../vite-plugin-chunk-cycle-guard.ts";

function runGenerateBundle(
  bundle: Readonly<Record<string, BundleEntryLike>>,
  maxCycles?: number,
): ReturnType<typeof vi.fn> {
  const plugin = chunkCycleGuardPlugin(maxCycles === undefined ? undefined : { maxCycles });
  const hook = plugin.generateBundle;
  const handler = typeof hook === "function" ? hook : hook?.handler;
  if (!handler) throw new Error("chunkCycleGuardPlugin missing generateBundle hook");
  const error = vi.fn((message: string) => {
    throw new Error(message);
  });
  handler.call({ error } as never, {} as never, bundle as never, false);
  return error;
}

describe("chunkCycleGuardPlugin", () => {
  it("passes an acyclic chunk graph including diamond dependencies and assets", () => {
    const bundle: Record<string, BundleEntryLike> = {
      "assets/index.js": { type: "chunk", imports: ["assets/a.js", "assets/b.js"] },
      "assets/a.js": { type: "chunk", imports: ["assets/shared.js"] },
      "assets/b.js": { type: "chunk", imports: ["assets/shared.js"] },
      "assets/shared.js": { type: "chunk", imports: [] },
      "assets/logo.png": { type: "asset" },
    };
    expect(findChunkImportCycles(bundle)).toEqual([]);
    const error = runGenerateBundle(bundle);
    expect(error).not.toHaveBeenCalled();
  });

  it("detects a synthetic static chunk import cycle and fails the build", () => {
    const bundle: Record<string, BundleEntryLike> = {
      "assets/entry.js": { type: "chunk", imports: ["assets/a.js"] },
      "assets/a.js": { type: "chunk", imports: ["assets/b.js"] },
      "assets/b.js": { type: "chunk", imports: ["assets/c.js"] },
      "assets/c.js": { type: "chunk", imports: ["assets/a.js"] },
    };
    expect(findChunkImportCycles(bundle)).toEqual([
      ["assets/a.js", "assets/b.js", "assets/c.js", "assets/a.js"],
    ]);
    expect(() => runGenerateBundle(bundle)).toThrow(
      "Chunk import cycle: assets/a.js -> assets/b.js -> assets/c.js -> assets/a.js",
    );
  });

  it("ignores dynamic-only or external imports missing from the bundle", () => {
    const bundle: Record<string, BundleEntryLike> = {
      "assets/entry.js": { type: "chunk", imports: ["external-dep"] },
    };
    expect(findChunkImportCycles(bundle)).toEqual([]);
    const error = runGenerateBundle(bundle);
    expect(error).not.toHaveBeenCalled();
  });
});
