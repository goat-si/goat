import { describe, expect, it } from "vitest";
import {
  workspaceRelativeFilePath,
  fileBasename,
  isAbsolutePath,
  isWindowsAbsolutePath,
  msysDrivePathToWindows,
  newProjectFolderName,
  normalizeProjectPathForComparison,
  normalizeProjectPathForDispatch,
  resolvePastedPath,
  resolveWorkspaceFilePath,
  toWindowsHostPath,
  quotedPathAtEnd,
} from "./path.ts";
import { trimEndChars } from "./linearText.ts";
import { seededTextCases } from "./linearTextTestUtils.ts";

const ORIGINAL_DISPATCH_SLASHES = /\/+$/g;
const ORIGINAL_DISPATCH_SEPARATORS = /[\\/]+$/g;
const ORIGINAL_MSYS_BACKSLASHES = /\\+$/u;
const ORIGINAL_BASENAME_SEPARATORS = /[/\\]+$/;
const ORIGINAL_ROOT_SLASHES = /\/+$/;
const ORIGINAL_COMPARE_SLASHES = /\/+$/;
const ORIGINAL_QUOTED_PATH_AT_END = /(?:'((?:[^']|'\\'')+)'|"([^"]+)")\s*$/;
const ORIGINAL_RESOLVE_SEPARATORS = /[/\\]+$/;
const ORIGINAL_RESOLVE_SLASHES = /\/+$/;

function originalFileBasename(path: string): string {
  const trimmed = path.replace(ORIGINAL_BASENAME_SEPARATORS, "");
  if (trimmed.length === 0) return path;
  const separatorIndex = Math.max(trimmed.lastIndexOf("/"), trimmed.lastIndexOf("\\"));
  return separatorIndex >= 0 ? trimmed.slice(separatorIndex + 1) : trimmed;
}

function originalNormalizeProjectPathForDispatch(value: string): string {
  const trimmedValue = value.trim();
  if (
    trimmedValue.length === 0 ||
    trimmedValue === "/" ||
    trimmedValue === "\\" ||
    /^[a-zA-Z]:[/\\]$/.test(trimmedValue)
  ) {
    return trimmedValue;
  }
  const trimmed = trimmedValue.startsWith("/")
    ? trimmedValue.replace(ORIGINAL_DISPATCH_SLASHES, "")
    : trimmedValue.replace(ORIGINAL_DISPATCH_SEPARATORS, "");
  if (trimmed.length === 0) return trimmedValue;
  return /^[a-zA-Z]:$/.test(trimmed) ? `${trimmed}\\` : trimmed;
}

function originalQuotedPathAtEnd(text: string) {
  const match = ORIGINAL_QUOTED_PATH_AT_END.exec(text);
  return match === null
    ? null
    : {
        index: match.index,
        match: match[0],
        singleQuoted: match[1],
        doubleQuoted: match[2],
      };
}

function originalResolveWorkspaceFilePath(path: string, workspaceRoot: string): string {
  if (isAbsolutePath(path) || path.startsWith("~/") || path.startsWith("~\\")) return path;
  const isWindows = isWindowsAbsolutePath(workspaceRoot);
  const base = workspaceRoot.replace(
    isWindows ? ORIGINAL_RESOLVE_SEPARATORS : ORIGINAL_RESOLVE_SLASHES,
    "",
  );
  return isWindows ? `${base}\\${path.replaceAll("/", "\\")}` : `${base}/${path}`;
}

