import { describe, expect, it } from "vitest";
import { fileChangeTargetPaths, findPatchFile, inlineDiffLineCount, resolveFileDiffPreviousPath } from "./fileChangeDiff.ts";

describe("file change diff helpers", () => {
  it("counts displayed hunk lines and deduplicates changed paths", () => {
    expect(inlineDiffLineCount({ hunks: [{ unifiedLineCount: 3 }, { unifiedLineCount: 4 }] })).toBe(7);
    expect(fileChangeTargetPaths({ fileName: "fallback", changes: [{ path: "a" }, { path: "a" }] })).toEqual(["a"]);
    expect(fileChangeTargetPaths({ fileName: "fallback" })).toEqual(["fallback"]);
  });
  it("matches paths relative to the workspace and preserves the selected file", () => {
    const files = [{ name: "index.ts", hunks: [] }, { name: "src/index.ts", prevName: "src/old.ts", hunks: [] }];
    expect(findPatchFile(files, "/repo/src/index.ts", "/repo")).toBe(files[1]);
    expect(findPatchFile(files, "/repo/src/old.ts", "/repo")).toBe(files[1]);
    expect(resolveFileDiffPreviousPath(files[1]!)).toBe("src/old.ts");
  });
});
