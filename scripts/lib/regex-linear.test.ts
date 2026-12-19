// Unit tests for the Rule 3 regex guard (scripts/check-regex-linear.ts). Pure string checks: nothing here measures time.
import assert from "node:assert/strict";
import * as NodeFS from "node:fs";
import { test } from "node:test";
import { analyzeRegexLinearity, analyzeRegexLinearityAll } from "./regex-linear-analyze.ts";
import { parseRegex, RegexParseError } from "./regex-linear-parse.ts";
import {
  baselineFrom,
  evaluateRegexLinear,
  isRegexLinearSource,
  lowerBaseline,
  scanRegexLinearSource,
  type RegexLinearViolation,
} from "./regex-linear-scan.ts";

interface Case {
  readonly site: string;
  readonly source: string;
  readonly flags: string;
  readonly fixedIn6789?: boolean;
  readonly hermesOnly?: boolean;
}

const cases = JSON.parse(NodeFS.readFileSync(new URL("./regex-linear-cases.json", import.meta.url), "utf8")) as {
  phase1Positives: Case[];
  guardFoundMisses: Case[];
  linearControls: Case[];
  allowCommentCases: Case[];
};

// Hermes-only and linear on a backtracking model: every text that reaches the lazy scan also closes the match with $$.
const KNOWN_MISS = "apps/web/src/speech/markdownToSpeech.ts:87";

test("flags every Phase 1 super-linear regex but the one Hermes-only $$ scan", () => {
  assert.equal(cases.phase1Positives.length, 86);
  assert.equal(cases.phase1Positives.filter((c) => c.fixedIn6789).length, 11);
  const missed = cases.phase1Positives.filter((c) => analyzeRegexLinearity(c.source, c.flags) === null).map((c) => c.site);
  assert.deepEqual(missed, [KNOWN_MISS]);
});

test("flags the super-linear regexes Phase 1 measured as linear", () => {
  assert.equal(cases.guardFoundMisses.length, 34);
  for (const c of cases.guardFoundMisses) assert.notEqual(analyzeRegexLinearity(c.source, c.flags), null, c.site);
});

test("leaves linear shapes an earlier draft flagged alone", () => {
  for (const c of cases.linearControls) assert.equal(analyzeRegexLinearity(c.source, c.flags), null, c.site + " /" + c.source + "/");
  for (const c of cases.allowCommentCases) assert.notEqual(analyzeRegexLinearity(c.source, c.flags), null, c.site);
});

const shapes: ReadonlyArray<[string, string, string | null, string]> = [
  ["\\s+$", "", "trailing-run-trim", " "],
  ["[/\\\\]+$", "", "trailing-run-trim", "/"],
  ["^-+|-+$", "g", "trailing-run-trim", "-"],
  ["a+b", "", "unanchored-run", "a"],
  ["\\s+at\\s+\\(", "u", "unanchored-run", " "],
  ["<!--[\\s\\S]*?-->", "g", "unanchored-scan", "<!-- "],
  ["\\[([^\\]]+)\\]\\([^)]*\\)", "g", "unanchored-scan", "[ "],
  ["!\\[([^\\]]*)\\]\\([^)]*\\)", "g", "unanchored-scan", "![ "],
  ["\\n*<tag>\\n((?:(?!\\n<\\/tag>)[\\s\\S])*)\\n<\\/tag>\\s*$", "", "tempered-envelope", "<tag>\n"],
  ["^\\s*(.*?)\\s*$", "", "overlapping-quantifiers", " "],
  ["^(#{1,6})\\s+(.*)$", "", "overlapping-quantifiers", " "],
  ["^(a+)+$", "", "ambiguous-loop", "a"],
  ["(?:\\\\.|[^\\]\\n])+?\\]", "", "ambiguous-loop", "\\"],
  ["\\s+", "g", null, ""],
  ["^\\s+$", "", null, ""],
  ["x\\s+y", "", null, ""],
  ["\\r\\n?", "g", null, ""],
  ["^#{1,6}\\s", "", null, ""],
  ["[\\s\\S]*$", "", null, ""],
  ["\\n\\s*\\n", "g", null, ""],
  ["(?<!\x60)\x60+([^\x60\\r\\n]+)\x60+", "g", null, ""],
  ["^(?:[-*+](?=[ \\t]))*-+$", "", null, ""],
  ["\\$\\$[\\s\\S]*?\\$\\$", "g", null, ""],
];

