import { describe, expect, it } from "vitest";
import { fileChangeTargetPaths, findPatchFile, inlineDiffLineCount, resolveFileDiffPreviousPath } from "./fileChangeDiff.ts";

describe("file change diff helpers", () => {
  it("keeps Git filename case for a drive-like directory in a POSIX workspace", () => {
    const files = [{ name: "c:/foo.ts", hunks: [] }];
    expect(findPatchFile(files, "/repo/c:/foo.ts", "/repo")).toBe(files[0]);
    expect(findPatchFile(files, "/repo/C:/foo.ts", "/repo")).toBeNull();
  });
  it("does not show a root file's diff for a reverted Windows file when the drive case differs", () => {
    const files = [{ name: "index.ts", hunks: [] }];
    expect(findPatchFile(files, "c:/repo/src/index.ts", "C:\\repo")).toBeNull();
    expect(findPatchFile(files, "C:\\other\\index.ts", "C:\\repo")).toBe(files[0]);
  });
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
