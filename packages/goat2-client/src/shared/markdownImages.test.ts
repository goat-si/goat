import { describe, expect, it } from "vitest";

import { classifyMarkdownImageSource } from "./markdownImages.ts";
import { trimEndChars, trimStartChars } from "./linearText.ts";
import { seededTextCases } from "./__tests__/seededTextCases.ts";

const ORIGINAL_TRAILING_SEPARATORS = /[\\/]+$/;
const ORIGINAL_LEADING_SEPARATORS = /^[\\/]+/;

describe("linear Markdown image path trims", () => {
  it("matches the original regexes on fixed and seeded inputs", () => {
    const fixed = [
      "",
      "/",
      "\\",
      "////",
      "/repo///",
      "C:\\work\\",
      "C:/work/\\",
      "\\\\server\\share\\",
      "이미지/🌐///",
    ];
    const random = seededTextCases(0x3456cdef, ["a", "/", "\\", ".", "é", "🌐"]);
    for (const path of [...fixed, ...random]) {
      expect(trimEndChars(path, "/\\"), JSON.stringify(path)).toBe(
        path.replace(ORIGINAL_TRAILING_SEPARATORS, ""),
      );
      expect(trimStartChars(path, "/\\"), JSON.stringify(path)).toBe(
        path.replace(ORIGINAL_LEADING_SEPARATORS, ""),
      );
    }
  });

  it("preserves workspace joins at separator edges", () => {
    expect(classifyMarkdownImageSource("images/a.png", "/repo///")).toEqual({
      _tag: "WorkspaceFile",
      path: "/repo/images/a.png",
      relative: true,
    });
    expect(classifyMarkdownImageSource("images\\a.png", "C:\\repo\\\\")).toEqual({
      _tag: "WorkspaceFile",
      path: "C:\\repo\\images\\a.png",
      relative: true,
    });
  });

  it("bounds work on a 65,000-character hostile separator run", () => {
    for (const hostile of ["/".repeat(65_000), "/".repeat(65_000) + "\u0001"]) {
      const meter = { steps: 0 };
      trimEndChars(hostile, "/\\", meter);
      trimStartChars(hostile, "/\\", meter);
      expect(meter.steps).toBeLessThanOrEqual(hostile.length * 2 + 2);
    }
  });
});

describe("classifyMarkdownImageSource", () => {
  it.each([
    ["images/result.png", "/workspace/project", "/workspace/project/images/result.png"],
    [
      "images\\result.png",
      "C:\\Users\\dara\\project",
      "C:\\Users\\dara\\project\\images\\result.png",
    ],
    ["file:///workspace/project/image%20one.png", null, "/workspace/project/image one.png"],
    ["file://server/share/image.png", "\\\\server\\share", "\\\\server\\share\\image.png"],
  ])("maps %s to a workspace file", (source, workspaceRoot, path) => {
    expect(classifyMarkdownImageSource(source, workspaceRoot)).toEqual({
      _tag: "WorkspaceFile",
      path,
      ...(source.startsWith("file:") ? {} : { relative: true }),
    });
  });

  it.each(["image.png", "javascript:alert(1)", "file://%"])(
    "blocks unsupported or unresolved source %s",
    (source) => {
      expect(classifyMarkdownImageSource(source)).toEqual({ _tag: "Blocked" });
    },
  );

  // Loading these makes Windows send the user's NTLM credentials to the named host.
  it.each([
    "file://attacker.test/share/cat.jpg",
    "\\\\attacker.test\\share\\cat.jpg",
    "/\\attacker.test\\share\\cat.jpg",
    "file:/%5Cattacker.test%5Cshare%5Ccat.jpg",
    "\\\\server\\other\\cat.jpg",
  ])("blocks network path %s outside the project", (source) => {
    expect(classifyMarkdownImageSource(source, "\\\\server\\share\\project")).toEqual({
      _tag: "Blocked",
    });
  });
});
