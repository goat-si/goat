// Repository side of Rule 3 (scripts/check-regex-linear.ts): which files are rich-content text code, every regex
// literal and statically resolvable RegExp(...) in them, the reasoned allow comments, and the shrink-only baseline.
import * as NodeChildProcess from "node:child_process";
import * as NodeFS from "node:fs";
import * as NodePath from "node:path";
import ts from "typescript";
import { analyzeRegexLinearity, type RegexLinearFinding } from "./regex-linear-analyze.ts";
import type { RatchetFinding } from "./ratchets.ts";

export const REGEX_LINEAR_BASELINE_FILE = "scripts/regex-linear-baseline.json";
export const REGEX_LINEAR_ALLOW = "regex-linear-ok:";
export const REGEX_LINEAR_ALLOW_RATCHET_ID = "regex-linear-allow-comments";
export const REGEX_LINEAR_ALLOW_DESCRIPTION =
  "// regex-linear-ok: <reason> comments in rich-content text code, each exempting one regex scripts/check-regex-linear.ts flags as super-linear (the reason says why its input is bounded or its shape is linear); the count only goes down";
const MIN_REASON_LENGTH = 12;

/** Modules that read assistant replies, forge bodies, file and attachment previews, channel messages or paths. */
const SCOPE_DIRS = [
  "apps/mobile/src/features/threads/",
  "apps/mobile/src/features/conversation-find/",
  "packages/goat2-client/src/shared/",
  "packages/goat2-client/src/genui/",
];
const SCOPE_FILES = new Set([
  "apps/mobile/src/lib/markdownDocument.ts",
  "apps/mobile/src/native/codeBlockMarkdown.ts",
  "apps/web/src/proposedPlan.ts",
  "apps/web/src/speech/markdownToSpeech.ts",
  "apps/web/src/bot-home/botChatText.ts",
  "apps/web/src/bot-home/botReplySanitizer.ts",
]);
const SHARED_TEXT_NAME =
  /markdown|assistant|threadLink|threadFind|threadText|composerContext|codexMarkdown|codexFile|chartJson|delimited|citation|htmlRender|fileLinks|goatBotPreview|promptLinks|proposedPlan|textDirection|paletteSearch/iu;

