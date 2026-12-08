import * as fs from "node:fs";
import * as path from "node:path";
import { describe, expect, it } from "vite-plus/test";

const SRC_ROOT = path.resolve(import.meta.dirname, "..");

function walkTsxFiles(dir: string): string[] {
  const results: string[] = [];
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) {
      results.push(...walkTsxFiles(full));
    } else if (
      entry.isFile() &&
      entry.name.endsWith(".tsx") &&
      !entry.name.includes(".test.") &&
      !entry.name.includes("TestHarness") &&
      !entry.name.includes("testHarness")
    ) {
      results.push(full);
    }
  }
  return results;
}

function extractOpeningTags(source: string, tagName: string): Array<{ line: number; tag: string }> {
  const matches: Array<{ line: number; tag: string }> = [];
  const pattern = new RegExp(`<${tagName}\\b`, "g");
  let match: RegExpExecArray | null;
  while ((match = pattern.exec(source)) !== null) {
    const start = match.index;
    let i = start + match[0].length;
    let depth = 0;
    let inString: '"' | "'" | "`" | null = null;
    while (i < source.length) {
      const ch = source[i]!;
      if (inString) {
        if (ch === "\\") {
          i += 2;
          continue;
        }
        if (ch === inString) inString = null;
      } else if (ch === '"' || ch === "'" || ch === "`") {
        inString = ch;
      } else if (ch === "{") {
        depth += 1;
      } else if (ch === "}") {
        depth = Math.max(0, depth - 1);
      } else if (ch === ">" && depth === 0) {
        const line = source.slice(0, start).split("\n").length;
        matches.push({ line, tag: source.slice(start, i + 1) });
        break;
      }
      i += 1;
    }
  }
  return matches;
}

describe("Android 15 edge-to-edge app shell and workspace invariants", () => {
  it("sets statusBarTranslucent and navigationBarTranslucent on every workspace Modal", () => {
    const missing: string[] = [];
    for (const file of walkTsxFiles(path.join(SRC_ROOT, "features/workspace"))) {
      const source = fs.readFileSync(file, "utf8");
      const rel = path.relative(SRC_ROOT, file);
      for (const { line, tag } of extractOpeningTags(source, "Modal")) {
        const hasStatus = tag.includes("statusBarTranslucent");
        const hasNav = tag.includes("navigationBarTranslucent");
        if (!hasStatus || !hasNav) {
          missing.push(`${rel}:${line} (<Modal> missing ${[
            !hasStatus && "statusBarTranslucent",
            !hasNav && "navigationBarTranslucent",
          ]
            .filter(Boolean)
            .join(", ")})`);
        }
      }
    }
    expect(missing).toEqual([]);
  });

  it("configures KeyboardProvider and StatusBar for Android edge-to-edge in App.tsx", () => {
    const appSource = fs.readFileSync(path.join(SRC_ROOT, "App.tsx"), "utf8");
    const providers = extractOpeningTags(appSource, "KeyboardProvider");
    expect(providers).toHaveLength(1);
    expect(providers[0]!.tag).toContain("statusBarTranslucent");
    expect(providers[0]!.tag).toContain("navigationBarTranslucent");

    const statusBars = extractOpeningTags(appSource, "StatusBar");
    expect(statusBars).toHaveLength(1);
    expect(statusBars[0]!.tag).toContain("barStyle=");
  });

  it("applies consistent 28dp Android formSheet corner radius in Stack.tsx", () => {
    const stackSource = fs.readFileSync(path.join(SRC_ROOT, "Stack.tsx"), "utf8");
    expect(stackSource).toContain("ANDROID_FORM_SHEET_OPTIONS");
    expect(stackSource.match(/\.\.\.HORIZONTAL_FORM_SHEET_OPTIONS\b/g)).toHaveLength(1);
  });
});
