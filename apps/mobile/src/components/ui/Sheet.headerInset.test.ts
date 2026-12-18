import * as fs from "node:fs";
import * as path from "node:path";
import { describe, expect, it } from "vite-plus/test";

// iOS Sheet (Sheet.tsx) uses a native header (translucent on iOS 26+ Liquid Glass, opaque Recessed
// Precision on pre-iOS 26): keeping a scroll view with automatic content insets guarantees content
// clears the header on every iOS version without overlap (the Media Studio Mode sheet hid "Image"
// without it). Android's Sheet lays the header out in its own row.
const SRC_ROOT = path.resolve(import.meta.dirname, "../..");
/** Components that render `<Sheet>` around the caller's children; their callers are checked like Sheet callers. */
const PASS_THROUGH_SHEETS = ["WorktreeSetupSheet"];
const SCROLL_VIEWS = ["ScrollView", "ScreenScrollView", "FlatList", "LegendList", "SectionList"];

function sourceFiles(dir: string): string[] {
  return fs.readdirSync(dir, { withFileTypes: true }).flatMap((entry) => {
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) return sourceFiles(full);
    return /\.tsx$/.test(entry.name) && !/\.test\.|\.android\./.test(entry.name) ? [full] : [];
  });
}

/** The opening tag starting at `start` (braces and strings skipped), and where it ends. */
function openingTag(source: string, start: number): { tag: string; end: number } {
  let depth = 0;
  let quote: string | null = null;
  for (let i = start + 1; i < source.length; i += 1) {
    const ch = source[i]!;
    if (quote) {
      if (ch === "\\") i += 1;
      else if (ch === quote) quote = null;
    } else if (ch === '"' || ch === "'" || ch === "`") quote = ch;
    else if (ch === "{") depth += 1;
    else if (ch === "}") depth -= 1;
    else if (ch === ">" && depth === 0) return { tag: source.slice(start, i + 1), end: i + 1 };
  }
  throw new Error("unterminated tag");
}

function sheetChildren(): Array<{ where: string; child: string }> {
  const found: Array<{ where: string; child: string }> = [];
  const names = ["Sheet", ...PASS_THROUGH_SHEETS].join("|");
  for (const file of sourceFiles(SRC_ROOT)) {
    const source = fs.readFileSync(file, "utf8");
    for (const match of source.matchAll(new RegExp(`<(${names})[\\s>]`, "g"))) {
      const { end } = openingTag(source, match.index);
      const child = source.slice(end).trimStart();
      const where = `${path.relative(SRC_ROOT, file)}:${source.slice(0, match.index).split("\n").length}`;
      found.push({ where, child: child.startsWith("<") ? openingTag(child, 0).tag : child.slice(0, 40) });
    }
  }
  return found;
}

describe("iOS sheet content clears the translucent sheet header", () => {
  it("gives every Sheet a scroll view with automatic content insets as its content", () => {
    const children = sheetChildren();
    expect(children.length).toBeGreaterThan(5);
    const offenders = children.filter(({ where, child }) => {
      if (/^\{(props\.)?children\}/.test(child)) {
        // A pass-through wrapper: its own callers are checked instead.
        return !PASS_THROUGH_SHEETS.some((name) => fs.readFileSync(path.join(SRC_ROOT, where.split(":")[0]!), "utf8").includes(`function ${name}`));
      }
      const scroll = SCROLL_VIEWS.some((name) => new RegExp(`^<${name}[\\s>]`).test(child));
      return !scroll || !/contentInsetAdjustmentBehavior=\{?[^}>]*"automatic"/.test(child);
    });
    expect(offenders.map(({ where }) => where)).toEqual([]);
  });
});
