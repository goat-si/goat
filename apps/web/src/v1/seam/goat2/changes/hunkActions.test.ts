import { describe, expect, it } from "vitest";
import { getRenderablePatch } from "../../../lib/diffRendering";
import { fileHunkActions, hunkFromFileDiff, hunkPatchFromFileDiff } from "./hunkActions";

const FILE = [
  "diff --git a/src/app.ts b/src/app.ts",
  "index 1111111..2222222 100644",
  "--- a/src/app.ts",
  "+++ b/src/app.ts",
  "@@ -1,5 +1,5 @@ export function main() {",
  " line1",
  "-line2",
  "+LINE2",
  " line3",
  " line4",
  " line5",
  "@@ -14,5 +14,6 @@ export function tail() {",
  " line14",
  " line15",
  " line16",
  "-line17",
  "+LINE17",
  "+added",
  " line18",
  "",
].join("\n");

function parsed(patch: string) {
  const renderable = getRenderablePatch(patch, "hunk-actions-test", { compactPartialHunkOffsets: true });
  if (renderable?.kind !== "files") throw new Error("patch did not parse");
  return renderable.files[0]!;
}

describe("hunk patches from the rendered diff", () => {
  it("rebuilds each hunk exactly as git printed it", () => {
    const file = parsed(FILE);
    expect(file.hunks).toHaveLength(2);
    expect(hunkPatchFromFileDiff(file, 0)).toBe(
      [
        "diff --git a/src/app.ts b/src/app.ts",
        "--- a/src/app.ts",
        "+++ b/src/app.ts",
        "@@ -1,5 +1,5 @@ export function main() {",
        " line1",
        "-line2",
        "+LINE2",
        " line3",
        " line4",
        " line5",
        "",
      ].join("\n"),
    );
    expect(hunkPatchFromFileDiff(file, 1)).toBe(
      [
        "diff --git a/src/app.ts b/src/app.ts",
        "--- a/src/app.ts",
        "+++ b/src/app.ts",
        "@@ -14,5 +14,6 @@ export function tail() {",
        " line14",
        " line15",
        " line16",
        "-line17",
        "+LINE17",
        "+added",
        " line18",
        "",
      ].join("\n"),
    );
    expect(hunkFromFileDiff(file, 2)).toBeNull();
  });

  it("keeps carriage returns and the missing final newline (CRLF file whose last line has no ending)", () => {
    const patch = [
      "diff --git a/win.txt b/win.txt",
      "--- a/win.txt",
      "+++ b/win.txt",
      "@@ -1,2 +1,2 @@",
      " keep\r",
      "-old",
      "\\ No newline at end of file",
      "+new",
      "\\ No newline at end of file",
      "",
    ].join("\n");
    expect(hunkPatchFromFileDiff(parsed(patch), 0)).toBe(patch);
  });

  it("offers hunk actions only for edited files in working-tree and index scopes", () => {
    const file = parsed(FILE);
    expect(fileHunkActions(file, "unstaged")).toEqual(["stage", "revert"]);
    expect(fileHunkActions(file, "staged")).toEqual(["unstage"]);
    expect(fileHunkActions(file, "turn")).toEqual([]);
    expect(fileHunkActions(file, null)).toEqual([]);
    const created = parsed(
      ["diff --git a/new.txt b/new.txt", "new file mode 100644", "--- /dev/null", "+++ b/new.txt", "@@ -0,0 +1 @@", "+x", ""].join("\n"),
    );
    expect(fileHunkActions(created, "unstaged")).toEqual([]);
  });
});
