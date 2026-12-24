import { expect, it } from "vitest";
import { findThreadSearchOccurrences } from "./threadSearch.ts";
import { stripControlChars } from "../composerContext.ts";

it("preserves Unicode offsets when folding large search text", () => {
  expect(findThreadSearchOccurrences("", "İ")).toEqual([]);
  const text = "😀\ud800" + "a".repeat(100_000) + "İneedle";
  expect(findThreadSearchOccurrences(text, "needle")).toEqual([100_004]);
});

it("removes controls while preserving UTF-16 units", () => {
  expect(stripControlChars("")).toBe("");
  const text = "😀\ud800\u0000" + "x".repeat(100_000) + "\u009f\udfff";
  expect(stripControlChars(text)).toBe("😀\ud800" + "x".repeat(100_000) + "\udfff");
});
