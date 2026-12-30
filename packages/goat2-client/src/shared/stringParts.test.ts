import { commandProgramName } from "../work-log/commandLabel.ts";
import { describe, expect, it } from "vitest";
import { findThreadSearchOccurrences } from "./threadSearch.ts";
import { stripControlChars } from "../composerContext.ts";

const prefix = "😀\ud800";
const length = 100_000;

it("preserves Unicode offsets when folding large search text", () => {
  expect(findThreadSearchOccurrences("", "İ")).toEqual([]);
  const text = prefix + "a".repeat(length) + "İneedle";
  expect(findThreadSearchOccurrences(text, "needle")).toEqual([100_004]);
});

it("removes controls while preserving UTF-16 units", () => {
  expect(stripControlChars("")).toBe("");
  const middle = "x".repeat(length);
  const text = prefix + "\u0000" + middle + "\u009f\udfff";
  expect(stripControlChars(text)).toBe(prefix + middle + "\udfff");
});

describe("PowerShell call literals", () => {
  it("preserves escaped quotes and large Unicode program names", () => {
    expect(commandProgramName("& ''")).toBeNull();
    expect(commandProgramName("& 'can''t.exe'")).toBe("can't.exe");
    expect(commandProgramName('& "ab`"cd.exe"')).toBe('ab"cd.exe');
    const name = `${"a".repeat(length)}${prefix}.exe`;
    expect(commandProgramName(`& '${name}'`)).toBe(name);
  });
});