test("names the family and a pump text for each super-linear shape", () => {
  for (const [source, flags, family, pumpPart] of shapes) {
    const finding = analyzeRegexLinearity(source, flags);
    if (family === null) {
      assert.equal(finding, null, "/" + source + "/" + flags);
      continue;
    }
    assert.ok(finding && finding.pump.length > 0, "/" + source + "/" + flags);
    const shapesFound = analyzeRegexLinearityAll(source, flags);
    assert.ok(shapesFound.some((f) => f.family === family), "family " + family + " for /" + source + "/: " + shapesFound.map((f) => f.family).join(", "));
    assert.ok(shapesFound.some((f) => f.pump.includes(pumpPart.trim() || pumpPart)), "pump " + JSON.stringify(pumpPart) + " for /" + source + "/");
  }
});

test("a pattern the parser cannot read is a finding, never a pass", () => {
  assert.throws(() => parseRegex("[\\w&&\\d]", "v"), RegexParseError);
  assert.equal(analyzeRegexLinearity("[\\w&&\\d]", "v")?.family, "unparsed");
  assert.equal(analyzeRegexLinearity("[\\q{abc}]", "v")?.family, "unparsed");
  assert.equal(analyzeRegexLinearity("(", "")?.family, "unparsed");
  assert.equal(analyzeRegexLinearity("a{2,1}", "")?.family, "unparsed");
});

test("parses the syntax production regexes use", () => {
  const sources: ReadonlyArray<[string, string]> = [
    ["(?<name>a)\\k<name>", "u"], ["(?i:a)b", ""], ["(?=a)(?!b)(?<=c)(?<!d)", ""], ["\\p{L}\\P{N}", "u"], ["\\u{1F600}", "u"],
    ["[\\b\\-\\]]", ""], ["\\cJ\\x41\\u0041\\0", ""], ["a{2}b{1,}c{1,3}?", ""], ["]}{", ""], ["\\1(a)", ""], ["\\8", ""], ["[^]", ""],
    ["\\ud83d\\ude00", "u"], ["(?:a|b|)*?", "s"], ["\\/\\.", "y"],
  ];
  for (const [source, flags] of sources) assert.doesNotThrow(() => parseRegex(source, flags), "/" + source + "/" + flags);
});

test("scope covers rich-content text modules and skips tests", () => {
  for (const file of [
    "apps/mobile/src/lib/markdownDocument.ts", "apps/mobile/src/features/threads/screenCellPresentation.ts",
    "apps/web/src/components/chat/markdownStreamBlocks.ts", "apps/web/src/speech/markdownToSpeech.ts",
    "packages/goat2-client/src/shared/path.ts", "packages/shared/src/markdownPipeline.ts", "packages/shared/src/composerContextLegacy.ts",
    "apps/mobile/src/features/conversation-find/conversationFindMatches.ts", "apps/web/src/components/chat/ChatMarkdownMedia.tsx",
  ]) assert.ok(isRegexLinearSource(file), file);
  for (const file of ["packages/shared/src/markdownPipeline.test.ts", "apps/web/src/settings/SettingsPage.tsx", "packages/shared/src/dpop.ts"]) {
    assert.ok(!isRegexLinearSource(file), file);
  }
});

