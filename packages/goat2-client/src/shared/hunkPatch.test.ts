import { describe, expect, it } from "vitest";

import {
  buildHunkPatch,
  HunkPatchError,
  type HunkPatchHunk,
} from "./hunkPatch.ts";

const twoLineChange: HunkPatchHunk = {
  oldStart: 10,
  newStart: 10,
  header: "function main() {",
  lines: [
    { kind: "context", text: "  const a = 1;" },
    { kind: "deletion", text: "  const b = 2;" },
    { kind: "addition", text: "  const b = 3;" },
    { kind: "addition", text: "  const c = 4;" },
    { kind: "context", text: "  return a + b;" },
  ],
};

describe("buildHunkPatch", () => {
  it("writes a standalone single-hunk patch git apply accepts", () => {
    expect(buildHunkPatch({ path: "src/main.ts" }, twoLineChange)).toBe(
      [
        "diff --git a/src/main.ts b/src/main.ts",
        "--- a/src/main.ts",
        "+++ b/src/main.ts",
        "@@ -10,3 +10,4 @@ function main() {",
        "   const a = 1;",
        "-  const b = 2;",
        "+  const b = 3;",
        "+  const c = 4;",
        "   return a + b;",
        "",
      ].join("\n"),
    );
  });

  it("keeps carriage returns inside line text", () => {
    const patch = buildHunkPatch(
      { path: "win.txt" },
      { oldStart: 1, newStart: 1, lines: [{ kind: "deletion", text: "a\r" }, { kind: "addition", text: "b\r" }] },
    );
    expect(patch).toContain("-a\r\n+b\r\n");
  });

  it("refuses hunks without a change and unsafe paths", () => {
    const contextOnly: HunkPatchHunk = { oldStart: 1, newStart: 1, lines: [{ kind: "context", text: "x" }] };
    expect(() => buildHunkPatch({ path: "a.txt" }, contextOnly)).toThrow(HunkPatchError);
    for (const path of ["", "/etc/passwd", "C:/x.txt", "a/../../b", "..", ".git/config", "a\nb", "a\tb", "a\\b"]) {
      expect(() => buildHunkPatch({ path }, twoLineChange), path).toThrow(HunkPatchError);
    }
    expect(() => buildHunkPatch({ path: "ok.ts", previousPath: "../escape.ts" }, twoLineChange)).toThrow(HunkPatchError);
  });

  it("refuses line text that would break the patch framing", () => {
    expect(() =>
      buildHunkPatch(
        { path: "a.txt" },
        { oldStart: 1, newStart: 1, lines: [{ kind: "addition", text: "one\ntwo" }] },
      ),
    ).toThrow(HunkPatchError);
  });
});

