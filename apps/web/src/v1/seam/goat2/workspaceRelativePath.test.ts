// workspaceRelativePath.ts: exact cases (POSIX, Windows drive, UNC, /C:/ file URL form, case folding, "..") and a
// parity sweep comparing the local copy with GOAT 1's packages/v1/shared/src/path.ts over generated path pairs.
import { workspaceRelativeFilePath as v1WorkspaceRelativeFilePath } from "@goat/shared/path";
import { describe, expect, it } from "vitest";
import { workspaceRelativeFilePath } from "./workspaceRelativePath";

describe("workspaceRelativeFilePath", () => {
  it("returns the path below a POSIX root and '.' for the root itself", () => {
    expect(workspaceRelativeFilePath("/repo/src/a.ts", "/repo")).toBe("src/a.ts");
    expect(workspaceRelativeFilePath("/repo/src/a.ts", "/repo/")).toBe("src/a.ts");
    expect(workspaceRelativeFilePath("/repo", "/repo")).toBe(".");
    expect(workspaceRelativeFilePath("/repo/", "/repo")).toBe(".");
  });

  it("returns null without a root, outside it, for a sibling prefix and when '..' climbs out", () => {
    expect(workspaceRelativeFilePath("/repo/a.ts", null)).toBeNull();
    expect(workspaceRelativeFilePath("/repo/a.ts", undefined)).toBeNull();
    expect(workspaceRelativeFilePath("/repo/a.ts", "")).toBeNull();
    expect(workspaceRelativeFilePath("/other/a.ts", "/repo")).toBeNull();
    expect(workspaceRelativeFilePath("/repository/a.ts", "/repo")).toBeNull();
    expect(workspaceRelativeFilePath("/repo/../x", "/repo")).toBeNull();
    expect(workspaceRelativeFilePath("/repo/src/../../x", "/repo")).toBeNull();
    expect(workspaceRelativeFilePath("/repo/src/../x", "/repo")).toBe("src/../x");
  });

  it("keeps POSIX roots case-sensitive", () => {
    expect(workspaceRelativeFilePath("/Repo/a.ts", "/repo")).toBeNull();
  });

  it("folds case and separators under a Windows drive or UNC root, keeping the path's own case", () => {
    expect(workspaceRelativeFilePath("C:\\Repo\\Src\\A.ts", "c:\\repo")).toBe("Src/A.ts");
    expect(workspaceRelativeFilePath("c:/repo/src", "C:\\Repo\\")).toBe("src");
    expect(workspaceRelativeFilePath("/C:/repo/a.ts", "C:/repo")).toBe("a.ts");
    expect(workspaceRelativeFilePath("C:\\repo\\a.ts", "/C:/repo")).toBe("a.ts");
    expect(workspaceRelativeFilePath("\\\\server\\share\\Dir\\f.txt", "\\\\SERVER\\share")).toBe("Dir/f.txt");
    expect(workspaceRelativeFilePath("\\\\server\\share\\f.txt", "//server/share")).toBe("f.txt");
    expect(workspaceRelativeFilePath("C:\\repo\\..\\x", "C:\\repo")).toBeNull();
  });

  it("matches GOAT 1 over generated path and root pairs", () => {
    const roots = ["", "/", "/repo", "/repo/", "/Repo", "C:\\repo", "c:/Repo/", "C:", "/C:/repo", "\\\\srv\\share", "//srv/share", "\\\\srv\\share\\", "~/repo", "repo"];
    const heads = ["/repo", "/Repo", "/repository", "C:\\repo", "c:/REPO", "/C:/repo", "/c:\\repo", "\\\\srv\\share", "\\\\SRV\\Share", "//srv/share", "~/repo", "repo", ""];
    const tails = ["", "/", "\\", "/a.ts", "\\a.ts", "/src/../a", "/src/../../a", "/./a", "/../a", "//a", "/a/", "/Ä/ß.md", "\\src\\..\\b"];
    let seed = 0x9e3779b9;
    const next = () => { seed = (seed * 1664525 + 1013904223) >>> 0; return seed; };
    let compared = 0;
    for (const root of roots) for (const head of heads) for (const tail of tails) {
      const path = head + tail;
      expect(workspaceRelativeFilePath(path, root), JSON.stringify([path, root])).toBe(v1WorkspaceRelativeFilePath(path, root));
      compared++;
    }
    for (let i = 0; i < 2000; i++) {
      const root = roots[next() % roots.length]!;
      const path = heads[next() % heads.length]! + tails[next() % tails.length]! + tails[next() % tails.length]!;
      expect(workspaceRelativeFilePath(path, root), JSON.stringify([path, root])).toBe(v1WorkspaceRelativeFilePath(path, root));
      compared++;
    }
    expect(compared).toBe(roots.length * heads.length * tails.length + 2000);
  });
});
