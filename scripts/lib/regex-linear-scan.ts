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
  "apps/web/src/lib/composerContext/",
  "apps/web/src/lib/markdown/",
  "packages/goat2-client/src/shared/",
  "packages/goat2-client/src/genui/",
];
const SCOPE_FILES = new Set([
  "apps/web/src/proposedPlan.ts",
  "apps/web/src/speech/markdownToSpeech.ts",
  "apps/web/src/bot-home/botChatText.ts",
  "apps/web/src/bot-home/botReplySanitizer.ts",
  "packages/goat2-client/runtime/shared/attachmentOnlyPrompt.ts",
  "packages/goat2-client/runtime/shared/composerContextLink.ts",
]);
/** Folders that mix text modules with others: only files with one of these names are scanned there. */
const NAMED_SCOPE_DIRS = new Set(["packages/shared/src", "packages/goat2-client/runtime/shared"]);
const SHARED_TEXT_NAME =
  /markdown|assistant|threadLink|threadFind|threadText|composerContext|codexMarkdown|codexFile|chartJson|chartLayout|delimited|citation|htmlRender|fileLinks|goatBotPreview|promptLinks|proposedPlan|textDirection|paletteSearch|paletteRanking/iu;

export function isRegexLinearSource(file: string): boolean {
  if (!/\.tsx?$/u.test(file) || /\.d\.ts$|\.(?:test|spec|stories)\.|\/__tests__\/|\/node_modules\//u.test(file)) return false;
  const base = NodePath.posix.basename(file);
  if (SCOPE_FILES.has(file) || SCOPE_DIRS.some((dir) => file.startsWith(dir))) return true;
  if (file.startsWith("apps/web/src/") && /markdown|find/iu.test(base)) return true;
  return NAMED_SCOPE_DIRS.has(NodePath.posix.dirname(file)) && SHARED_TEXT_NAME.test(base);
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
  /** Why the site was read the way it was (a malformed literal, flags the check could not resolve). */
  readonly problem?: string;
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

/** A name in one lexical scope: the initializer of a const binding, or null for any other binding (it shadows). */
type Scope = Map<string, ts.Expression | null>;

interface RegexLiteralParts {
  readonly source: string;
  readonly flags: string;
}

/** Splits the text of a regex literal token; null when the token is malformed (no closing slash). */
export function regexLiteralParts(text: string): RegexLiteralParts | null {
  const slash = text.lastIndexOf("/");
  if (text.length < 2 || text.charAt(0) !== "/" || slash < 1) return null;
  return { source: text.slice(1, slash), flags: text.slice(slash + 1) };
}

function bindingNames(name: ts.BindingName, out: string[]): string[] {
  if (ts.isIdentifier(name)) out.push(name.text);
  else for (const element of name.elements) if (!ts.isOmittedExpression(element)) bindingNames(element.name, out);
  return out;
}

function declareList(list: ts.VariableDeclarationList, scope: Scope, withInitializers: boolean) {
  const isConst = (list.flags & ts.NodeFlags.Const) !== 0;
  for (const decl of list.declarations) {
    if (ts.isIdentifier(decl.name)) scope.set(decl.name.text, isConst && withInitializers && decl.initializer ? decl.initializer : null);
    else for (const name of bindingNames(decl.name, [])) scope.set(name, null);
  }
}

/** Lexical bindings a statement list introduces (const, let, class, function, enum, import). */
function declareStatements(statements: readonly ts.Statement[], scope: Scope) {
  for (const statement of statements) {
    if (ts.isVariableStatement(statement)) {
      if (statement.declarationList.flags & (ts.NodeFlags.Const | ts.NodeFlags.Let)) declareList(statement.declarationList, scope, true);
    } else if ((ts.isFunctionDeclaration(statement) || ts.isClassDeclaration(statement) || ts.isEnumDeclaration(statement)) && statement.name) {
      scope.set(statement.name.text, null);
    } else if (ts.isImportDeclaration(statement) && statement.importClause) {
      const clause = statement.importClause;
      if (clause.name) scope.set(clause.name.text, null);
      const named = clause.namedBindings;
      if (named && ts.isNamespaceImport(named)) scope.set(named.name.text, null);
      else if (named) for (const element of named.elements) scope.set(element.name.text, null);
    } else if (ts.isImportEqualsDeclaration(statement)) scope.set(statement.name.text, null);
  }
}

/** var bindings hoisted to a function (or module) scope, not looking into nested functions. */
function declareVars(node: ts.Node, scope: Scope) {
  const walk = (child: ts.Node) => {
    if (ts.isFunctionLike(child) || ts.isClassLike(child)) return;
    if (ts.isVariableDeclarationList(child) && !(child.flags & (ts.NodeFlags.Const | ts.NodeFlags.Let))) {
      for (const decl of child.declarations) for (const name of bindingNames(decl.name, [])) scope.set(name, null);
    }
    ts.forEachChild(child, walk);
  };
  ts.forEachChild(node, walk);
}

/** The scope a node opens, or null when it opens none. */
function scopeOf(node: ts.Node): Scope | null {
  if (ts.isSourceFile(node)) {
    const scope: Scope = new Map();
    declareVars(node, scope);
    declareStatements(node.statements, scope);
    return scope;
  }
  if (ts.isBlock(node) || ts.isModuleBlock(node)) {
    const scope: Scope = new Map();
    declareStatements(node.statements, scope);
    return scope;
  }
  if (ts.isCaseBlock(node)) {
    const scope: Scope = new Map();
    for (const clause of node.clauses) declareStatements(clause.statements, scope);
    return scope;
  }
  if (ts.isFunctionLike(node)) {
    const scope: Scope = new Map();
    if ((ts.isFunctionExpression(node) || ts.isFunctionDeclaration(node)) && node.name) scope.set(node.name.text, null);
    for (const parameter of node.parameters) for (const name of bindingNames(parameter.name, [])) scope.set(name, null);
    declareVars(node, scope);
    return scope;
  }
  if ((ts.isForStatement(node) || ts.isForInStatement(node) || ts.isForOfStatement(node)) && node.initializer && ts.isVariableDeclarationList(node.initializer)) {
    const scope: Scope = new Map();
    declareList(node.initializer, scope, ts.isForStatement(node));
    return scope;
  }
  if (ts.isCatchClause(node) && node.variableDeclaration) {
    const scope: Scope = new Map();
    for (const name of bindingNames(node.variableDeclaration.name, [])) scope.set(name, null);
    return scope;
  }
  if (ts.isClassExpression(node) && node.name) return new Map([[node.name.text, null]]);
  return null;
}

/** Resolves expressions to strings and regex literals through const bindings visible in their lexical scope. */
class ConstResolver {
  private readonly sf: ts.SourceFile;

  constructor(sf: ts.SourceFile) {
    this.sf = sf;
  }

  /** The initializer the name is bound to in this scope chain, with the chain it was declared in. */
  private lookup(name: string, scopes: readonly Scope[]): { init: ts.Expression; scopes: readonly Scope[] } | null {
    for (let i = scopes.length - 1; i >= 0; i -= 1) {
      const scope = scopes[i];
      if (!scope?.has(name)) continue;
      const init = scope.get(name);
      return init ? { init, scopes: scopes.slice(0, i + 1) } : null;
    }
    return null;
  }

  private unwrap(expr: ts.Expression): ts.Expression {
    let current = expr;
    while (ts.isParenthesizedExpression(current) || ts.isAsExpression(current) || ts.isSatisfiesExpression(current)) current = current.expression;
    return current;
  }

  /** The regex literal an expression is (directly or through const bindings): its parts, "malformed", or null. */
  regex(expr: ts.Expression, scopes: readonly Scope[], depth = 0): RegexLiteralParts | "malformed" | null {
    if (depth > 8) return null;
    const node = this.unwrap(expr);
    if (ts.isRegularExpressionLiteral(node)) return regexLiteralParts(node.text) ?? "malformed";
    if (ts.isIdentifier(node)) {
      const bound = this.lookup(node.text, scopes);
      return bound ? this.regex(bound.init, bound.scopes, depth + 1) : null;
    }
    return null;
  }

  string(expr: ts.Expression, scopes: readonly Scope[], depth = 0): string | null {
    if (depth > 8) return null;
    const node = this.unwrap(expr);
    const next = (child: ts.Expression) => this.string(child, scopes, depth + 1);
    if (ts.isStringLiteral(node) || ts.isNoSubstitutionTemplateLiteral(node)) return node.text;
    if (ts.isTaggedTemplateExpression(node) && node.tag.getText(this.sf) === "String.raw") {
      const template = node.template;
      if (ts.isNoSubstitutionTemplateLiteral(template)) return template.rawText ?? null;
      let out = template.head.rawText ?? "";
      for (const span of template.templateSpans) {
        const value = next(span.expression);
        if (value === null) return null;
        out += value + (span.literal.rawText ?? "");
      }
      return out;
    }
    if (
      ts.isCallExpression(node) && ts.isPropertyAccessExpression(node.expression) && node.expression.name.text === "join" &&
      ts.isArrayLiteralExpression(node.expression.expression) && node.arguments.length <= 1
    ) {
      const [separatorArg] = node.arguments;
      const separator = separatorArg === undefined ? "," : next(separatorArg);
      const parts = node.expression.expression.elements.map((element) => (ts.isSpreadElement(element) ? null : next(element)));
      return separator === null || parts.some((part) => part === null) ? null : parts.join(separator);
    }
    if (ts.isTemplateExpression(node)) {
      let out = node.head.text;
      for (const span of node.templateSpans) {
        const value = next(span.expression);
        if (value === null) return null;
        out += value + span.literal.text;
      }
      return out;
    }
    if (ts.isBinaryExpression(node) && node.operatorToken.kind === ts.SyntaxKind.PlusToken) {
      const left = next(node.left);
      const right = left === null ? null : next(node.right);
      return left === null || right === null ? null : left + right;
    }
    if (ts.isIdentifier(node)) {
      const bound = this.lookup(node.text, scopes);
      return bound ? this.string(bound.init, bound.scopes, depth + 1) : null;
    }
    if (ts.isPropertyAccessExpression(node) && (node.name.text === "source" || node.name.text === "flags")) {
      const literal = this.regex(node.expression, scopes, depth + 1);
      if (literal !== null && literal !== "malformed") return node.name.text === "source" ? literal.source : literal.flags;
    }
    return null;
  }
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

function uniqueFlags(flags: string): string {
  return [...new Set(flags)].join("");
}

/** Finds and checks every regex in one source file. */
export function scanRegexLinearSource(file: string, text: string): RegexLinearFileReport {
  const sf = ts.createSourceFile(file, text, ts.ScriptTarget.Latest, true, file.endsWith(".tsx") ? ts.ScriptKind.TSX : ts.ScriptKind.TS);
  const resolver = new ConstResolver(sf);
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
  const site = (node: ts.Node, source: string, flags: string, kind: RegexSite["kind"], problem?: string): RegexSite => ({
    file, line: lineOf(node), source, flags, kind, statementLine: statementLineOf(node), ...(problem === undefined ? {} : { problem }),
  });
  const scopes: Scope[] = [];
  const visit = (node: ts.Node) => {
    const scope = scopeOf(node);
    if (scope) scopes.push(scope);
    if (ts.isRegularExpressionLiteral(node)) {
      const parts = regexLiteralParts(node.text);
      sites.push(parts ? site(node, parts.source, parts.flags, "literal") : site(node, node.text, "", "literal", "malformed regex literal " + JSON.stringify(node.text)));
    } else if ((ts.isNewExpression(node) || ts.isCallExpression(node)) && ts.isIdentifier(node.expression) && node.expression.text === "RegExp") {
      const [first, second] = node.arguments ?? [];
      const literal = first ? resolver.regex(first, scopes) : null;
      if (literal === "malformed") {
        sites.push(site(node, first?.getText(sf) ?? "", "", "constructor", "RegExp(...) of a malformed regex literal"));
      } else if (literal !== null) {
        // RegExp(/x/) without flags copies a literal the walk already checks at its own position.
        if (second !== undefined) {
          const flags = resolver.string(second, scopes);
          sites.push(
            flags === null
              ? site(node, literal.source, uniqueFlags(literal.flags + "im"), "constructor", "flags not resolvable; checked as the literal's flags plus i and m")
              : site(node, literal.source, flags, "constructor"),
          );
        }
      } else {
        const source = first ? resolver.string(first, scopes) : "";
        const flags = second === undefined ? "" : resolver.string(second, scopes);
        if (source === null) dynamic.push({ file, line: lineOf(node), text: node.getText(sf).slice(0, 120) });
        // Flags that cannot be resolved are checked as case-insensitive and multiline (the looser reading).
        else sites.push(flags === null ? site(node, source, "im", "constructor", "flags not resolvable; checked as i and m") : site(node, source, flags, "constructor"));
      }
    }
    ts.forEachChild(node, visit);
    if (scope) scopes.pop();
  };
  visit(sf);
  const allowComments = allowCommentsIn(file, text);
  const byLine = new Map(allowComments.map((c) => [c.line, c]));
  const lines = text.split("\n");
  const commentAbove = (line: number): AllowComment | undefined => {
    const above = byLine.get(line - 1);
    return above && (lines[line - 2] ?? "").trim().startsWith("// " + REGEX_LINEAR_ALLOW) ? above : undefined;
  };
  const used = new Set<number>();
  // Each allow comment exempts one finding: the first flagged regex it covers. A second one in the same statement stays.
  const allowFor = (s: RegexSite): AllowComment | undefined =>
    [byLine.get(s.line), commentAbove(s.line), commentAbove(s.statementLine)].find(
      (c): c is AllowComment => c !== undefined && c.reason.length >= MIN_REASON_LENGTH && !used.has(c.line),
    );
  const violations: RegexLinearViolation[] = [];
  const allowed: (RegexLinearViolation & { reason: string })[] = [];
  for (const s of sites) {
    const finding: RegexLinearFinding | null = s.problem?.startsWith("malformed") || s.problem?.startsWith("RegExp(...) of a malformed")
      ? { family: "unparsed", growth: "unknown", prefix: "", pump: "", detail: s.problem }
      : analyzeRegexLinearity(s.source, s.flags);
    if (!finding) continue;
    const allow = allowFor(s);
    if (allow) {
      used.add(allow.line);
      allowed.push({ ...s, finding, reason: allow.reason });
    } else violations.push({ ...s, finding });
  }
  const badAllowComments = allowComments
    .filter((c) => c.reason.length < MIN_REASON_LENGTH || !used.has(c.line))
    .map((c) => ({ ...c, problem: c.reason.length < MIN_REASON_LENGTH ? "the reason is missing or too short" : "no flagged regex left for it on this line, the next one or the statement below" }));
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

export interface RegexLinearStaleEntry extends RegexLinearBaselineEntry {
  readonly current: number;
}

export interface RegexLinearEvaluation {
  readonly status: "pass" | "fail";
  /** Flagged regexes above their baseline count (all of them when the file and pattern have no entry). */
  readonly added: readonly RegexLinearViolation[];
  /** Baseline entries whose current count is lower (0 = fixed everywhere): the baseline must match exactly. */
  readonly stale: readonly RegexLinearStaleEntry[];
  readonly open: number;
}

/** The baseline must match the open findings exactly: one more fails (a new finding), one fewer fails (stale entry). */
export function evaluateRegexLinear(violations: readonly RegexLinearViolation[], baseline: RegexLinearBaseline): RegexLinearEvaluation {
  const groups = new Map<string, RegexLinearViolation[]>();
  for (const v of violations) {
    const key = keyOf(v.file, patternOf(v));
    groups.set(key, [...(groups.get(key) ?? []), v]);
  }
  const allowedCount = new Map(baseline.findings.map((e) => [keyOf(e.file, e.pattern), e.count]));
  const added: RegexLinearViolation[] = [];
  for (const [key, group] of groups) added.push(...group.slice(allowedCount.get(key) ?? 0));
  const stale = baseline.findings
    .map((e) => ({ ...e, current: groups.get(keyOf(e.file, e.pattern))?.length ?? 0 }))
    .filter((e) => e.current < e.count);
  return { status: added.length > 0 || stale.length > 0 ? "fail" : "pass", added, stale, open: violations.length };
}

export interface TrustedBaseComparison {
  readonly status: "pass" | "fail";
  /** Entries the head baseline has and the base baseline does not. */
  readonly addedKeys: readonly RegexLinearBaselineEntry[];
  /** Entries whose count is higher in the head baseline than in the base baseline. */
  readonly raised: readonly (RegexLinearBaselineEntry & { readonly baseCount: number })[];
}

/** The head baseline may only remove entries or lower counts relative to the base branch's baseline. */
export function compareBaselineToTrustedBase(base: RegexLinearBaseline, head: RegexLinearBaseline): TrustedBaseComparison {
  const baseCount = new Map(base.findings.map((e) => [keyOf(e.file, e.pattern), e.count]));
  const addedKeys: RegexLinearBaselineEntry[] = [];
  const raised: (RegexLinearBaselineEntry & { baseCount: number })[] = [];
  for (const entry of head.findings) {
    const prior = baseCount.get(keyOf(entry.file, entry.pattern));
    if (prior === undefined) addedKeys.push(entry);
    else if (entry.count > prior) raised.push({ ...entry, baseCount: prior });
  }
  return { status: addedKeys.length > 0 || raised.length > 0 ? "fail" : "pass", addedKeys, raised };
}

export function formatTrustedBaseComparison(comparison: TrustedBaseComparison, ref: string): string {
  const lines = ["check:regex-linear: baseline against " + ref + ": " + (comparison.status === "pass" ? "only removed or lowered entries" : "FAIL")];
  for (const e of comparison.addedKeys) lines.push("  FAIL new baseline entry " + e.file + " " + e.pattern + " (x" + e.count + "): fix the regex instead of listing it");
  for (const e of comparison.raised) lines.push("  FAIL raised baseline entry " + e.file + " " + e.pattern + " " + e.baseCount + " -> " + e.count);
  return lines.join("\n");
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

/** The lowered baseline (stale entries removed, counts lowered); throws when any file and pattern is above its entry. */
export function lowerBaseline(violations: readonly RegexLinearViolation[], baseline: RegexLinearBaseline): RegexLinearBaseline {
  const evaluation = evaluateRegexLinear(violations, baseline);
  if (evaluation.added.length > 0) throw new Error("regex-linear: " + evaluation.added.length + " finding(s) above the baseline; the baseline only goes down");
  return { ...baselineFrom(violations, baseline.baselineCommit), description: baseline.description };
}

export function formatRegexLinearReport(report: RegexLinearRepoReport, evaluation: RegexLinearEvaluation, verbose: boolean): string {
  const lines = [
    "check:regex-linear: " + report.files + " files, " + report.sites.length + " regexes checked, " + report.dynamic.length +
      " dynamic RegExp(...) calls not resolvable (not checked), " + report.allowed.length + " allowed by " + REGEX_LINEAR_ALLOW +
      " comments, " + evaluation.open + " open (" + new Set(report.violations.map((v) => keyOf(v.file, patternOf(v)))).size + " file and pattern rows)",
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
  for (const e of evaluation.stale) lines.push("  FAIL stale baseline entry " + e.file + " " + e.pattern + " " + e.count + " -> " + e.current);
  if (evaluation.stale.length > 0) lines.push("  The baseline must match exactly: run node scripts/check-regex-linear.ts --update-baseline and commit the result.");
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

export interface GitRunResult {
  readonly ok: boolean;
  readonly out: string;
}

export type BaseBaselineRead =
  | { readonly kind: "absent" }
  | { readonly kind: "baseline"; readonly baseline: RegexLinearBaseline }
  | { readonly kind: "error"; readonly detail: string };

/**
 * Reads the baseline file at a base commit through git. Absent only when git ls-tree succeeds and lists nothing (the
 * base predates the file); a git error, an unreadable file or a file that is not a baseline is an error (fail closed).
 */
export function readBaseBaseline(commit: string, run: (gitArgs: readonly string[]) => GitRunResult): BaseBaselineRead {
  if (!/^[0-9a-f]{7,64}$/u.test(commit)) return { kind: "error", detail: "cannot resolve the base commit (" + JSON.stringify(commit) + ")" };
  const listed = run(["ls-tree", commit, "--", REGEX_LINEAR_BASELINE_FILE]);
  if (!listed.ok) return { kind: "error", detail: "git ls-tree " + commit + " failed" };
  if (listed.out === "") return { kind: "absent" };
  const shown = run(["show", commit + ":" + REGEX_LINEAR_BASELINE_FILE]);
  if (!shown.ok) return { kind: "error", detail: "cannot read " + commit + ":" + REGEX_LINEAR_BASELINE_FILE };
  let parsed: unknown;
  try {
    parsed = JSON.parse(shown.out);
  } catch (error) {
    return { kind: "error", detail: REGEX_LINEAR_BASELINE_FILE + " at " + commit + " is not JSON: " + (error as Error).message };
  }
  const findings = (parsed as { findings?: unknown } | null)?.findings;
  const valid =
    Array.isArray(findings) &&
    findings.every((e: unknown) => {
      const entry = e as { file?: unknown; pattern?: unknown; count?: unknown } | null;
      return typeof entry?.file === "string" && typeof entry.pattern === "string" && Number.isInteger(entry.count);
    });
  if (!valid) return { kind: "error", detail: REGEX_LINEAR_BASELINE_FILE + " at " + commit + " has no valid findings list" };
  return { kind: "baseline", baseline: parsed as RegexLinearBaseline };
}