export function isRegexLinearSource(file: string): boolean {
  if (!/\.tsx?$/u.test(file) || /\.d\.ts$|\.(?:test|spec|stories)\.|\/__tests__\/|\/node_modules\//u.test(file)) return false;
  const base = NodePath.posix.basename(file);
  if (SCOPE_FILES.has(file) || SCOPE_DIRS.some((dir) => file.startsWith(dir))) return true;
  if (NodePath.posix.dirname(file) === "apps/mobile/src/native" && /markdown/iu.test(base)) return true;
  if (file.startsWith("apps/web/src/") && /markdown|find/iu.test(base)) return true;
  return NodePath.posix.dirname(file) === "packages/shared/src" && SHARED_TEXT_NAME.test(base);
}

export function listRegexLinearFiles(repoRoot: string): string[] {
  const out = NodeChildProcess.execFileSync("git", ["ls-files", "-co", "--exclude-standard", "apps", "packages"], {
    cwd: repoRoot,
    encoding: "utf8",
    maxBuffer: 64 * 1024 * 1024,
  });
  return out
    .split("\n")
    .filter((file) => isRegexLinearSource(file) && NodeFS.existsSync(NodePath.join(repoRoot, file)))
    .sort();
}

export interface RegexSite {
  readonly file: string;
  readonly line: number;
  readonly source: string;
  readonly flags: string;
  readonly kind: "literal" | "constructor";
  /** First line of the statement (or property) holding the regex; an allow comment may sit right above it. */
  readonly statementLine: number;
}

export interface RegexLinearViolation extends RegexSite {
  readonly finding: RegexLinearFinding;
}

export interface AllowComment {
  readonly file: string;
  readonly line: number;
  readonly reason: string;
}

export interface RegexLinearFileReport {
  readonly sites: readonly RegexSite[];
  readonly violations: readonly RegexLinearViolation[];
  readonly allowed: readonly (RegexLinearViolation & { readonly reason: string })[];
  readonly allowComments: readonly AllowComment[];
  /** Allow comments with no flagged regex on their line, the next line or the statement below, or with too short a reason. */
  readonly badAllowComments: readonly (AllowComment & { readonly problem: string })[];
  /** RegExp(...) calls whose source text cannot be resolved statically (counted, not checked). */
  readonly dynamic: readonly { readonly file: string; readonly line: number; readonly text: string }[];
}

type Resolver = (expr: ts.Expression, depth: number) => string | null;

function constResolver(sf: ts.SourceFile): Resolver {
  const consts = new Map<string, ts.Expression>();
  const visit = (node: ts.Node) => {
    if (ts.isVariableDeclarationList(node) && node.flags & ts.NodeFlags.Const) {
      for (const decl of node.declarations) if (ts.isIdentifier(decl.name) && decl.initializer) consts.set(decl.name.text, decl.initializer);
    }
    ts.forEachChild(node, visit);
  };
  visit(sf);
  const resolve: Resolver = (expr, depth) => {
    if (depth > 8) return null;
    if (ts.isParenthesizedExpression(expr) || ts.isAsExpression(expr) || ts.isSatisfiesExpression(expr)) return resolve(expr.expression, depth + 1);
    if (ts.isStringLiteral(expr) || ts.isNoSubstitutionTemplateLiteral(expr)) return expr.text;
    if (ts.isTaggedTemplateExpression(expr) && expr.tag.getText(sf) === "String.raw") {
      const template = expr.template;
      if (ts.isNoSubstitutionTemplateLiteral(template)) return template.rawText ?? null;
      let out = template.head.rawText ?? "";
      for (const span of template.templateSpans) {
        const value = resolve(span.expression, depth + 1);
        if (value === null) return null;
        out += value + (span.literal.rawText ?? "");
      }
      return out;
    }
    if (
      ts.isCallExpression(expr) && ts.isPropertyAccessExpression(expr.expression) && expr.expression.name.text === "join" &&
      ts.isArrayLiteralExpression(expr.expression.expression) && expr.arguments.length <= 1
    ) {
      const [separatorArg] = expr.arguments;
      const separator = separatorArg === undefined ? "," : resolve(separatorArg, depth + 1);
      const parts = expr.expression.expression.elements.map((element) => (ts.isSpreadElement(element) ? null : resolve(element, depth + 1)));
      return separator === null || parts.some((part) => part === null) ? null : parts.join(separator);
    }
    if (ts.isTemplateExpression(expr)) {
      let out = expr.head.text;
      for (const span of expr.templateSpans) {
        const value = resolve(span.expression, depth + 1);
        if (value === null) return null;
        out += value + span.literal.text;
      }
      return out;
    }
    if (ts.isBinaryExpression(expr) && expr.operatorToken.kind === ts.SyntaxKind.PlusToken) {
      const left = resolve(expr.left, depth + 1);
      const right = left === null ? null : resolve(expr.right, depth + 1);
      return left === null || right === null ? null : left + right;
    }
    if (ts.isIdentifier(expr)) {
      const init = consts.get(expr.text);
      return init ? resolve(init, depth + 1) : null;
    }
    if (ts.isPropertyAccessExpression(expr) && (expr.name.text === "source" || expr.name.text === "flags")) {
      let target: ts.Expression = expr.expression;
      if (ts.isIdentifier(target)) target = consts.get(target.text) ?? target;
      if (ts.isRegularExpressionLiteral(target)) {
        const literal = target.text;
        const slash = literal.lastIndexOf("/");
        return expr.name.text === "source" ? literal.slice(1, slash) : literal.slice(slash + 1);
      }
    }
    return null;
  };
  return resolve;
}

function allowCommentsIn(file: string, text: string): AllowComment[] {
  const out: AllowComment[] = [];
  text.split("\n").forEach((line, index) => {
    const at = line.indexOf("// " + REGEX_LINEAR_ALLOW);
    if (at < 0) return;
    out.push({ file, line: index + 1, reason: line.slice(at + 3 + REGEX_LINEAR_ALLOW.length).trim() });
  });
  return out;
}

/** Finds and checks every regex in one source file. */
export function scanRegexLinearSource(file: string, text: string): RegexLinearFileReport {
  const sf = ts.createSourceFile(file, text, ts.ScriptTarget.Latest, true, file.endsWith(".tsx") ? ts.ScriptKind.TSX : ts.ScriptKind.TS);
  const resolve = constResolver(sf);
  const sites: RegexSite[] = [];
  const dynamic: { file: string; line: number; text: string }[] = [];
  const lineOf = (node: ts.Node) => sf.getLineAndCharacterOfPosition(node.getStart(sf)).line + 1;
  const statementLineOf = (node: ts.Node) => {
    let current: ts.Node = node;
    while (current.parent && !ts.isSourceFile(current.parent) && !ts.isBlock(current.parent) && !ts.isPropertyAssignment(current) && !ts.isStatement(current)) {
      current = current.parent;
    }
    return lineOf(current);
  };
  const visit = (node: ts.Node) => {
    if (node.kind === ts.SyntaxKind.RegularExpressionLiteral) {
      const literal = (node as ts.RegularExpressionLiteral).text;
      const slash = literal.lastIndexOf("/");
      sites.push({ file, line: lineOf(node), source: literal.slice(1, slash), flags: literal.slice(slash + 1), kind: "literal", statementLine: statementLineOf(node) });
    } else if ((ts.isNewExpression(node) || ts.isCallExpression(node)) && ts.isIdentifier(node.expression) && node.expression.text === "RegExp") {
      const [first, second] = node.arguments ?? [];
      const source = first ? resolve(first, 0) : "";
      const flags = second === undefined ? (first && ts.isRegularExpressionLiteral(first) ? null : "") : resolve(second, 0);
      if (first && ts.isRegularExpressionLiteral(first) && second === undefined) {
        // RegExp(/x/) copies a literal the walk already checks.
      } else if (source === null) {
        dynamic.push({ file, line: lineOf(node), text: node.getText(sf).slice(0, 120) });
      } else {
        // Flags that cannot be resolved are checked as case-insensitive and multiline (the looser reading).
        sites.push({ file, line: lineOf(node), source, flags: flags ?? "im", kind: "constructor", statementLine: statementLineOf(node) });
      }
    }
    ts.forEachChild(node, visit);
  };
  visit(sf);
  const allowComments = allowCommentsIn(file, text);
  const byLine = new Map(allowComments.map((c) => [c.line, c]));
  const lines = text.split("\n");
  const commentAbove = (line: number): AllowComment | undefined => {
    const above = byLine.get(line - 1);
    return above && (lines[line - 2] ?? "").trim().startsWith("// " + REGEX_LINEAR_ALLOW) ? above : undefined;
  };
  const allowFor = (site: RegexSite): AllowComment | undefined =>
    byLine.get(site.line) ?? commentAbove(site.line) ?? commentAbove(site.statementLine);
  const violations: RegexLinearViolation[] = [];
  const allowed: (RegexLinearViolation & { reason: string })[] = [];
  const used = new Set<number>();
  for (const site of sites) {
    const finding = analyzeRegexLinearity(site.source, site.flags);
    if (!finding) continue;
    const allow = allowFor(site);
    if (allow && allow.reason.length >= MIN_REASON_LENGTH) {
      used.add(allow.line);
      allowed.push({ ...site, finding, reason: allow.reason });
    } else violations.push({ ...site, finding });
  }
  const badAllowComments = allowComments
    .filter((c) => c.reason.length < MIN_REASON_LENGTH || !used.has(c.line))
    .map((c) => ({ ...c, problem: c.reason.length < MIN_REASON_LENGTH ? "the reason is missing or too short" : "no flagged regex on this line, the next one or the statement below" }));
  return { sites, violations, allowed, allowComments, badAllowComments, dynamic };
}

export interface RegexLinearRepoReport extends RegexLinearFileReport {
  readonly files: number;
}

export function scanRegexLinearRepo(repoRoot: string, files: readonly string[] = listRegexLinearFiles(repoRoot)): RegexLinearRepoReport {
  const parts = files.map((file) => scanRegexLinearSource(file, NodeFS.readFileSync(NodePath.join(repoRoot, file), "utf8")));
  return {
    files: files.length,
    sites: parts.flatMap((p) => p.sites),
    violations: parts.flatMap((p) => p.violations),
    allowed: parts.flatMap((p) => p.allowed),
    allowComments: parts.flatMap((p) => p.allowComments),
    badAllowComments: parts.flatMap((p) => p.badAllowComments),
    dynamic: parts.flatMap((p) => p.dynamic),
  };
}

export interface RegexLinearBaselineEntry {
  readonly file: string;
  /** The regex as /source/flags; a different pattern in the same file is a new finding. */
  readonly pattern: string;
  readonly count: number;
  readonly family: string;
}

export interface RegexLinearBaseline {
  readonly baselineCommit: string;
  readonly description: string;
  readonly findings: readonly RegexLinearBaselineEntry[];
}

export function patternOf(site: Pick<RegexSite, "source" | "flags">): string {
  return "/" + site.source + "/" + site.flags;
}

function keyOf(file: string, pattern: string): string {
  return file + "\u0000" + pattern;
}

export interface RegexLinearEvaluation {
  readonly status: "pass" | "improved" | "fail";
  /** Flagged regexes above their baseline count (all of them when the file and pattern have no entry). */
  readonly added: readonly RegexLinearViolation[];
  /** Baseline entries whose current count is lower; --update-baseline lowers them. */
  readonly lowered: readonly (RegexLinearBaselineEntry & { readonly current: number })[];
  readonly open: number;
}

export function evaluateRegexLinear(violations: readonly RegexLinearViolation[], baseline: RegexLinearBaseline): RegexLinearEvaluation {
  const groups = new Map<string, RegexLinearViolation[]>();
  for (const v of violations) {
    const key = keyOf(v.file, patternOf(v));
    groups.set(key, [...(groups.get(key) ?? []), v]);
  }
  const allowedCount = new Map(baseline.findings.map((e) => [keyOf(e.file, e.pattern), e.count]));
  const added: RegexLinearViolation[] = [];
  for (const [key, group] of groups) added.push(...group.slice(allowedCount.get(key) ?? 0));
  const lowered = baseline.findings
    .map((e) => ({ ...e, current: groups.get(keyOf(e.file, e.pattern))?.length ?? 0 }))
    .filter((e) => e.current < e.count);
  return { status: added.length > 0 ? "fail" : lowered.length > 0 ? "improved" : "pass", added, lowered, open: violations.length };
}

export function baselineFrom(violations: readonly RegexLinearViolation[], commit: string): RegexLinearBaseline {
  const entries = new Map<string, RegexLinearBaselineEntry>();
  for (const v of violations) {
    const key = keyOf(v.file, patternOf(v));
    const prior = entries.get(key);
    entries.set(key, { file: v.file, pattern: patternOf(v), count: (prior?.count ?? 0) + 1, family: v.finding.family });
  }
  return {
    baselineCommit: commit,
    description:
      "Open super-linear regexes in rich-content text code (scripts/check-regex-linear.ts). Entries only go down: fix one with a linear scanner and run node scripts/check-regex-linear.ts --update-baseline.",
    findings: [...entries.values()].sort((a, b) => a.file.localeCompare(b.file) || a.pattern.localeCompare(b.pattern)),
  };
}

/** The lowered baseline; throws when any file and pattern is above its entry, so the baseline never rises. */
export function lowerBaseline(violations: readonly RegexLinearViolation[], baseline: RegexLinearBaseline): RegexLinearBaseline {
  const evaluation = evaluateRegexLinear(violations, baseline);
  if (evaluation.added.length > 0) throw new Error("regex-linear: " + evaluation.added.length + " finding(s) above the baseline; the baseline only goes down");
  return { ...baselineFrom(violations, baseline.baselineCommit), description: baseline.description };
}

export function formatRegexLinearReport(report: RegexLinearRepoReport, evaluation: RegexLinearEvaluation, verbose: boolean): string {
  const lines = [
    "check:regex-linear: " + report.files + " files, " + report.sites.length + " regexes checked, " + report.dynamic.length +
      " dynamic RegExp(...) calls not resolvable (not checked), " + report.allowed.length + " allowed by " + REGEX_LINEAR_ALLOW +
      " comments, " + evaluation.open + " open in the baseline",
  ];
  for (const v of evaluation.added) {
    lines.push("  FAIL " + v.file + ":" + v.line + " " + patternOf(v) + "  [" + v.finding.family + ", " + v.finding.growth + "] " + v.finding.detail);
  }
  for (const c of report.badAllowComments) lines.push("  FAIL " + c.file + ":" + c.line + " // " + REGEX_LINEAR_ALLOW + " " + c.problem);
  if (evaluation.added.length > 0) {
    lines.push(
      "  Replace each one with a linear scan (one forward pass, no nested or overlapping repeats), or, when its input is bounded",
      "  or its shape is linear for a reason the check cannot see, add // " + REGEX_LINEAR_ALLOW + " <reason> on its line or the line above.",
    );
  }
  for (const e of evaluation.lowered) lines.push("  IMPROVED " + e.file + " " + e.pattern + " " + e.count + " -> " + e.current + " (run --update-baseline)");
  if (verbose) for (const d of report.dynamic) lines.push("  dynamic " + d.file + ":" + d.line + " " + d.text);
  return lines.join("\n");
}


/** One ratchet finding per regex-linear-ok comment in the rich-content scope (scripts/ratchets.json caps the count). */
export function measureRegexLinearAllowComments(repoRoot: string): RatchetFinding[] {
  return listRegexLinearFiles(repoRoot).flatMap((file) =>
    allowCommentsIn(file, NodeFS.readFileSync(NodePath.join(repoRoot, file), "utf8")).map((c) => ({
      ratchet: REGEX_LINEAR_ALLOW_RATCHET_ID,
      file: c.file,
      line: c.line,
      detail: c.reason,
    })),
  );
}
