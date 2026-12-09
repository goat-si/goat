// clipboardPath.ts: Windows and POSIX host paths, the default host path, edge shapes of drive and UNC paths, and a
// parity sweep against GOAT 1's formatFilePathForClipboard (packages/v1/client-runtime/src/mediaActions.ts).
import * as v1 from "@goat/client-runtime/media-actions";
import { describe, expect, it } from "vitest";
import { formatFilePathForClipboard } from "./clipboardPath";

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

describe("parity with GOAT 1", () => {
  const paths = ["", "a", "a/b", "./a/b", "a\\b/c", "/abs/a", "C:/x/y", "~/x", "a//b", "a/b/"];
  const hosts = ["", "C:", "c:\\", "Z:/", "C:x", "CC:/", "1:/", "\\\\", "\\\\host\\share", "\\host", "//host/share", "/", "/home/x", "x", " C:/", "é:/", "C:\\x"];

  it("matches for every path and host path pair, and with the default host path", () => {
    let compared = 0;
    for (const path of [...paths, ...hosts]) {
      expect(formatFilePathForClipboard(path)).toBe(v1.formatFilePathForClipboard(path));
      compared += 1;
      for (const hostPath of hosts) {
        expect(formatFilePathForClipboard(path, hostPath)).toBe(v1.formatFilePathForClipboard(path, hostPath));
        compared += 1;
      }
    }
    expect(compared).toBe((paths.length + hosts.length) * (1 + hosts.length));
  });
});