describe("linear path regex replacements", () => {
  const fixed = [
    "",
    "/",
    "////",
    "\\",
    "C:",
    "C:/",
    "C:\\",
    "C:/repo/\\//",
    "/repo/src///",
    "\\\\server\\share\\",
    "/문서/🌐///",
    "'/Users/me/My Code'\n",
    "'/Users/me/Bob'\\''s Work'",
    '"C:\\Users\\me\\My Code"\u2003',
    "''",
    "'\\''",
    "''\\''''",
  ];
  const random = seededTextCases(0xef012345, [
    "C",
    ":",
    "a",
    "/",
    "\\",
    "'",
    '"',
    " ",
    "\n",
    "\u2003",
    ".",
    "é",
    "🌐",
  ]);

  it("matches every original trailing-run regex on fixed and seeded paths", () => {
    for (const path of [...fixed, ...random]) {
      expect(normalizeProjectPathForDispatch(path), JSON.stringify(path)).toBe(
        originalNormalizeProjectPathForDispatch(path),
      );
      expect(fileBasename(path), JSON.stringify(path)).toBe(originalFileBasename(path));
      expect(trimEndChars(path, "\\"), JSON.stringify(path)).toBe(
        path.replace(ORIGINAL_MSYS_BACKSLASHES, ""),
      );
      expect(trimEndChars(path, "/"), JSON.stringify(path)).toBe(
        path.replace(ORIGINAL_ROOT_SLASHES, ""),
      );
      expect(trimEndChars(path, "/"), JSON.stringify(path)).toBe(
        path.replace(ORIGINAL_COMPARE_SLASHES, ""),
      );
      for (const root of fixed) {
        expect(resolveWorkspaceFilePath(path, root), `${JSON.stringify(path)} in ${JSON.stringify(root)}`).toBe(
          originalResolveWorkspaceFilePath(path, root),
        );
      }
    }
  });

  it("matches the original quoted-path match, captures, and index", () => {
    for (const text of [...fixed, ...random]) {
      expect(quotedPathAtEnd(text), JSON.stringify(text)).toEqual(originalQuotedPathAtEnd(text));
    }
  });

  it("bounds trailing-run scans on 65,000-character hostile paths", () => {
    for (const hostile of ["/".repeat(65_000), "/".repeat(65_000) + "\u0001"]) {
      const meter = { steps: 0 };
      trimEndChars(hostile, "/\\", meter);
      trimEndChars(hostile, "/", meter);
      expect(meter.steps).toBeLessThanOrEqual(hostile.length * 2 + 2);
    }
  });

  it("bounds quoted-path scans on 65,000-character hostile inputs", () => {
    const cases = [
      "'" + "'\\''".repeat(16_249) + "x'",
      '"' + "a".repeat(65_000) + '"',
      "'" + "a".repeat(65_000) + "\u0001",
    ];
    for (const hostile of cases) {
      const meter = { steps: 0 };
      quotedPathAtEnd(hostile, meter);
      expect(meter.steps).toBeLessThanOrEqual(hostile.length * 2 + 2);
    }
  });
});

describe("Windows host paths", () => {
  it.each([
    ["/c/Users/x", "C:\\Users\\x"],
    ["/C/Users/x/", "C:\\Users\\x"],
    ["/c", "C:\\"],
    ["/c/", "C:\\"],
    ["/cygdrive/d/a b", "D:\\a b"],
    ["/cygdrive/d", "D:\\"],
    ["C:/Users/x", "C:\\Users\\x"],
    ["c:\\Users\\x\\", "C:\\Users\\x"],
    ["C:\\", "C:\\"],
    ["\\\\server\\share", "\\\\server\\share"],
    ["/tmp/x", "/tmp/x"],
    ["/cygdrive", "/cygdrive"],
    ["/cd/x", "/cd/x"],
  ])("toWindowsHostPath(%j) is %j", (input, expected) => {
    expect(toWindowsHostPath(input)).toBe(expected);
  });

  it("recognizes only drive mounts as MSYS drive paths", () => {
    expect(msysDrivePathToWindows("/home/x")).toBeNull();
    expect(msysDrivePathToWindows("C:\\x")).toBeNull();
    expect(msysDrivePathToWindows("relative/c/x")).toBeNull();
  });
});

