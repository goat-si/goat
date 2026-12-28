import { describe, expect, it } from "vitest";
import { workspaceRelativeFilePath } from "./path.ts";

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
});
