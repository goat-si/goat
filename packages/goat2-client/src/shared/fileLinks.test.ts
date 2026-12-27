import { describe, expect, it, vi } from "vitest";
import {
  buildFileLinkParentSuffixByPath,
  fileLinkLabel,
  parseFileUrlHref,
  splitFilePathPosition,
  resolvePathLinkTarget,
} from "./fileLinks.ts";
import { trimEndChars, trimStartChars } from "./linearText.ts";
import { seededTextCases } from "./__tests__/seededTextCases.ts";

const ORIGINAL_TRAILING_PATH_SEPARATORS = /[\\/]+$/;
const ORIGINAL_TRAILING_SLASHES = /\/+$/;
const ORIGINAL_LEADING_SLASHES = /^\/+/;

describe("linear path-join trims", () => {
  it("matches the original regexes on fixed and seeded path text", () => {
    const fixed = [
      "",
      "/",
      "////////",
      "\\\\",
      "/repo/src/",
      "C:\\Users\\me\\",
      "C:/Users/me/\\//",
      "\\\\server\\share\\",
      "/유저/🌐///",
    ];
    const random = seededTextCases(0x2345bcde, ["a", "/", "\\", ".", "é", "🌐"]);
    for (const path of [...fixed, ...random]) {
      expect(trimEndChars(path, "/\\"), JSON.stringify(path)).toBe(
        path.replace(ORIGINAL_TRAILING_PATH_SEPARATORS, ""),
      );
      expect(trimEndChars(path, "/"), JSON.stringify(path)).toBe(
        path.replace(ORIGINAL_TRAILING_SLASHES, ""),
      );
      expect(trimStartChars(path, "/"), JSON.stringify(path)).toBe(
        path.replace(ORIGINAL_LEADING_SLASHES, ""),
      );
    }
  });

  it("preserves path resolution with trailing and leading separators", () => {
    expect(resolvePathLinkTarget("src/index.ts", "/repo///")).toBe("/repo/src/index.ts");
    expect(resolvePathLinkTarget("~//src/index.ts", "/Users/me///")).toBe(
      "/Users/me/src/index.ts",
    );
    expect(resolvePathLinkTarget("src/index.ts", "C:\\repo\\\\")).toBe(
      "C:\\repo\\src\\index.ts",
    );
  });

  it("bounds trailing-run work on 65,000-character hostile inputs", () => {
    for (const hostile of ["/".repeat(65_000), "/".repeat(65_000) + "\u0001"]) {
      const meter = { steps: 0 };
      trimEndChars(hostile, "/\\", meter);
      trimStartChars(hostile, "/", meter);
      expect(meter.steps).toBeLessThanOrEqual(hostile.length * 2 + 2);
    }
  });
});

describe("buildFileLinkParentSuffixByPath", () => {
  it.each([
    {
      paths: ["", "/", "index.ts", "/repo/src/index.ts"],
      suffixes: [["/repo/src/index.ts", "repo/src"]],
    },
    { paths: ["/repo/a.ts", "/repo/b.ts", "/repo/a.ts"], suffixes: [] },
    {
      paths: ["/repo/src/index.ts", "/repo/test/index.ts"],
      suffixes: [
        ["/repo/src/index.ts", "repo/src"],
        ["/repo/test/index.ts", "repo/test"],
      ],
    },
    {
      paths: ["/repo/a/src/index.ts", "/repo/b/src/index.ts"],
      suffixes: [
        ["/repo/a/src/index.ts", "a/src"],
        ["/repo/b/src/index.ts", "b/src"],
      ],
    },
    {
      paths: ["/a/pkg/src/index.ts", "/b/pkg/src/index.ts"],
      suffixes: [
        ["/a/pkg/src/index.ts", "a/pkg/src"],
        ["/b/pkg/src/index.ts", "b/pkg/src"],
      ],
    },
    {
      paths: ["src/index.ts", "/repo/src/index.ts"],
      suffixes: [
        ["src/index.ts", "src"],
        ["/repo/src/index.ts", "repo/src"],
      ],
    },
    {
      paths: ["/repo//src/index.ts", "/repo/src/index.ts"],
      suffixes: [
        ["/repo//src/index.ts", "repo/src"],
        ["/repo/src/index.ts", "repo/src"],
      ],
    },
    { paths: [String.raw`C:\repo\src\index.ts`, "C:/repo/src/index.ts"], suffixes: [] },
    {
      paths: [String.raw`C:\repo\src\index.ts`, String.raw`D:\repo\src\index.ts`],
      suffixes: [
        ["C:/repo/src/index.ts", "C:/repo/src"],
        ["D:/repo/src/index.ts", "D:/repo/src"],
      ],
    },
    {
      paths: [String.raw`\\one\share\src\index.ts`, String.raw`\\two\share\src\index.ts`],
      suffixes: [
        ["//one/share/src/index.ts", "one/share/src"],
        ["//two/share/src/index.ts", "two/share/src"],
      ],
    },
  ])("preserves suffixes for $paths", ({ paths, suffixes }) => {
    expect([...buildFileLinkParentSuffixByPath(paths)]).toEqual(suffixes);
  });

  it("bounds suffix construction by path count for a same-basename group", () => {
    const paths = Array.from({ length: 128 }, (_, i) => `/repo/packages/pkg-${i}/src/index.ts`);
    using joins = vi.spyOn(Array.prototype, "join");
    const result = buildFileLinkParentSuffixByPath(paths);
    const suffixConstructions = joins.mock.calls.length;

    expect(result).toEqual(new Map(paths.map((path, i) => [path, `pkg-${i}/src`])));
    // Count work instead of elapsed time so a pairwise scan fails on every machine.
    expect(suffixConstructions).toBeLessThan(paths.length * 20);
  });
});