describe("path helpers", () => {
  it("folds Vietnamese d-stroke and German sharp s in project names", () => {
    expect(newProjectFolderName("Đường Straße")).toBe("duong-strasse");
  });

  // regression: #17923 literal colons in names are kept, not parsed as positions
  it.each([
    ["report:123", "/workspace", "/workspace/report:123"],
    ["src/file", "C:\\Workspace\\", "C:\\Workspace\\src\\file"],
    ["~/report:123", "/workspace", "~/report:123"],
    ["note.txt", "/tmp/photos\\", "/tmp/photos\\/note.txt"],
  ])("resolves literal path %s within %s", (path, root, expected) => {
    expect(resolveWorkspaceFilePath(path, root)).toBe(expected);
  });

  it("normalizes a bare Windows drive root the same as one with a trailing separator", () => {
    expect(normalizeProjectPathForDispatch("C:")).toBe("C:\\");
    expect(normalizeProjectPathForComparison("C:")).toBe("c:\\");
    expect(normalizeProjectPathForComparison("C:")).toBe(normalizeProjectPathForComparison("C:\\"));
    expect(normalizeProjectPathForComparison("C:")).toBe(normalizeProjectPathForComparison("C:/"));
    expect(normalizeProjectPathForDispatch("C:\\repo\\")).toBe("C:\\repo");
  });

  it("names a new project's folder from any typed name", () => {
    expect(newProjectFolderName("Pinball Stats")).toBe("pinball-stats");
    expect(newProjectFolderName("  Café & Crème!  ")).toBe("cafe-creme");
    expect(newProjectFolderName("Đặt tên dự án")).toBe("dat-ten-du-an");
    expect(newProjectFolderName("Straßenbahn GROẞ")).toBe("strassenbahn-gross");
    expect(newProjectFolderName("Łódź sklep")).toBe("lodz-sklep");
    expect(newProjectFolderName("Øl på Þingvellir ı")).toBe("ol-pa-thingvellir-i");
    expect(newProjectFolderName("Aŉa")).toBe("ana");
    expect(newProjectFolderName("../../etc")).toBe("etc");
    expect(newProjectFolderName("🎱🎱")).toBe("project");
    expect(newProjectFolderName(`${"a".repeat(63)} b`)).toBe("a".repeat(63));
    expect(newProjectFolderName("Con")).toBe("con-project");
    expect(newProjectFolderName("LPT1")).toBe("lpt1-project");
    expect(newProjectFolderName("console")).toBe("console");
  });
});

describe("resolvePastedPath", () => {
  it.each([
    ["Finder, a space", "", "'/Users/me/Monarch Money'", "/Users/me/Monarch Money"],
    ["Finder, an apostrophe", "", "/Users/me/Bob\\'s\\ Stuff", "/Users/me/Bob's Stuff"],
    ["Finder, a backslash", "", "/Users/me/a\\\\\\ b", "/Users/me/a\\ b"],
    [
      "Finder, apostrophes around a name",
      "",
      "/Users/me/\\'My\\ Folder\\'",
      "/Users/me/'My Folder'",
    ],
    ["Explorer, a drive", "", '"C:\\Users\\me\\My Code"', "C:\\Users\\me\\My Code"],
    ["Explorer, a share", "", '"\\\\host\\share\\My Code"', "\\\\host\\share\\My Code"],
    ["an apostrophe in double quotes", "", '"/Users/me/Bob\'s Stuff"', "/Users/me/Bob's Stuff"],
    ["a shell, home-relative", "", "~/Bob\\'s\\ Stuff", "~/Bob's Stuff"],
    ["surrounding whitespace", "", "  '/Users/me/My Code'\n", "/Users/me/My Code"],
    ["over a selection", "/Users/me/old", "'/Users/me/My Code'", "/Users/me/My Code"],
    ["after a prefilled folder", "~/", "~/'/Users/me/My Code'", "/Users/me/My Code"],
    ["plain, after a prefilled folder", "~/", "~//Users/me/code", "/Users/me/code"],
    ["backslash home, after a folder", "~/", "~/~\\folder\\ child", "~/~\\folder\\ child"],
    ["after a Windows folder", "C:\\Users\\", 'C:\\Users\\"D:\\My Code"', "D:\\My Code"],
    ["a shell's quoted apostrophe", "", "'/Users/me/Bob'\\''s Work'", "/Users/me/Bob's Work"],
    ["after a clone destination", "~/code/repo", "~/code/repo'/a b'", "/a b"],
    ["over part of the box", "~/code/old", "~/code/'/a b'", "/a b"],
  ])("reads the path copied from %s", (_source, previous, next, expected) => {
    expect(resolvePastedPath(previous, next)).toBe(expected);
  });

  it.each([
    ["typing a separator", "/Users/me", "/Users/me/"],
    ["typing a separator after a folder", "~/", "~//"],
    ["typing a trailing space", "/Users/My", "/Users/My "],
    ["deleting", "/Users/me/", "/Users/me"],
    ["pasting a relative folder", "~/", "~/Documents/code"],
    ["a longer path over a selection", "/Users/me", "/Users/me/code"],
    ["a longer path after a folder", "/Users/me/", "/Users/me/code"],
    ["quoted text that is no path", "", "'hello world'"],
    ["a quoted relative path", "", "'code/my app'"],
    ["a search ending in a quoted path", "", "find '/tmp/repo'"],
    ["a quote left open", "", "'/Users/me/My Code"],
    ["a quote inside the quotes", "", "'/Users/me/it's here'"],
    ["Windows separators", "", "C:\\Users\\me\\code"],
    ["a Windows dot folder", "", "C:\\Users\\me\\.config"],
    ["a Windows dot folder below home", "", "~/code\\.vscode"],
    ["a share", "", "\\\\host\\share\\code"],
    ["a backslash before a letter", "", "/Users/me/a\\b"],
  ])("keeps %s", (_case, previous, next) => {
    expect(resolvePastedPath(previous, next)).toBe(next);
  });

  it.each(["/Users/me/a\\ b", "~/code\\.vscode", "'/Users/me/My Code'"])(
    "leaves %s typed one character at a time",
    (typed) => {
      const box = [...typed].reduce((text, char) => resolvePastedPath(text, text + char), "");
      expect(box).toBe(typed);
    },
  );
});