test("resolves RegExp(...) sources built from constants and counts the rest", () => {
  const text = [
    'const A = "\\\\s+";',
    "const B = String.raw" + "\x60[ \\t]*\x60;",
    "const LIT = /x+y/;",
    'export const one = new RegExp(A + "$", "g");',
    "export const two = new RegExp(\x60\${B}#+\${B}\x60);",
    'export const three = new RegExp([B, "x"].join(""), "m");',
    "export const four = new RegExp(LIT.source, LIT.flags);",
    "export const five = RegExp(String.raw" + "\x60\\s+\${A}z\x60);",
    "export const six = new RegExp(input);",
    "export const seven = new RegExp(/a+/);",
    'export const eight = new RegExp("a", flags);',
  ].join("\n");
  const report = scanRegexLinearSource("packages/shared/src/markdownFixture.ts", text);
  const constructed = report.sites.filter((s) => s.kind === "constructor").map((s) => [s.line, s.source, s.flags]);
  assert.deepEqual(constructed, [
    [4, "\\s+$", "g"],
    [5, "[ \\t]*#+[ \\t]*", ""],
    [6, "[ \\t]*x", "m"],
    [7, "x+y", ""],
    [8, "\\s+\\s+z", ""],
    [11, "a", "im"],
  ]);
  assert.deepEqual(report.dynamic.map((d) => d.line), [9]);
  assert.deepEqual(report.violations.map((v) => [v.line, v.finding.family]), [
    [3, "unanchored-run"], [4, "trailing-run-trim"], [5, "unanchored-run"], [6, "unanchored-run"], [7, "unanchored-run"], [8, "overlapping-quantifiers"],
  ]);
});

test("allow comments need a reason and a flagged regex below them", () => {
  const text = [
    "// regex-linear-ok: the input is one path segment, at most 255 characters",
    "export const a = /[/\\\\]+$/;",
    "export const b = /\\s+$/; // regex-linear-ok: one hostname label, at most 63 characters",
    "// regex-linear-ok: bounded",
    "export const c = /\\.+$/;",
    "// regex-linear-ok: nothing below is super-linear at all",
    "export const d = /^\\d+$/;",
    "// regex-linear-ok: the statement below is a two-line declaration",
    "export const e =",
    "  /-+$/;",
  ].join("\n");
  const report = scanRegexLinearSource("packages/shared/src/markdownFixture.ts", text);
  assert.deepEqual(report.allowed.map((a) => a.line), [2, 3, 10]);
  assert.deepEqual(report.violations.map((v) => v.line), [5]);
  assert.deepEqual(report.badAllowComments.map((c) => [c.line, c.problem.startsWith("the reason")]), [[4, true], [6, false]]);
  assert.equal(report.allowComments.length, 5);
});

function violation(file: string, source: string, line = 1): RegexLinearViolation {
  return { file, line, source, flags: "", kind: "literal", statementLine: line, finding: { family: "trailing-run-trim", growth: "polynomial", prefix: "", pump: " ", detail: "" } };
}

test("the baseline is keyed by file and pattern and only goes down", () => {
  const open = [violation("a.ts", "\\s+$"), violation("a.ts", "\\s+$", 9), violation("b.ts", "-+$")];
  const baseline = baselineFrom(open, "abc");
  assert.deepEqual(baseline.findings.map((e) => [e.file, e.pattern, e.count]), [["a.ts", "/\\s+$/", 2], ["b.ts", "/-+$/", 1]]);
  assert.equal(evaluateRegexLinear(open, baseline).status, "pass");
  // A new pattern in a file that already has entries is still new.
  const hidden = evaluateRegexLinear([...open, violation("a.ts", "\\.+$", 20)], baseline);
  assert.equal(hidden.status, "fail");
  assert.deepEqual(hidden.added.map((v) => [v.file, v.line]), [["a.ts", 20]]);
  // A third copy of a pattern with two entries fails.
  assert.equal(evaluateRegexLinear([...open, violation("a.ts", "\\s+$", 30)], baseline).status, "fail");
  const firstOnly = open.slice(0, 1);
  const fixed = evaluateRegexLinear(firstOnly, baseline);
  assert.equal(fixed.status, "improved");
  assert.deepEqual(fixed.lowered.map((e) => [e.file, e.count, e.current]), [["a.ts", 2, 1], ["b.ts", 1, 0]]);
  assert.deepEqual(lowerBaseline(firstOnly, baseline).findings.map((e) => [e.file, e.count]), [["a.ts", 1]]);
  assert.throws(() => lowerBaseline([...open, violation("c.ts", "x+y")], baseline), /only goes down/u);
});
