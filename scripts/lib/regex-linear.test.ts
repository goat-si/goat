// Unit tests for the Rule 3 regex guard (scripts/check-regex-linear.ts). Pure string checks: nothing here measures time.
import assert from "node:assert/strict";
import * as NodeFS from "node:fs";
import { test } from "node:test";
import { analyzeRegexLinearity, analyzeRegexLinearityAll } from "./regex-linear-analyze.ts";
import { parseRegex, RegexParseError } from "./regex-linear-parse.ts";
import {
  baselineFrom,
  compareBaselineToTrustedBase,
  evaluateRegexLinear,
  isRegexLinearSource,
  lowerBaseline,
  readBaseBaseline,
  regexLiteralParts,
  scanRegexLinearSource,
  type RegexLinearBaseline,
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
    "apps/web/src/components/chat/markdownStreamBlocks.ts", "apps/web/src/speech/markdownToSpeech.ts",
    "packages/goat2-client/src/shared/path.ts", "packages/shared/src/markdownTaskList.ts",
    "apps/web/src/lib/markdown/markdownPipeline.ts", "apps/web/src/lib/markdown/threadLinks.ts", "apps/web/src/lib/composerContext/composerContextLegacy.ts",
    "packages/goat2-client/runtime/shared/chartJson.ts", "packages/goat2-client/runtime/shared/paletteSearch.ts",
    "apps/web/src/components/chat/ChatMarkdownMedia.tsx",
  ]) assert.ok(isRegexLinearSource(file), file);
  for (const file of ["apps/web/src/lib/markdown/markdownPipeline.test.ts", "apps/web/src/settings/SettingsPage.tsx", "packages/shared/src/qrCode.ts", "packages/goat2-client/runtime/shared/png.ts"]) {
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

test("the baseline is keyed by file and pattern and must match exactly", () => {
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
  // A lower count (a.ts 2 -> 1) and a stale entry (b.ts 1 -> 0) fail too, until the baseline is lowered.
  const firstOnly = open.slice(0, 1);
  const fixed = evaluateRegexLinear(firstOnly, baseline);
  assert.equal(fixed.status, "fail");
  assert.deepEqual(fixed.added, []);
  assert.deepEqual(fixed.stale.map((e) => [e.file, e.count, e.current]), [["a.ts", 2, 1], ["b.ts", 1, 0]]);
  const lowered = lowerBaseline(firstOnly, baseline);
  assert.deepEqual(lowered.findings.map((e) => [e.file, e.count]), [["a.ts", 1]]);
  assert.equal(evaluateRegexLinear(firstOnly, lowered).status, "pass");
  // Lowering never adds an entry or raises a count.
  assert.throws(() => lowerBaseline([...open, violation("c.ts", "x+y")], baseline), /only goes down/u);
  assert.throws(() => lowerBaseline([...open, violation("a.ts", "\\s+$", 30)], baseline), /only goes down/u);
});

function baselineOf(entries: ReadonlyArray<[string, string, number]>): RegexLinearBaseline {
  return { baselineCommit: "x", description: "", findings: entries.map(([file, pattern, count]) => ({ file, pattern, count, family: "trailing-run-trim" })) };
}

test("against the base branch the baseline may only lose entries or lower counts", () => {
  const base = baselineOf([["a.ts", "/\\s+$/", 2], ["b.ts", "/-+$/", 1]]);
  assert.equal(compareBaselineToTrustedBase(base, base).status, "pass");
  // Lowered and removed entries pass.
  assert.equal(compareBaselineToTrustedBase(base, baselineOf([["a.ts", "/\\s+$/", 1]])).status, "pass");
  assert.equal(compareBaselineToTrustedBase(base, baselineOf([])).status, "pass");
  // A new key fails, even when the file already has entries.
  const added = compareBaselineToTrustedBase(base, baselineOf([["a.ts", "/\\s+$/", 2], ["a.ts", "/\\.+$/", 1]]));
  assert.equal(added.status, "fail");
  assert.deepEqual(added.addedKeys.map((e) => [e.file, e.pattern]), [["a.ts", "/\\.+$/"]]);
  // A raised count fails.
  const raised = compareBaselineToTrustedBase(base, baselineOf([["a.ts", "/\\s+$/", 3], ["b.ts", "/-+$/", 1]]));
  assert.equal(raised.status, "fail");
  assert.deepEqual(raised.raised.map((e) => [e.file, e.baseCount, e.count]), [["a.ts", 2, 3]]);
  // No base baseline (the adoption commit) is handled by the caller; an empty base rejects every entry.
  assert.equal(compareBaselineToTrustedBase(baselineOf([]), base).addedKeys.length, 2);
});

test("const bindings resolve only in their own lexical scope", () => {
  const text = [
    'const P = "\\\\s+";',
    "function inner() {",
    '  const P = "x";',
    '  return new RegExp(P + "$");',
    "}",
    "function param(P: string) {",
    '  return new RegExp(P + "$");',
    "}",
    "{",
    '  const Q = "a+";',
    "}",
    'export const outer = new RegExp(P + "$");',
    'export const sibling = new RegExp(Q + "b");',
    "for (const P of list) new RegExp(P);",
    "try {} catch (P) { new RegExp(P); }",
    "export const arrow = (P = 1) => new RegExp(String(P));",
    "if (ok) { let P = read(); new RegExp(P); }",
  ].join("\n");
  const report = scanRegexLinearSource("packages/shared/src/markdownFixture.ts", text);
  assert.deepEqual(report.sites.filter((s) => s.kind === "constructor").map((s) => [s.line, s.source]), [[4, "x$"], [12, "\\s+$"]]);
  assert.deepEqual(report.dynamic.map((d) => d.line), [7, 13, 14, 15, 16, 17]);
  assert.deepEqual(report.violations.map((v) => [v.line, v.finding.family]), [[12, "trailing-run-trim"]]);
});

test("RegExp(...) of a regex literal is checked with its effective flags", () => {
  const text = [
    "const LIT = /x+y/;",
    "const SAFE = /^\\d+$/;",
    'export const a = new RegExp(/\\s+$/, "g");',
    'export const b = new RegExp(LIT, "m");',
    "export const c = new RegExp(LIT);",
    'export const d = RegExp(SAFE, "gx");',
    "export const e = new RegExp(SAFE, flags);",
    'export const f = new RegExp(/a/, "gg");',
  ].join("\n");
  const report = scanRegexLinearSource("packages/shared/src/markdownFixture.ts", text);
  const constructed = report.sites.filter((s) => s.kind === "constructor").map((s) => [s.line, s.source, s.flags, s.problem ?? ""]);
  assert.deepEqual(constructed, [
    [3, "\\s+$", "g", ""],
    [4, "x+y", "m", ""],
    [6, "^\\d+$", "gx", ""],
    [7, "^\\d+$", "im", "flags not resolvable; checked as the literal's flags plus i and m"],
    [8, "a", "gg", ""],
  ]);
  assert.deepEqual(report.dynamic, []);
  // Invalid flags (gx, gg) are findings. A literal and its copy with other flags both count (lines 1 and 4; on
  // line 3 the constructor and the inline literal it wraps).
  assert.deepEqual(report.violations.map((v) => [v.line, v.kind, v.finding.family]), [
    [1, "literal", "unanchored-run"], [3, "constructor", "trailing-run-trim"], [3, "literal", "trailing-run-trim"],
    [4, "constructor", "unanchored-run"], [6, "constructor", "unparsed"], [8, "constructor", "unparsed"],
  ]);
});

test("a malformed regex literal is a finding", () => {
  assert.equal(regexLiteralParts("/abc"), null);
  assert.equal(regexLiteralParts("/"), null);
  assert.deepEqual(regexLiteralParts("/a/gi"), { source: "a", flags: "gi" });
  const report = scanRegexLinearSource("packages/shared/src/markdownFixture.ts", "export const a = /abc\nexport const b = /[/;\nexport const c = new RegExp(/abc\n);");
  assert.deepEqual(report.violations.map((v) => [v.line, v.kind, v.finding.family]), [
    [1, "literal", "unparsed"], [2, "literal", "unparsed"], [3, "constructor", "unparsed"], [3, "literal", "unparsed"],
  ]);
});

test("one allow comment exempts one finding", () => {
  const text = [
    "// regex-linear-ok: both inputs are one path segment of at most 255 characters",
    "export const pair = [/[/\\\\]+$/, /\\s+$/];",
  ].join("\n");
  const report = scanRegexLinearSource("packages/shared/src/markdownFixture.ts", text);
  assert.deepEqual(report.allowed.map((a) => a.source), ["[/\\\\]+$"]);
  assert.deepEqual(report.violations.map((v) => v.source), ["\\s+$"]);
  assert.deepEqual(report.badAllowComments, []);
});

test("the base baseline is absent only when git ls-tree succeeds and lists nothing", () => {
  const commit = "0123456789abcdef0123456789abcdef01234567";
  const baselineText = JSON.stringify(baselineOf([["a.ts", "/\\s+$/", 1]]));
  const runner = (lsTree: { ok: boolean; out: string }, show: { ok: boolean; out: string }) => (gitArgs: readonly string[]) =>
    gitArgs[0] === "ls-tree" ? lsTree : show;
  const listed = { ok: true, out: "100644 blob abc\tscripts/regex-linear-baseline.json" };
  assert.deepEqual(readBaseBaseline(commit, runner({ ok: true, out: "" }, { ok: false, out: "" })), { kind: "absent" });
  const read = readBaseBaseline(commit, runner(listed, { ok: true, out: baselineText }));
  assert.equal(read.kind, "baseline");
  // Every other outcome fails closed: a git error (status 128), an unreadable file, invalid JSON, a wrong shape, no commit.
  assert.equal(readBaseBaseline(commit, runner({ ok: false, out: "" }, { ok: true, out: baselineText })).kind, "error");
  assert.equal(readBaseBaseline(commit, runner(listed, { ok: false, out: "" })).kind, "error");
  assert.equal(readBaseBaseline(commit, runner(listed, { ok: true, out: "{not json" })).kind, "error");
  assert.equal(readBaseBaseline(commit, runner(listed, { ok: true, out: '{"findings":[{"file":1}]}' })).kind, "error");
  assert.equal(readBaseBaseline(commit, runner(listed, { ok: true, out: "null" })).kind, "error");
  assert.equal(readBaseBaseline("", runner({ ok: true, out: "" }, { ok: true, out: "" })).kind, "error");
});