describe("workspaceRelativeFilePath", () => {
  // regression: #9309 POSIX paths compare case-sensitively, Windows paths do not
  it.each([
    ["/Repo/Project/src/main.ts", "/repo/project", null],
    ["C:/USERS/mike/exampleapp/main.ts", "c:/users/MIKE/exampleapp", "main.ts"],
    ["/repo/project-two/a.ts", "/repo/project", null],
    // regression: #16354 a `..` that leaves the root is a host path, not a workspace path
    ["/repo/project/../other/notes.md", "/repo/project", null],
    ["C:\\repo\\project\\src\\..\\..\\notes.md", "C:\\repo\\project", null],
    ["/repo/project/docs/a/../b.md", "/repo/project", "docs/a/../b.md"],
    ["/repo/a\\b.txt", "/repo", "a\\b.txt"],
    ["/repo/a/b.txt", "/repo", "a/b.txt"],
    ["/repo/a\\", "/repo", "a\\"],
    ["/repo/..\\notes.md", "/repo", "..\\notes.md"],
    ["/repo/a\\/../../notes.md", "/repo", null],
    ["/repo\\project/a.txt", "/repo\\project/", "a.txt"],
    ["/repo/project/a.txt", "/repo\\project", null],
    ["/repo\\project/a.txt", "/repo/project", null],
    ["C:\\Repo\\src\\main.ts", "c:/repo/", "src/main.ts"],
    ["/C:/Repo/src/main.ts", "c:\\repo", "src/main.ts"],
    ["C:\\Repo\\src\\main.ts", "/c:/repo", "src/main.ts"],
    ["\\\\SERVER\\Share\\Repo\\src\\main.ts", "\\\\server\\share\\repo", "src/main.ts"],
    ["\\\\SERVER\\Share\\Repo\\src\\main.ts", "//server/share/repo", "src/main.ts"],
    ["//server/share/a\\b.txt", "//server/share", "a\\b.txt"],
    ["\\\\server\\share\\repo\\..\\notes.md", "\\\\server\\share\\repo", null],
  ])("relates %s to %s", (path, workspaceRoot, relativePath) => {
    expect(workspaceRelativeFilePath(path, workspaceRoot)).toBe(relativePath);
  });
});
