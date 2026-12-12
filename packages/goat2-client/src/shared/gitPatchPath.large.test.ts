import { expect, it } from "vitest";
import { quoteGitPatchPath } from "./gitPatchPath.ts";

it("preserves long Unicode paths while escaping controls", () => {
  expect(quoteGitPatchPath("")).toBe("");
  const path = "😀\ud800" + "x".repeat(100_000) + "\udfff";
  expect(quoteGitPatchPath(path)).toBe(path);
  expect(quoteGitPatchPath(path + "\t")).toBe('"' + path + '\\t"');
});
