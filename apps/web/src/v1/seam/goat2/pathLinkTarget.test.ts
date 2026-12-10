// pathLinkTarget.ts: GOAT 1's cases (packages/v1/shared/src/fileLinks.test.ts), exact output for position suffixes,
// home folders and separators, and a parity sweep comparing the local copy with the GOAT 1 module.
import * as v1 from "@goat/shared/fileLinks";
import * as sharedPath from "@goat2/client/path";
import { describe, expect, it } from "vitest";
import { isWindowsAbsolutePath, resolvePathLinkTarget } from "./pathLinkTarget";

describe("absolute path classification", () => {
  it("is @goat2/client's rule, not a web copy", () => {
    expect(isWindowsAbsolutePath).toBe(sharedPath.isWindowsAbsolutePath);
  });
});

describe("resolvePathLinkTarget", () => {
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
  ])("resolves %s using the connected environment cwd %s (GOAT 1 case)", (path, cwd, expected) => {
    expect(resolvePathLinkTarget(path, cwd)).toBe(expected);
  });

  it("keeps Windows absolute paths with forward slashes unchanged (GOAT 1 case)", () => {
    expect(resolvePathLinkTarget("C:/Users/alex/project/src/main.ts:12", "C:\\Users\\alex\\project")).toBe(
      "C:/Users/alex/project/src/main.ts:12",
    );
  });

  it.each([
    ["C:\\users\\alice\\project", "C:\\users\\alice\\notes.md:3"],
    ["C:/uSeRs/alice/project", "C:/uSeRs/alice\\notes.md:3"],
  ])("resolves home paths against the Windows cwd %s (GOAT 1 case)", (cwd, expected) => {
    expect(resolvePathLinkTarget("~/notes.md:3", cwd)).toBe(expected);
  });

  it("keeps home paths unchanged when no supported home can be inferred (GOAT 1 case)", () => {
    for (const cwd of ["C:/work/project", "/Home/alice/project", "/users/alice/project"]) {
      expect(resolvePathLinkTarget("~/notes.md:3", cwd)).toBe("~/notes.md:3");
    }
  });

  it("expands ~/ against macOS and Linux home folders", () => {
    expect(resolvePathLinkTarget("~/notes.md", "/Users/jane/work/repo")).toBe("/Users/jane/notes.md");
    expect(resolvePathLinkTarget("~/a/b.ts:4:2", "/home/jane/repo")).toBe("/home/jane/a/b.ts:4:2");
    expect(resolvePathLinkTarget("~\\notes.md", "/Users/jane/repo")).toBe("/Users/jane/repo/~\\notes.md");
  });

  it("keeps the line and column, drops a range end and a zero line", () => {
    expect(resolvePathLinkTarget("a.ts:42-64", "/repo")).toBe("/repo/a.ts:42");
    expect(resolvePathLinkTarget("a.ts:0", "/repo")).toBe("/repo/a.ts");
    expect(resolvePathLinkTarget("a.ts:0:5", "/repo")).toBe("/repo/a.ts");
    expect(resolvePathLinkTarget("a.ts:3:0", "/repo")).toBe("/repo/a.ts:3");
    expect(resolvePathLinkTarget("a.ts#L12", "/repo")).toBe("/repo/a.ts#L12");
    expect(resolvePathLinkTarget("a.ts:x", "/repo")).toBe("/repo/a.ts:x");
  });

  it("joins relative paths without repeated separators and leaves absolute paths alone", () => {
    expect(resolvePathLinkTarget("././a.ts", "/repo/")).toBe("/repo/a.ts");
    expect(resolvePathLinkTarget("../a.ts", "/repo//")).toBe("/repo/../a.ts");
    expect(resolvePathLinkTarget("/etc/hosts:1", "/repo")).toBe("/etc/hosts:1");
    expect(resolvePathLinkTarget("\\\\server\\share\\a.ts", "/repo")).toBe("\\\\server\\share\\a.ts");
    expect(resolvePathLinkTarget("src/a.ts", "D:\\work\\")).toBe("D:\\work\\src\\a.ts");
    expect(resolvePathLinkTarget("src/a.ts", "D:")).toBe("D:\\src\\a.ts");
  });
});

describe("parity with GOAT 1's resolvePathLinkTarget", () => {
  const paths = [
    "",
    "a.ts",
    "src/index.ts",
    "./src/index.ts",
    "././a.ts",
    "../up.ts",
    "~",
    "~/",
    "~/notes.md",
    "~\\notes.md",
    "/abs/file.ts",
    "C:\\abs\\file.ts",
    "C:/abs/file.ts",
    "c:",
    "\\\\server\\share\\f.ts",
    "//server/share/f.ts",
    "src\\win.ts",
    ".\\src\\win.ts",
    "name with spaces.md",
    "dir/",
  ];
  const suffixes = ["", ":12", ":12:7", ":42-64", ":0", ":0:3", ":7:0", "#L12", ":12:", ":abc"];
  const cwds = [
    "/home/jane/project",
    "/Users/jane/project/",
    "/repo//",
    "/",
    "C:\\Users\\Jane Doe\\project",
    "C:/Users/jane/project",
    "c:\\users\\JANE",
    "D:",
    "D:\\",
    "\\\\server\\share\\project",
    "/tmp/C:\\files",
    "relative/cwd",
    "",
  ];

  it("returns the same target for every path, position suffix and cwd", () => {
    let compared = 0;
    for (const path of paths) {
      for (const suffix of suffixes) {
        for (const cwd of cwds) {
          const raw = path + suffix;
          expect(resolvePathLinkTarget(raw, cwd), JSON.stringify([raw, cwd])).toBe(v1.resolvePathLinkTarget(raw, cwd));
          compared += 1;
        }
      }
    }
    expect(compared).toBe(paths.length * suffixes.length * cwds.length);
  });
});
