import { describe, expect, it } from "vitest";

import { trimEndChars } from "./linearText.ts";
import { seededTextCases } from "./__tests__/seededTextCases.ts";
import { validateArchiveEntryPath } from "./zipArchiveSafety.ts";

const ORIGINAL_TRAILING_DOTS_AND_SPACES = /[. ]+$/u;
const ORIGINAL_TRAILING_SLASHES = /\/+$/u;

describe("linear ZIP archive path trims", () => {
  it("matches both original regexes on fixed and seeded inputs", () => {
    const fixed = [
      "",
      " ",
      "... ",
      "CON... ",
      "folder///",
      "/",
      "C:/folder///",
      "\\\\server\\share\\",
      "문서/🌐///",
    ];
    const random = seededTextCases(0x6789f012, ["a", "/", ".", " ", "é", "🌐"]);
    for (const path of [...fixed, ...random]) {
      expect(trimEndChars(path, ". "), JSON.stringify(path)).toBe(
        path.replace(ORIGINAL_TRAILING_DOTS_AND_SPACES, ""),
      );
      expect(trimEndChars(path, "/"), JSON.stringify(path)).toBe(
        path.replace(ORIGINAL_TRAILING_SLASHES, ""),
      );
    }
  });

  it("keeps reserved-name and directory validation behavior", () => {
    expect(validateArchiveEntryPath("CON... /file.txt")).toEqual({
      ok: false,
      reason: "Archive contains a reserved device name.",
    });
    expect(validateArchiveEntryPath("console... /file.txt")).toMatchObject({ ok: true });
    expect(validateArchiveEntryPath("folder///")).toEqual({
      ok: true,
      normalized: "folder",
      isDirectory: true,
      isNestedArchive: false,
    });
  });

  it("bounds trailing-run work on 65,000-character hostile inputs", () => {
    for (const hostile of ["/".repeat(65_000), ". ".repeat(32_500), "/".repeat(65_000) + "\u0001"]) {
      const meter = { steps: 0 };
      trimEndChars(hostile, "/", meter);
      trimEndChars(hostile, ". ", meter);
      expect(meter.steps).toBeLessThanOrEqual(hostile.length * 2 + 2);
    }
  });
});
