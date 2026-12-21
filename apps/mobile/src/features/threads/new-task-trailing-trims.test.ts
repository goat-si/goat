import { describe, expect, it } from "vite-plus/test";

import { seededTextCases } from "../../lib/linearRegexTestSupport";
import { trimTrailingSeparatorsAfterChar } from "./new-task-project-picker";
import { normalizeStartFolderPath } from "./new-task-start-locations";

const PICKER_TRAILING_SEPARATORS = /(.)[\\/]+$/;
const START_TRAILING_SEPARATORS = /[/\\]+$/;

function originalNormalizeStartFolderPath(raw: string) {
  const value = raw.trim();
  if (!value) return { ok: false, reason: "empty" };
  if (
    !value.startsWith("/") &&
    value !== "~" &&
    !/^~[/\\]/.test(value) &&
    !/^[a-zA-Z]:[/\\]/.test(value) &&
    !/^\\\\[^\\/]+[/\\][^\\/]+/.test(value)
  )
    return { ok: false, reason: "not_absolute" };
  const driveRoot = /^([a-zA-Z]:)([/\\])[/\\]*$/.exec(value);
  const path = driveRoot ? value.slice(0, 3) : value === "/" ? value : value.replace(START_TRAILING_SEPARATORS, "");
  return { ok: true, path: path || "/" };
}

describe("new-task trailing separator trims", () => {
  const fixed = ["", "/", "//", "\\\\", "a", "a/", "a//\\", "/Users/me/", "C:\\Users\\me\\\\", "~/", "x\n/", "x\n//", "\n/", "\u2028//", "é/", "💡\\"];
  const seeded = seededTextCases(0x3c5a7e91, "/\\a\nC:~ é💡\r\u2028", 500);

  it("the picker trim matches /(.)[\\\\/]+$/ with $1", () => {
    for (const text of [...fixed, ...seeded]) {
      expect(trimTrailingSeparatorsAfterChar(text)).toBe(text.replace(PICKER_TRAILING_SEPARATORS, "$1"));
    }
  });

  it("normalizeStartFolderPath matches the regex version", () => {
    for (const text of [...fixed, ...seeded]) expect(normalizeStartFolderPath(text)).toEqual(originalNormalizeStartFolderPath(text));
  });

  it("visits each character once on 65,000-character separator runs", () => {
    for (const text of ["/".repeat(65_000) + "\u0001", "a" + "\\".repeat(65_000), "\n" + "/".repeat(65_000)]) {
      const meter = { steps: 0 };
      trimTrailingSeparatorsAfterChar(text, meter);
      expect(meter.steps).toBeLessThanOrEqual(text.length + 1);
    }
  });
});
