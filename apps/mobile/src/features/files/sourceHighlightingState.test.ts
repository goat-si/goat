import { AsyncResult, AtomRegistry } from "effect/reactivity";
import { describe, expect, it, vi } from "vite-plus/test";

const lexer = vi.hoisted(() => ({ calls: [] as number[] }));
vi.mock("expo", async () => {
  const { createWasmHighlightsModule } = await import("../../lib/highlights.testing");
  const highlights = createWasmHighlightsModule();
  return {
    requireOptionalNativeModule: () => ({
      tokenize(source: string, language: number) {
        lexer.calls.push(source.length);
        return highlights.tokenize(source, language);
      },
    }),
  };
});

import { sourceHighlightAtom } from "./sourceHighlightingState";

// The largest file one workspace read returns (WORKSPACE_FILE_CONTENTS_MAX_BYTES).
const LARGEST_READ = 1024 * 1024;

const sourceOf = (characters: number) => {
  const line = "export const value = compute(1, 2);\n";
  return line.repeat(Math.ceil(characters / line.length)).slice(0, characters);
};

describe("sourceHighlightAtom", () => {
  it("colours a file within the limit", () => {
    lexer.calls.length = 0;
    const registry = AtomRegistry.make();
    const result = registry.get(
      sourceHighlightAtom({ path: "small.ts", contents: sourceOf(4_000), theme: "dark" }),
    );
    expect(AsyncResult.isSuccess(result)).toBe(true);
    expect(lexer.calls).toEqual([4_000]);
  });

  // Opening a file highlights it synchronously on the JS thread: a 1 MiB file is ~200k token
  // objects plus a 10 MB tokens JSON for the native view, a long freeze on Hermes. The preload
  // already skipped files this large; opening one directly must skip them too.
  it("leaves a file over the limit plain without lexing it on the JS thread", () => {
    lexer.calls.length = 0;
    const registry = AtomRegistry.make();
    const result = registry.get(
      sourceHighlightAtom({
        path: "large.ts",
        contents: sourceOf(LARGEST_READ),
        theme: "dark",
      }),
    );
    expect(AsyncResult.isFailure(result)).toBe(true);
    expect(lexer.calls).toEqual([]);
  });
});