describe("parseFileUrlHref", () => {
  it.each([
    [
      "file:///D:/Programme/exampleapp/OpenInPicker.tsx#L69",
      "D:/Programme/exampleapp/OpenInPicker.tsx",
      "#L69",
    ],
    ["file://server/share/workspace-image.svg", "\\\\server\\share\\workspace-image.svg", ""],
    ["file://localhost/home/me/notes.md", "/home/me/notes.md", ""],
  ])("parses %s", (href, path, hash) => {
    expect(parseFileUrlHref(href)).toEqual({ path, hash });
  });

  it("keeps percent-encoding so the caller decodes once", () => {
    expect(parseFileUrlHref("file:///Users/alex/project/file%2520name.md")?.path).toBe(
      "/Users/alex/project/file%2520name.md",
    );
    expect(parseFileUrlHref("file:///c%3A/Users/x/shot.png")?.path).toBe("/c%3A/Users/x/shot.png");
  });

  it.each(["https://example.com/a.ts", "file://%", "/Users/alex/a.ts"])("rejects %s", (href) => {
    expect(parseFileUrlHref(href)).toBeNull();
  });
});

describe("splitFilePathPosition", () => {
  it.each([
    ["src/main.ts:12:5", "", { path: "src/main.ts", line: 12, column: 5 }],
    ["src/main.ts", "#L18C2", { path: "src/main.ts", line: 18, column: 2 }],
    ["src/main.ts:3", "#L18C2", { path: "src/main.ts", line: 3 }],
    ["src/main.ts:0", "", { path: "src/main.ts" }],
    ["src/main.ts:42-64", "", { path: "src/main.ts", line: 42, endLine: 64 }],
    ["src/main.ts", "#L42-L64", { path: "src/main.ts", line: 42, endLine: 64 }],
    ["src/main.ts:42-42", "", { path: "src/main.ts", line: 42 }],
  ])("splits %s%s", (path, hash, expected) => {
    expect(splitFilePathPosition(path, hash)).toEqual(expected);
  });
});

describe("resolvePathLinkTarget", () => {
  // regression: #21199 Windows terminal file links resolve against a Windows cwd
  it.each([
    [
      String.raw`src\index.ts:12:7`,
      String.raw`C:\Users\Jane Doe\project`,
      String.raw`C:\Users\Jane Doe\project\src\index.ts:12:7`,
    ],
    [
      String.raw`.\src\index.ts:12`,
      String.raw`\\server\share\project`,
      String.raw`\\server\share\project\.\src\index.ts:12`,
    ],
    ["src/index.ts:12", "/home/jane/project", "/home/jane/project/src/index.ts:12"],
    ["./reports/draft.md:2", "/home/jane/project", "/home/jane/project/reports/draft.md:2"],
    ["./note.txt", "/tmp/photos\\", "/tmp/photos\\/note.txt"],
    ["./note.txt", "/tmp/C:\\files", "/tmp/C:\\files/note.txt"],
    ["~\\note.txt", "/tmp/C:\\files", "/tmp/C:\\files/~\\note.txt"],
  ])("resolves %s using the connected environment cwd %s", (path, cwd, expected) => {
    expect(resolvePathLinkTarget(path, cwd)).toBe(expected);
  });

  it("keeps Windows absolute paths with forward slashes unchanged", () => {
    expect(
      resolvePathLinkTarget("C:/Users/alex/project/src/main.ts:12", "C:\\Users\\alex\\project"),
    ).toBe("C:/Users/alex/project/src/main.ts:12");
  });

  // regression: #19627 Windows home paths match case-insensitively
  it.each([
    ["C:\\users\\alice\\project", "C:\\users\\alice\\notes.md:3"],
    ["C:/uSeRs/alice/project", "C:/uSeRs/alice\\notes.md:3"],
  ])("resolves home paths against the Windows cwd %s", (cwd, expected) => {
    expect(resolvePathLinkTarget("~/notes.md:3", cwd)).toBe(expected);
  });
  it("keeps home paths unchanged when no supported home can be inferred", () => {
    for (const cwd of ["C:/work/project", "/Home/alice/project", "/users/alice/project"]) {
      expect(resolvePathLinkTarget("~/notes.md:3", cwd)).toBe("~/notes.md:3");
    }
  });
});

describe("fileLinkLabel", () => {
  it.each([
    [{ path: "/repo/src/http.ts", line: 42, column: 7 }, "http.ts · L42:C7"],
    [{ path: "/repo/src/http.ts", line: 42, endLine: 64 }, "http.ts · L42–64"],
    // macOS file names can be NFD (decomposed Hangul jamo); the label shows composed syllables.
    [{ path: "/repo/\u1109\u1175\u110b\u1161\u11ab" }, "\uc2dc\uc548"],
  ])("labels %o", (file, label) => {
    expect(fileLinkLabel(file, new Map())).toBe(label);
  });

  it("composes an NFD parent-folder suffix", () => {
    const path = "/repo/\u1109\u1175\u110b\u1161\u11ab/a.txt";
    expect(
      fileLinkLabel({ path }, buildFileLinkParentSuffixByPath([path, "/repo/other/a.txt"])),
    ).toBe("a.txt · repo/\uc2dc\uc548");
  });
});
