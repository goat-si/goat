import { describe, expect, it } from "vitest";
import { formatFilePathForClipboard } from "./mediaActions.ts";

describe("formatFilePathForClipboard", () => {
  it.each([
    ["src/app/main.ts", "C:\\work\\repo\\src\\app\\main.ts", "src\\app\\main.ts"],
    ["src/app/main.ts", "c:/work/repo/src/app/main.ts", "src\\app\\main.ts"],
    ["src/app/main.ts", "\\\\server\\share\\repo\\src\\app\\main.ts", "src\\app\\main.ts"],
    ["src/app/main.ts", "C:", "src\\app\\main.ts"],
    ["src/app/main.ts", "/home/jane/repo/src/app/main.ts", "src/app/main.ts"],
    ["src/app/main.ts", "//server/share/main.ts", "src/app/main.ts"],
    ["src/app/main.ts", "C:main.ts", "src/app/main.ts"],
    ["src/app/main.ts", "1:/main.ts", "src/app/main.ts"],
    ["src/app/main.ts", " C:\\main.ts", "src/app/main.ts"],
    ["src/app/main.ts", "", "src/app/main.ts"],
    ["src\\mixed/path.ts", "D:\\repo", "src\\mixed\\path.ts"],
    ["", "C:\\repo", ""],
  ])("copies %j with host path %j as %j", (path, hostPath, expected) => {
    expect(formatFilePathForClipboard(path, hostPath)).toBe(expected);
  });

  it.each([
    ["C:/work/repo/main.ts", "C:\\work\\repo\\main.ts"],
    ["\\\\server\\share/a/b", "\\\\server\\share\\a\\b"],
    ["/home/jane/main.ts", "/home/jane/main.ts"],
    ["src/main.ts", "src/main.ts"],
  ])("uses the path itself as the host path when none is given: %j", (path, expected) => {
    expect(formatFilePathForClipboard(path)).toBe(expected);
  });
});
