import { describe, expect, it } from "vitest";

import {
  buildHunkPatch,
  hunkActionsForScope,
  HunkPatchError,
  undoHunkAction,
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

  it("recounts the header from the lines it writes", () => {
    const patch = buildHunkPatch(
      { path: "a.txt" },
      { oldStart: 1, newStart: 1, lines: [{ kind: "deletion", text: "x" }] },
    );
    expect(patch).toContain("@@ -1,1 +1,0 @@\n-x\n");
  });

  it("names both sides of a renamed file with edits", () => {
    const patch = buildHunkPatch({ path: "new/name.ts", previousPath: "old/name.ts" }, twoLineChange);
    expect(patch.split("\n").slice(0, 3)).toEqual([
      "diff --git a/old/name.ts b/new/name.ts",
      "--- a/old/name.ts",
      "+++ b/new/name.ts",
    ]);
  });

  it("marks a missing final newline after the right side's last line", () => {
    const patch = buildHunkPatch(
      { path: "a.txt" },
      {
        oldStart: 3,
        newStart: 3,
        oldNoNewlineAtEnd: true,
        newNoNewlineAtEnd: true,
        lines: [
          { kind: "context", text: "keep" },
          { kind: "deletion", text: "old last" },
          { kind: "addition", text: "new last" },
        ],
      },
    );
    expect(patch).toBe(
      [
        "diff --git a/a.txt b/a.txt",
        "--- a/a.txt",
        "+++ b/a.txt",
        "@@ -3,2 +3,2 @@",
        " keep",
        "-old last",
        "\\ No newline at end of file",
        "+new last",
        "\\ No newline at end of file",
        "",
      ].join("\n"),
    );
  });

  it("writes one marker when the shared last context line has no newline", () => {
    const patch = buildHunkPatch(
      { path: "a.txt" },
      {
        oldStart: 1,
        newStart: 1,
        oldNoNewlineAtEnd: true,
        newNoNewlineAtEnd: true,
        lines: [
          { kind: "addition", text: "first" },
          { kind: "context", text: "tail" },
        ],
      },
    );
    expect(patch.endsWith(" tail\n\\ No newline at end of file\n")).toBe(true);
    expect(patch.match(/No newline/g)).toHaveLength(1);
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

describe("hunk actions", () => {
  it("offers stage and revert for working-tree scopes and unstage for the index", () => {
    expect(hunkActionsForScope("unstaged")).toEqual(["stage", "revert"]);
    expect(hunkActionsForScope("uncommitted")).toEqual(["stage", "revert"]);
    expect(hunkActionsForScope("staged")).toEqual(["unstage"]);
    for (const scope of ["turn", "thread", "branch", "commit", "pr", "tool-call", "anything"]) {
      expect(hunkActionsForScope(scope)).toEqual([]);
    }
  });

  it("pairs every action with the action that undoes it", () => {
    expect(undoHunkAction("stage")).toBe("unstage");
    expect(undoHunkAction("unstage")).toBe("stage");
    expect(undoHunkAction("revert")).toBe("reapply");
    expect(undoHunkAction("reapply")).toBe("revert");
  });
});

