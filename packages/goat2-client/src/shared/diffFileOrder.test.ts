import { describe, expect, it } from "vitest";

import { orderDiffFilesForReview } from "./diffFileOrder.ts";
import {
  scanImportSpecifiers,
  stripBundlerQuery,
  stripTestFileSuffix,
} from "./diffFileOrder.ts";
import { seededTextCases } from "./__tests__/seededTextCases.ts";

const ORIGINAL_IMPORT_SPECIFIER = /(?:\bfrom|\bimport|\brequire\s*\()\s*\(?\s*["']([^"']+)["']/g;
const ORIGINAL_BUNDLER_QUERY = /\?.*$/;
const ORIGINAL_TEST_FILE_SUFFIX = /\.(?:test|spec)\..*$/;

function originalImportSpecifiers(line: string) {
  ORIGINAL_IMPORT_SPECIFIER.lastIndex = 0;
  const matches = [];
  let match = ORIGINAL_IMPORT_SPECIFIER.exec(line);
  while (match !== null) {
    matches.push({
      start: match.index,
      end: match.index + match[0].length,
      specifier: match[1] ?? "",
    });
    match = ORIGINAL_IMPORT_SPECIFIER.exec(line);
  }
  return matches;
}

describe("linear diff import and suffix scans", () => {
  it("matches every original global import match on fixed and seeded lines", () => {
    const fixed = [
      "",
      "from \"./a\"; import { b } from '../b'; require(\"./c\")",
      "require ( \"./spaces\" ); import('./dynamic')",
      "require((\"./double\"))",
      "from(\"./paren\")",
      "from \"C:\\work\\a\"",
      "from \"\\\\server\\share\\a\"",
      "from \"문서/🌐.ts\"",
      "from \"\"; from '';",
      "_from \"./no\"; ximport \"./no\"; .from \"./yes\"",
      "from \"unterminated import './not-reached'",
      "from 'mixed\"; require(\"other')",
    ];
    const random = seededTextCases(0xabcd3456, [
      "f",
      "r",
      "o",
      "m",
      "i",
      "p",
      "t",
      "e",
      "q",
      "u",
      " ",
      "\t",
      "\n",
      "(",
      ")",
      "'",
      '"',
      "a",
      "/",
      "?",
      ".",
      "é",
      "🌐",
    ]);
    for (const line of [...fixed, ...random]) {
      expect(scanImportSpecifiers(line), JSON.stringify(line)).toEqual(originalImportSpecifiers(line));
    }
  });

  it("matches both original suffix regexes on fixed and seeded strings", () => {
    const fixed = [
      "",
      "?",
      "module?worker",
      "module?worker\n",
      "module?worker\r\n",
      "module\nnext?worker",
      "a.test.ts",
      "a.spec.tsx\n",
      "a.test.\r\n",
      "a.contest.ts",
      "문서.test.🌐.ts",
    ];
    const random = seededTextCases(0xbcde4567, [
      "a",
      "?",
      ".",
      "t",
      "e",
      "s",
      "p",
      "c",
      "\n",
      "\r",
      "\u2028",
      "\u2029",
      "é",
      "🌐",
    ]);
    for (const value of [...fixed, ...random]) {
      expect(stripBundlerQuery(value), JSON.stringify(value)).toBe(
        value.replace(ORIGINAL_BUNDLER_QUERY, ""),
      );
      expect(stripTestFileSuffix(value), JSON.stringify(value)).toBe(
        value.replace(ORIGINAL_TEST_FILE_SUFFIX, ""),
      );
    }
  });

  it("bounds import candidate work on hostile 65,000-character lines", () => {
    const cases = [
      "from " + " ".repeat(65_000) + "\u0001",
      "from \"" + "a".repeat(65_000),
      ("require ".repeat(9_285) + "require ") + " ".repeat(65_000),
    ];
    for (const hostile of cases) {
      const meter = { steps: 0 };
      scanImportSpecifiers(hostile, meter);
      expect(meter.steps).toBeLessThanOrEqual(hostile.length * 8 + 8);
    }
  });

  it("bounds suffix scans on hostile 65,000-character strings", () => {
    const cases = ["? ".repeat(32_500) + "\u0001", ".test. ".repeat(9_285) + "\u0001"];
    for (const hostile of cases) {
      const queryMeter = { steps: 0 };
      const testMeter = { steps: 0 };
      stripBundlerQuery(hostile, queryMeter);
      stripTestFileSuffix(hostile, testMeter);
      expect(queryMeter.steps).toBeLessThanOrEqual(hostile.length * 2 + 2);
      expect(testMeter.steps).toBeLessThanOrEqual(hostile.length * 2 + 2);
    }
  });
});

interface TestFile {
  readonly name: string;
  readonly additionLines: ReadonlyArray<string>;
  readonly deletionLines: ReadonlyArray<string>;
}

function file(name: string, additionLines: ReadonlyArray<string> = []): TestFile {
  return { name, additionLines, deletionLines: [] };
}

function order(files: ReadonlyArray<TestFile>): Array<string> {
  return orderDiffFilesForReview(files, (entry) => entry.name).map((entry) => entry.name);
}

describe("orderDiffFilesForReview", () => {
  it("places source before tests and generated files across path conventions", () => {
    const source = ["src/app.ts", "src/dist.ts", "src/testing.ts"];
    const tests = [
      "src/__tests__/app.ts",
      "src/app.spec.tsx",
      "src/app.test.ts",
      "test/app.ts",
      "tests/helpers/app.ts",
    ];
    const generated = [
      "apps/web/package-lock.json",
      "dist/app.js",
      "packages/core/vendor/lib.js",
      "pnpm-lock.yaml",
      "public/app.min.js",
      "src/__snapshots__/app.ts",
      "src/api.generated.ts",
      "src/app.test.ts.snap",
    ];
    expect(
      order([...generated, ...tests, ...source].toReversed().map((path) => file(path))),
    ).toEqual([
      ...source,
      ...tests.slice(0, 3),
      // Generated files under src/ stay in src/ so the list matches the tree.
      "src/__snapshots__/app.ts",
      "src/api.generated.ts",
      "src/app.test.ts.snap",
      ...tests.slice(3),
      ...generated.slice(0, 5),
    ]);
  });

  it("keeps both entries of a path that changed type, such as a file replaced by a symlink", () => {
    const deleted = { ...file("AGENTS.md"), additionLines: [], deletionLines: ["# Agents"] };
    const added = file("AGENTS.md", ["CLAUDE.md"]);
    expect(
      orderDiffFilesForReview([file("CLAUDE.md"), deleted, added], (entry) => entry.name),
    ).toEqual([deleted, added, file("CLAUDE.md")]);
  });

  it("pulls a test listed last into its directory, keeping the first-seen order", () => {
    expect(
      order([
        file("server/device/Host.ts"),
        file("web/settings.ts"),
        file("server/ws.ts"),
        file("server/device/Host.test.ts"),
        file("web/settings.test.ts"),
      ]),
    ).toEqual([
      "server/device/Host.ts",
      "server/device/Host.test.ts",
      "server/ws.ts",
      "web/settings.ts",
      "web/settings.test.ts",
    ]);
  });

  it("resolves a specifier that climbs out of the importer's directory", () => {
    expect(
      order([file("src/ui/a.ts", ['import { b } from "../lib/b";']), file("src/lib/b.ts")]),
    ).toEqual(["src/lib/b.ts", "src/ui/a.ts"]);
  });

  it("resolves a directory specifier to that directory's index file", () => {
    expect(
      order([file("src/a.ts", ['import { b } from "./lib";']), file("src/lib/index.ts")]),
    ).toEqual(["src/lib/index.ts", "src/a.ts"]);
  });

  it("resolves .mts and .cts modules from NodeNext and extensionless specifiers", () => {
    expect(order([file("a.mts", ['import { z } from "./z.mjs";']), file("z.mts")])).toEqual([
      "z.mts",
      "a.mts",
    ]);
    expect(order([file("a.ts", ['import { z } from "./z";']), file("z.cts")])).toEqual([
      "z.cts",
      "a.ts",
    ]);
  });

  it("falls back to the specifier's last segment when the path does not line up", () => {
    expect(order([file("src/a.ts", ['import { b } from "~/lib/b";']), file("lib/b.ts")])).toEqual([
      "lib/b.ts",
      "src/a.ts",
    ]);
  });

  it("falls back to the whole dotted module name, not its first segment", () => {
    expect(
      order([file("src/a.ts", ['import { b } from "~/z/b.logic";']), file("z/b.logic.ts")]),
    ).toEqual(["z/b.logic.ts", "src/a.ts"]);
    expect(
      order([
        file("src/a.ts", ['import { b } from "~/z/b.logic";']),
        file("z/b.logic.ts"),
        file("other/b.ts"),
      ]),
    ).toEqual(["other/b.ts", "z/b.logic.ts", "src/a.ts"]);
  });

  it("ignores an ambiguous last segment rather than guessing", () => {
    expect(
      order([
        file("src/a.ts", ['import { b } from "~/somewhere/b";']),
        file("one/b.ts"),
        file("two/b.ts"),
      ]),
    ).toEqual(["one/b.ts", "src/a.ts", "two/b.ts"]);
  });

  it("resolves a specifier naming an extension, including the .js beside a .ts", () => {
    expect(order([file("src/a.ts", ['import { b } from "./b.js";']), file("src/b.ts")])).toEqual([
      "src/b.ts",
      "src/a.ts",
    ]);
  });

  it("strips a bundler query such as ?worker but keeps a # subpath import", () => {
    expect(
      order([file("src/a.js", ['import Worker from "./z.js?worker";']), file("src/z.js")]),
    ).toEqual(["src/z.js", "src/a.js"]);
    expect(
      order([file("a.ts", ['import url from "~/lib/b.logic?url";']), file("lib/b.logic.ts")]),
    ).toEqual(["lib/b.logic.ts", "a.ts"]);
    expect(
      order([file("src/a.ts", ['import { z } from "#internal/z";']), file("src/z.ts")]),
    ).toEqual(["src/z.ts", "src/a.ts"]);
  });

  it("reads require and bare imports too", () => {
    expect(
      order([
        file("src/a.ts", ['const b = require("./b");', 'import "./c";']),
        file("src/b.ts"),
        file("src/c.ts"),
      ]),
    ).toEqual(["src/b.ts", "src/c.ts", "src/a.ts"]);
  });

  it("falls back to path order inside a cycle", () => {
    expect(
      order([
        file("src/b.ts", ['import { a } from "./a";']),
        file("src/a.ts", ['import { b } from "./b";']),
      ]),
    ).toEqual(["src/a.ts", "src/b.ts"]);
  });

  it("keeps the tiers apart and orders tests by the source they cover", () => {
    expect(
      order([
        file("pnpm-lock.yaml"),
        file("src/a.test.ts"),
        file("src/__tests__/b.ts"),
        file("src/a.ts", ['import { b } from "./b";']),
        file("src/b.ts"),
        file("dist/a.js"),
      ]),
    ).toEqual([
      "src/b.ts",
      "src/a.ts",
      "src/__tests__/b.ts",
      "src/a.test.ts",
      "dist/a.js",
      "pnpm-lock.yaml",
    ]);
  });

  it("puts a test with no source in the diff after the ones that have theirs", () => {
    expect(order([file("src/orphan.spec.ts"), file("src/a.test.ts"), file("src/a.ts")])).toEqual([
      "src/a.ts",
      "src/a.test.ts",
      "src/orphan.spec.ts",
    ]);
  });

  it("pairs a test with the source whose name carries its own dotted suffix", () => {
    expect(
      order([
        file("src/c.browser.test.tsx"),
        file("src/b.test.ts"),
        file("src/a.logic.test.ts"),
        file("src/c.tsx"),
        file("src/b.ts"),
        file("src/a.logic.ts"),
      ]),
    ).toEqual([
      "src/a.logic.ts",
      "src/b.ts",
      "src/c.tsx",
      "src/a.logic.test.ts",
      "src/b.test.ts",
      "src/c.browser.test.tsx",
    ]);
  });
});
