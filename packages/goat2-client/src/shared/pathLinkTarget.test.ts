import { describe, expect, it } from "vitest";
import { resolvePathLinkTarget as resolve } from "./fileLinks.ts";
import { normalizeProjectPathForComparison as normalize } from "./path.ts";

describe("resolvePathLinkTarget", () => {
  const windows = "C:\\Users\\Jane Doe\\project";
  const share = "\\\\server\\share\\project";
  const linux = "/home/jane/project";
  const note = "~/notes.md:3";
  it.each([
    ["src\\index.ts:12:7", windows, windows + "\\src\\index.ts:12:7"],
    [".\\src\\index.ts:12", share, share + "\\.\\src\\index.ts:12"],
    ["src/index.ts:12", linux, linux + "/src/index.ts:12"],
    ["./reports/draft.md:2", linux, linux + "/reports/draft.md:2"],
    ["./note.txt", "/tmp/photos\\", "/tmp/photos\\/note.txt"],
    ["./note.txt", "/tmp/C:\\files", "/tmp/C:\\files/note.txt"],
    ["~\\note.txt", "/tmp/C:\\files", "/tmp/C:\\files/~\\note.txt"],
  ])("resolves %s using the connected environment cwd %s", (path, cwd, expected) => {
    expect(resolve(path, cwd)).toBe(expected);
  });
  it("keeps Windows absolute paths with forward slashes unchanged", () => {
    const path = "C:/Users/alex/project/src/main.ts:12";
    expect(resolve(path, "C:\\Users\\alex\\project")).toBe(path);
  });
  it.each([
    ["C:\\users\\alice\\project", "C:\\users\\alice\\notes.md:3"],
    ["C:/uSeRs/alice/project", "C:/uSeRs/alice\\notes.md:3"],
  ])("resolves home paths against the Windows cwd %s", (cwd, expected) => {
    expect(resolve(note, cwd)).toBe(expected);
  });
  it("keeps home paths unchanged when no supported home can be inferred", () => {
    for (const cwd of ["C:/work/project", "/Home/alice/project", "/users/alice/project"]) {
      expect(resolve(note, cwd)).toBe(note);
    }
  });
  it("expands ~/ against macOS and Linux home folders", () => {
    expect(resolve("~/notes.md", "/Users/jane/work/repo")).toBe("/Users/jane/notes.md");
    expect(resolve("~/a/b.ts:4:2", "/home/jane/repo")).toBe("/home/jane/a/b.ts:4:2");
    expect(resolve("~\\notes.md", "/Users/jane/repo")).toBe("/Users/jane/repo/~\\notes.md");
  });
  it("keeps the line and column, drops a range end and a zero line", () => {
    for (const [suffix, kept] of [
      [":42-64", ":42"], [":0", ""], [":0:5", ""], [":3:0", ":3"], ["#L12", "#L12"], [":x", ":x"],
    ] as const) expect(resolve("a.ts" + suffix, "/repo")).toBe("/repo/a.ts" + kept);
  });
  it("joins relative paths without repeated separators and leaves absolute paths alone", () => {
    expect(resolve("././a.ts", "/repo/")).toBe("/repo/a.ts");
    expect(resolve("../a.ts", "/repo//")).toBe("/repo/../a.ts");
    for (const path of ["/etc/hosts:1", "\\\\server\\share\\a.ts"]) expect(resolve(path, "/repo")).toBe(path);
    expect(resolve("src/a.ts", "D:\\work\\")).toBe("D:\\work\\src\\a.ts");
    expect(resolve("src/a.ts", "D:")).toBe("D:\\src\\a.ts");
  });
});

describe("normalizeProjectPathForComparison", () => {
  it("trims whitespace and trailing separators of a POSIX path and keeps its case", () => {
    expect(normalize("  /Users/me/Repo/  ")).toBe("/Users/me/Repo");
    expect(normalize("/repo///")).toBe("/repo");
    expect(normalize("/repo\\")).toBe("/repo\\");
  });
  it("keeps roots and an empty path as they are", () => {
    for (const path of ["/", "\\", ""]) expect(normalize(path)).toBe(path);
    for (const root of ["C:\\", "C:/"]) expect(normalize(root)).toBe("c:\\");
  });
  it("gives a drive its root separator back and folds Windows and UNC paths", () => {
    expect(normalize("C:\\\\")).toBe("c:\\");
    expect(normalize("C:/Users/Me/Repo/")).toBe("c:\\users\\me\\repo");
    expect(normalize("\\\\Server\\Share\\Dir\\")).toBe("\\\\server\\share\\dir");
    expect(normalize("C:")).toBe("c:\\");
    expect(normalize("//Server/Share")).toBe("//Server/Share");
  });
});
