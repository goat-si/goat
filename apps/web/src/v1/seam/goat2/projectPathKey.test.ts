// projectPathKey.ts: exact cases (trim, trailing separators, roots, bare drive, Windows and UNC folding) and a parity
// sweep comparing the local copy with GOAT 1's packages/v1/shared/src/path.ts over generated paths.
import { normalizeProjectPathForComparison as v1NormalizeProjectPathForComparison } from "@goat/shared/path";
import { describe, expect, it } from "vitest";
import { normalizeProjectPathForComparison } from "./projectPathKey";

describe("normalizeProjectPathForComparison", () => {
  it("trims whitespace and trailing separators of a POSIX path and keeps its case", () => {
    expect(normalizeProjectPathForComparison("  /Users/me/Repo/  ")).toBe("/Users/me/Repo");
    expect(normalizeProjectPathForComparison("/repo///")).toBe("/repo");
    expect(normalizeProjectPathForComparison("/repo\\")).toBe("/repo\\");
  });

  it("keeps roots and an empty path as they are", () => {
    expect(normalizeProjectPathForComparison("/")).toBe("/");
    expect(normalizeProjectPathForComparison("\\")).toBe("\\");
    expect(normalizeProjectPathForComparison("")).toBe("");
    expect(normalizeProjectPathForComparison("C:\\")).toBe("c:\\");
    expect(normalizeProjectPathForComparison("C:/")).toBe("c:\\");
  });

  it("gives a drive its root separator back and folds Windows and UNC paths", () => {
    expect(normalizeProjectPathForComparison("C:\\\\")).toBe("c:\\");
    expect(normalizeProjectPathForComparison("C:/Users/Me/Repo/")).toBe("c:\\users\\me\\repo");
    expect(normalizeProjectPathForComparison("\\\\Server\\Share\\Dir\\")).toBe("\\\\server\\share\\dir");
    expect(normalizeProjectPathForComparison("C:")).toBe("c:\\");
    expect(normalizeProjectPathForComparison("//Server/Share")).toBe("//Server/Share");
  });

  it("matches GOAT 1 over generated paths", () => {
    const heads = ["", " ", "/", "\\", "C:", "c:", "C:\\", "C:/", "/C:", "\\\\Srv", "\\\\srv\\Share", "//Srv/Share", "~/", "Repo", "/Users/Me"];
    const tails = ["", "/", "//", "\\", "\\\\", "/a", "\\A", "/a/", "\\B\\", "/Ä ß/", " ", "/./", "/.."];
    let compared = 0;
    for (const lead of ["", "  "]) for (const head of heads) for (const tail of tails) for (const extra of tails) {
      const value = lead + head + tail + extra;
      expect(normalizeProjectPathForComparison(value), JSON.stringify(value)).toBe(v1NormalizeProjectPathForComparison(value));
      compared++;
    }
    expect(compared).toBe(2 * heads.length * tails.length * tails.length);
  });
});
