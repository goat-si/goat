import { describe, expect, it } from "vitest";

import { trimEndChars } from "./linearText.ts";
import { seededTextCases } from "./__tests__/seededTextCases.ts";
import { inlineCodeFilePathCandidate, isMarkdownFileLinkLabel } from "./markdownLinks.ts";

const ORIGINAL_TRAILING_PATH_SEPARATORS = /[/\\]+$/;
const ORIGINAL_TRAILING_SLASHES = /\/+$/;

describe("linear Markdown link path trims", () => {
  it("matches both original regexes on fixed and seeded paths", () => {
    const fixed = [
      "",
      "/",
      "////////",
      "\\\\",
      "./src/file.ts///",
      "C:\\src\\file.ts\\",
      "C:/src/file.ts/\\",
      "\\\\server\\share\\file.ts\\",
      "문서/🌐.md///",
    ];
    const random = seededTextCases(0x4567def0, ["a", "/", "\\", ".", "é", "🌐"]);
    for (const path of [...fixed, ...random]) {
      expect(trimEndChars(path, "/\\"), JSON.stringify(path)).toBe(
        path.replace(ORIGINAL_TRAILING_PATH_SEPARATORS, ""),
      );
      const normalized = path.replaceAll("\\", "/").replace(/^\.\//, "");
      expect(trimEndChars(normalized, "/"), JSON.stringify(path)).toBe(
        normalized.replace(ORIGINAL_TRAILING_SLASHES, ""),
      );
    }
  });

  it("keeps link labels and inline-code candidates unchanged", () => {
    expect(isMarkdownFileLinkLabel("src/file.ts", "./src/file.ts///")).toBe(true);
    expect(isMarkdownFileLinkLabel("C:\\src\\file.ts", "C:/src/file.ts///")).toBe(true);
    expect(inlineCodeFilePathCandidate("src/file.ts")).toBe("src/file.ts");
    expect(inlineCodeFilePathCandidate("문서/🌐.md")).toBe("문서/🌐.md");
  });

  it("bounds both trailing-run scans on hostile inputs", () => {
    for (const hostile of ["/".repeat(65_000), "/".repeat(65_000) + "\u0001"]) {
      const meter = { steps: 0 };
      trimEndChars(hostile, "/\\", meter);
      trimEndChars(hostile, "/", meter);
      expect(meter.steps).toBeLessThanOrEqual(hostile.length * 2 + 2);
    }
  });
});
