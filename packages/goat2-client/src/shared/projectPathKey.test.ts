import { describe, expect, it } from "vitest";
import { normalizeProjectPathForComparison } from "./path.ts";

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
});
