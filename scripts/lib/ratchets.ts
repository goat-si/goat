// Static quality ratchets adapted from goat-si/goat @ 916b5ccc1b2
// (oxlint-plugin-goat/codeBudget.ts, rules/{code-budget,react-effect-budget,no-manual-memo,
// no-native-title-tooltip,no-raw-resize-observer,no-unscoped-has,require-suppression-reason}.ts).
import * as NodeChildProcess from "node:child_process";
import * as NodeFS from "node:fs";
import * as NodePath from "node:path";
import ts from "typescript";

export const MAX_FILE_LINES = 1000;

export const RATCHET_IDS = [
  "rust-file-lines-over-1000",
  "rust-unimplemented-macros",
  "unwired-stub-placeholders",
  "file-lines-over-1000",
  "non-null-assertions",
  "casts-to-any",
  "react-effect-hooks",
  "manual-memo-directives",
  "manual-memo-hooks",
  "native-title-tooltips",
  "raw-resize-observer",
  "unscoped-css-has",
  "suppression-without-reason",
] as const;

export type RatchetId = (typeof RATCHET_IDS)[number];

export interface RatchetFinding {
  readonly ratchet: RatchetId;
  readonly file: string;
  readonly line: number;
  readonly detail: string;
}

export interface RatchetCeilingEntry {
  readonly max: number;
  readonly description: string;
}

export interface RatchetConfig {
  readonly baselineCommit: string;
  readonly ratchets: Readonly<Record<RatchetId, RatchetCeilingEntry>>;
}

export interface RatchetEvaluation {
  readonly id: RatchetId;
  readonly current: number;
  readonly max: number;
  readonly status: "pass" | "lowerable" | "fail";
  readonly description: string;
  readonly findings: readonly RatchetFinding[];
}

export const RATCHET_DESCRIPTIONS: Readonly<Record<RatchetId, string>> = {
  "rust-file-lines-over-1000": "Production Rust files exceeding 1000 lines",
  "rust-unimplemented-macros": "Rust todo! and unimplemented! outside tests",
  "unwired-stub-placeholders": "Unwired placeholder text and null snapshots",
  "file-lines-over-1000": "Authored TS/JS files exceeding 1000 lines (goat/code-budget)",
  "non-null-assertions": "Non-null assertions (x!) outside tests (goat/code-budget)",
  "casts-to-any": "Casts to any (x as any / <any>x) across authored files (goat/code-budget)",
  "react-effect-hooks": "Unjustified React effect hooks in apps/web (goat/react-effect-budget)",
  "manual-memo-directives": "React Compiler memo directives in apps/web (goat/no-manual-memo)",
  "manual-memo-hooks": "Manual useMemo/useCallback calls in apps/web (goat/no-manual-memo)",
  "native-title-tooltips": "Native HTML title attributes in apps/web JSX (goat/no-native-title-tooltip)",
  "raw-resize-observer": "Raw new ResizeObserver(...) calls in apps/web (goat/no-raw-resize-observer)",
  "unscoped-css-has": "Unanchored Tailwind :has(...) variants in apps/web (goat/no-unscoped-has)",
  "suppression-without-reason": "Lint/TS suppression directives without a reason (goat/require-suppression-reason)",
};

const CODE_FILE_PATTERN = /\.[cm]?[jt]sx?$/u;
const DECLARATION_FILE_PATTERN = /\.d\.[cm]?ts$/u;
const TEST_CODE_PATTERN =
  /(?:\.(?:test|spec)\.[cm]?[jt]sx?$)|(?:(?:^|\/)(?:test|tests|testUtils|testing|__tests__)\/)/u;
const GENERATED_PATTERN =
  /(?:(?:^|\/)_?generated\/)|(?:\.(?:gen|generated|graphql)\.[cm]?[jt]sx?$)/u;
const IGNORED_DIRS_PATTERN =
  /(?:^|\/)(?:dist|dist-electron|node_modules|build|coverage|\.vite-plus)\//u;
const AUTHORED_ROOT_PATTERN =
  /^(?:apps\/(?:web|desktop|engine-helper|forge-helper)|packages|scripts)\//u;

export function normalizeRepoPath(filePath: string): string {
  return filePath.replaceAll("\\", "/").replace(/^\.\//u, "");
}

export function isTestCode(filePath: string): boolean {
  return TEST_CODE_PATTERN.test(normalizeRepoPath(filePath));
}

export function isWebCode(filePath: string): boolean {
  return normalizeRepoPath(filePath).startsWith("apps/web/");
}

export function isBudgetedFile(filePath: string): boolean {
  const file = normalizeRepoPath(filePath);
  if (!CODE_FILE_PATTERN.test(file) || DECLARATION_FILE_PATTERN.test(file)) return false;
  if (!AUTHORED_ROOT_PATTERN.test(file)) return false;
  if (IGNORED_DIRS_PATTERN.test(file) || GENERATED_PATTERN.test(file)) return false;
  // Verbatim-lifted v1 trees are verified by scripts/v1-lift.py --check / manifest.json;
  // apps/web/src/v1/seam/** is GOAT 2 authored and stays in scope.
  if (file.startsWith("packages/v1/") || file.startsWith("apps/forge-helper/v1/")) return false;
  if (file.startsWith("apps/web/src/v1/") && !file.startsWith("apps/web/src/v1/seam/")) {
    return false;
  }
  return true;
}

export function countLines(text: string): number {
  let lines = 0;
  for (let index = text.indexOf("\n"); index !== -1; index = text.indexOf("\n", index + 1)) {
    lines++;
  }
  return text.length > 0 && !text.endsWith("\n") ? lines + 1 : lines;
}

const EFFECT_HOOKS = new Set(["useEffect", "useLayoutEffect", "useInsertionEffect"]);
const MANUAL_MEMO_HOOKS = new Set(["useCallback", "useMemo"]);
const MEMO_DIRECTIVES = new Set(["use memo", "use no memo", "use no forget"]);
const TITLE_IS_AN_ACCESSIBLE_NAME = new Set(["embed", "frame", "iframe", "math", "object"]);
const GLOBAL_OBJECTS = new Set(["globalThis", "window", "self"]);
const INTRINSIC_ELEMENT_PATTERN = /^[a-z]/u;
const JUSTIFIED_EFFECT_PATTERN =
  /(?:oxlint-disable-next-line[^\n]*goat\/react-effect-budget|ratchet-allow\s+react-effect-hooks)\s+--\s*\S/u;
const DIRECTIVE_COMMENT_PATTERN =
  /^\s*\*?\s*(?:(?:oxlint|eslint)-(?:disable|enable)|@ts-(?:expect-error|ignore|nocheck)|@effect-diagnostics|ratchet-allow)/u;
const TS_DIRECTIVE_PATTERN = /^\s*\*?\s*@ts-(?:expect-error|ignore|nocheck)(?![\w-])(.*)$/su;
const LINT_DISABLE_PATTERN =
  /^\s*\*?\s*(?:oxlint|eslint)-disable(?:-next-line|-line)?(?![\w-])(.*)$/su;
const EMPTY_COMMENT_PATTERN = /^[\s*]*$/u;

// Adapted from goat-si/goat @ 916b5ccc1b2 (oxlint-plugin-goat/rules/no-unscoped-has.ts).
const COMBINATOR_PATTERN = /[\s>+~]/u;
const NARROWING_PATTERN = /[.#[]|^[a-z]/iu;
const ROOT_COMPOUND_PATTERN = /^(?:html|body|:root)(?![\w-])/iu;
const GROUP_PREFIX_PATTERN = /(?:^|:)(?:group|peer)-$/u;
const ANCESTOR_PREFIX_PATTERN = /(?:^|:)in-$/u;
const ATTRIBUTE_PREFIX_PATTERN = /(?:^|:)(?:data|aria)-$/u;
const QUOTED_PATTERN = /(["'])(?:\\.|(?!\1).)*\1/gu;
const VARIANT_END_PATTERN = /^(?:\/[\w-]+)?:/u;

function variantGroups(token: string): Array<{ prefix: string; group: string }> {
  const groups: Array<{ prefix: string; group: string }> = [];
  let depth = 0;
  let start = -1;
  for (let index = 0; index < token.length; index++) {
    const char = token[index];
    if (char === "[") {
      if (depth === 0) start = index + 1;
      depth++;
    } else if (char === "]" && depth > 0) {
      depth--;
      if (depth === 0 && VARIANT_END_PATTERN.test(token.slice(index + 1))) {
        groups.push({ prefix: token.slice(0, start - 1), group: token.slice(start, index) });
      }
    }
  }
  return groups;
}

function closingParen(selector: string, open: number): number {
  let depth = 0;
  for (let index = open; index < selector.length; index++) {
    if (selector[index] === "(") depth++;
    else if (selector[index] === ")" && --depth === 0) return index;
  }
  return selector.length;
}

function isWrapperSubject(selector: string, from: number): boolean {
  let depth = 0;
  for (let index = from; index < selector.length; index++) {
    const char = selector[index] ?? "";
    if (char === "(") depth++;
    else if (char === ")") {
      if (depth === 0) return true;
      depth--;
    } else if (depth > 0) continue;
    else if (char === ",") return true;
    else if (COMBINATOR_PATTERN.test(char)) {
      const next = selector.slice(index).trimStart()[0];
      if (/\s/u.test(char) && (next === undefined || next === ")" || next === ",")) continue;
      return false;
    }
  }
  return true;
}

function hasCompounds(selector: string): string[] {
  const compounds: string[] = [];
  let index = selector.indexOf(":has(");
  while (index !== -1) {
    let compound = "";
    let depth = 0;
    let subjectEnd = closingParen(selector, index + ":has".length) + 1;
    let skippingBranch = false;
    for (let position = index - 1; position >= 0; position--) {
      const char = selector[position] ?? "";
      if (char === ")") depth++;
      else if (char === "(") {
        if (depth > 0) depth--;
        else {
          if (!isWrapperSubject(selector, subjectEnd)) break;
          skippingBranch = false;
          subjectEnd = closingParen(selector, position) + 1;
        }
      } else if (depth === 0 && char === ",") {
        skippingBranch = true;
        continue;
      } else if (depth === 0 && !skippingBranch && COMBINATOR_PATTERN.test(char)) break;
      if (!skippingBranch) compound = char + compound;
    }
    compounds.push(compound);
    index = selector.indexOf(":has(", index + 1);
  }
  return compounds;
}

function withoutNegations(compound: string): string {
  let result = "";
  let index = 0;
  while (index < compound.length) {
    if (!compound.startsWith(":not(", index)) {
      result += compound[index] ?? "";
      index++;
      continue;
    }
    let depth = 0;
    for (index += ":not".length; index < compound.length; index++) {
      if (compound[index] === "(") depth++;
      else if (compound[index] === ")" && --depth === 0) break;
    }
    index++;
  }
  return result;
}

export function findUnscopedHasVariants(text: string): string[] {
  if (!text.toLowerCase().includes(":has(")) return [];
  const offenders: string[] = [];
  for (const token of text.split(/\s+/u)) {
    for (const { prefix, group } of variantGroups(token)) {
      if (ATTRIBUTE_PREFIX_PATTERN.test(prefix)) continue;
      const relative = group.toLowerCase().replace(QUOTED_PATTERN, '""').replaceAll("_", " ");
      const owner = GROUP_PREFIX_PATTERN.test(prefix) ? ".group" : ".self";
      const selector = ANCESTOR_PREFIX_PATTERN.test(prefix)
        ? `:is(${relative.replaceAll("&", "*")}) .self`
        : relative.includes("&")
          ? relative.replaceAll("&", owner)
          : `${owner}:is(${relative})`;
      const unscoped = hasCompounds(selector).some((compound) => {
        const anchor = withoutNegations(compound);
        return !NARROWING_PATTERN.test(anchor) || ROOT_COMPOUND_PATTERN.test(anchor);
      });
      if (unscoped) offenders.push(`[${group}]`);
    }
  }
  return offenders;
}

function unwrapTypeNode(node: ts.TypeNode): ts.TypeNode {
  let current = node;
  while (ts.isParenthesizedTypeNode(current)) {
    current = current.type;
  }
  return current;
}

function unwrapExpression(node: ts.Expression): ts.Expression {
  let current = node;
  while (ts.isParenthesizedExpression(current)) {
    current = current.expression;
  }
  return current;
}

function calledHookName(expr: ts.Expression, allowed: ReadonlySet<string>): string | null {
  const callee = unwrapExpression(expr);
  if (ts.isIdentifier(callee)) {
    return allowed.has(callee.text) ? callee.text : null;
  }
  if (ts.isPropertyAccessExpression(callee) && allowed.has(callee.name.text)) {
    return callee.name.text;
  }
  return null;
}

function isRawResizeObserverCallee(expr: ts.Expression): boolean {
  const callee = unwrapExpression(expr);
  if (ts.isIdentifier(callee)) return callee.text === "ResizeObserver";
  if (ts.isPropertyAccessExpression(callee)) {
    return (
      ts.isIdentifier(callee.expression) &&
      GLOBAL_OBJECTS.has(callee.expression.text) &&
      callee.name.text === "ResizeObserver"
    );
  }
  if (ts.isElementAccessExpression(callee)) {
    return (
      ts.isIdentifier(callee.expression) &&
      GLOBAL_OBJECTS.has(callee.expression.text) &&
      ts.isStringLiteral(callee.argumentExpression) &&
      callee.argumentExpression.text === "ResizeObserver"
    );
  }
  return false;
}

function scriptKindFor(filePath: string): ts.ScriptKind {
  const lower = filePath.toLowerCase();
  if (lower.endsWith(".tsx")) return ts.ScriptKind.TSX;
  if (lower.endsWith(".jsx")) return ts.ScriptKind.JSX;
  if (lower.endsWith(".js") || lower.endsWith(".mjs") || lower.endsWith(".cjs")) {
    return ts.ScriptKind.JS;
  }
  return ts.ScriptKind.TS;
}

interface ScannedComment {
  readonly value: string;
  readonly startLine: number;
  readonly endLine: number;
  readonly startCol: number;
}

function scanComments(sourceFile: ts.SourceFile, text: string): ScannedComment[] {
  const seen = new Map<number, ts.CommentRange>();

  const record = (ranges: readonly ts.CommentRange[] | undefined): void => {
    if (!ranges) return;
    for (const range of ranges) {
      if (!seen.has(range.pos)) {
        seen.set(range.pos, range);
      }
    }
  };

  const visit = (node: ts.Node, skipLeading: boolean, skipTrailing: boolean): void => {
    if (
      node.kind === ts.SyntaxKind.JsxText ||
      node.kind === ts.SyntaxKind.JsxTextAllWhiteSpaces
    ) {
      return;
    }

    if (!skipLeading) {
      record(ts.getLeadingCommentRanges(text, node.pos));
    }
    if (
      !skipTrailing &&
      node.kind !== ts.SyntaxKind.TemplateHead &&
      node.kind !== ts.SyntaxKind.TemplateMiddle
    ) {
      record(ts.getTrailingCommentRanges(text, node.end));
    }

    if (ts.isJsxElement(node) || ts.isJsxFragment(node)) {
      for (const child of node.getChildren(sourceFile)) {
        if (child.kind === ts.SyntaxKind.SyntaxList) {
          for (const jsxChild of child.getChildren(sourceFile)) {
            visit(jsxChild, true, true);
          }
        } else {
          // Opening/closing tags border JSX text; only interior token boundaries are JS.
          visit(child, true, true);
        }
      }
      return;
    }

    const children = node.getChildren(sourceFile);
    for (let index = 0; index < children.length; index++) {
      const child = children[index];
      if (!child) continue;
      visit(
        child,
        skipLeading && index === 0,
        skipTrailing && index === children.length - 1,
      );
    }
  };

  visit(sourceFile, false, false);

  const sorted = [...seen.values()].sort((a, b) => a.pos - b.pos);
  const comments: ScannedComment[] = [];
  for (const range of sorted) {
    const raw = text.slice(range.pos, range.end);
    const value =
      range.kind === ts.SyntaxKind.SingleLineCommentTrivia
        ? raw.slice(2)
        : raw.slice(2, raw.endsWith("*/") ? -2 : undefined);
    const start = sourceFile.getLineAndCharacterOfPosition(range.pos);
    const end = sourceFile.getLineAndCharacterOfPosition(Math.max(range.pos, range.end - 1));
    comments.push({
      value,
      startLine: start.line + 1,
      endLine: end.line + 1,
      startCol: start.character,
    });
  }
  return comments;
}

function collectSuppressionFindings(
  file: string,
  sourceFile: ts.SourceFile,
  text: string,
  lines: readonly string[],
  findings: RatchetFinding[],
): void {
  const comments = scanComments(sourceFile, text);
  const ownLineCommentsByEndLine = new Map<number, ScannedComment>();
  for (const comment of comments) {
    const prefix = (lines[comment.startLine - 1] ?? "").slice(0, comment.startCol);
    if (prefix.trim() === "") {
      ownLineCommentsByEndLine.set(comment.endLine, comment);
    }
  }

  const explainedAbove = (directive: ScannedComment): boolean => {
    let above = ownLineCommentsByEndLine.get(directive.startLine - 1);
    while (
      above &&
      (DIRECTIVE_COMMENT_PATTERN.test(above.value) || EMPTY_COMMENT_PATTERN.test(above.value))
    ) {
      above = ownLineCommentsByEndLine.get(above.startLine - 1);
    }
    return above !== undefined;
  };

  for (const comment of comments) {
    const tsMatch = TS_DIRECTIVE_PATTERN.exec(comment.value);
    if (tsMatch) {
      const rest = (tsMatch[1] ?? "").replace(/^[\s:-]+/u, "").trim();
      if (!rest && !explainedAbove(comment)) {
        findings.push({
          ratchet: "suppression-without-reason",
          file,
          line: comment.startLine,
          detail: comment.value.trim(),
        });
      }
      continue;
    }
    const lintMatch = LINT_DISABLE_PATTERN.exec(comment.value);
    if (lintMatch) {
      const rest = lintMatch[1] ?? "";
      const hasInlineReason = /--\s*\S/u.test(rest);
      if (!hasInlineReason && !explainedAbove(comment)) {
        findings.push({
          ratchet: "suppression-without-reason",
          file,
          line: comment.startLine,
          detail: comment.value.trim(),
        });
      }
    }
  }
}

export function analyzeSource(filePath: string, text: string): RatchetFinding[] {
  const file = normalizeRepoPath(filePath);
  const findings: RatchetFinding[] = [];
  const lineCount = countLines(text);
  if (lineCount > MAX_FILE_LINES) {
    findings.push({
      ratchet: "file-lines-over-1000",
      file,
      line: lineCount,
      detail: `${lineCount} lines (> ${MAX_FILE_LINES})`,
    });
  }

  const sourceFile = ts.createSourceFile(file, text, ts.ScriptTarget.Latest, true, scriptKindFor(file));
  const lines = text.split("\n");
  const testFile = isTestCode(file);
  const webFile = isWebCode(file);

  collectSuppressionFindings(file, sourceFile, text, lines, findings);

  const lineOf = (node: ts.Node): number =>
    sourceFile.getLineAndCharacterOfPosition(node.getStart(sourceFile)).line + 1;

  const visit = (node: ts.Node): void => {
    if (!testFile && ts.isNonNullExpression(node)) {
      findings.push({
        ratchet: "non-null-assertions",
        file,
        line: lineOf(node),
        detail: "non-null assertion (!)",
      });
    }

    if (
      (ts.isAsExpression(node) || ts.isTypeAssertionExpression(node)) &&
      unwrapTypeNode(node.type).kind === ts.SyntaxKind.AnyKeyword
    ) {
      findings.push({
        ratchet: "casts-to-any",
        file,
        line: lineOf(node),
        detail: "cast to any",
      });
    }

    if (webFile) {
      if (
        ts.isExpressionStatement(node) &&
        ts.isStringLiteral(node.expression) &&
        MEMO_DIRECTIVES.has(node.expression.text)
      ) {
        findings.push({
          ratchet: "manual-memo-directives",
          file,
          line: lineOf(node),
          detail: JSON.stringify(node.expression.text),
        });
      }

      if (!testFile && ts.isCallExpression(node)) {
        const effectName = calledHookName(node.expression, EFFECT_HOOKS);
        if (effectName) {
          const line = lineOf(node);
          const above = lines[line - 2] ?? "";
          if (!JUSTIFIED_EFFECT_PATTERN.test(above)) {
            findings.push({
              ratchet: "react-effect-hooks",
              file,
              line,
              detail: effectName,
            });
          }
        }
        const memoName = calledHookName(node.expression, MANUAL_MEMO_HOOKS);
        if (memoName) {
          findings.push({
            ratchet: "manual-memo-hooks",
            file,
            line: lineOf(node),
            detail: memoName,
          });
        }
      }

      if (!testFile && ts.isNewExpression(node) && isRawResizeObserverCallee(node.expression)) {
        findings.push({
          ratchet: "raw-resize-observer",
          file,
          line: lineOf(node),
          detail: "new ResizeObserver(...)",
        });
      }

      if (
        !testFile &&
        (ts.isJsxOpeningElement(node) || ts.isJsxSelfClosingElement(node)) &&
        ts.isIdentifier(node.tagName) &&
        INTRINSIC_ELEMENT_PATTERN.test(node.tagName.text) &&
        !TITLE_IS_AN_ACCESSIBLE_NAME.has(node.tagName.text)
      ) {
        for (const attr of node.attributes.properties) {
          if (ts.isJsxAttribute(attr) && ts.isIdentifier(attr.name) && attr.name.text === "title") {
            findings.push({
              ratchet: "native-title-tooltips",
              file,
              line: lineOf(attr),
              detail: `<${node.tagName.text} title=...>`,
            });
          }
        }
      }

      if (
        !testFile &&
        (ts.isStringLiteral(node) ||
          ts.isNoSubstitutionTemplateLiteral(node) ||
          ts.isTemplateHead(node) ||
          ts.isTemplateMiddle(node) ||
          ts.isTemplateTail(node))
      ) {
        for (const variant of findUnscopedHasVariants(node.text)) {
          findings.push({
            ratchet: "unscoped-css-has",
            file,
            line: lineOf(node),
            detail: variant,
          });
        }
      }
    }

    ts.forEachChild(node, visit);
  };

  visit(sourceFile);
  return findings;
}

// Mask Rust comments and literals without changing offsets or line numbers. Nested block
// comments and raw strings are common in Rust source and must not look like macros.
function maskRust(text: string, keepStrings = false): string {
  const out = text.split("");
  const blank = (a: number, b: number) => { for (let k = a; k < b; k++) if (text[k] !== "\n") out[k] = " "; };
  for (let i = 0; i < text.length;) {
    const start = i;
    if (text.startsWith("//", i)) { i = text.indexOf("\n", i); if (i < 0) i = text.length; blank(start, i); continue; }
    if (text.startsWith("/*", i)) {
      i += 2; let depth = 1;
      while (i < text.length && depth) { if (text.startsWith("/*", i)) { depth++; i += 2; } else if (text.startsWith("*/", i)) { depth--; i += 2; } else i++; }
      if (depth) throw new Error("unterminated Rust block comment");
      blank(start, i); continue;
    }
    const raw = /^(?:b|c)?r(#{0,255})"/u.exec(text.slice(i));
    if (raw) {
      const end = '"' + raw[1]; const close = text.indexOf(end, i + raw[0].length);
      if (close < 0) throw new Error("unterminated Rust raw string");
      i = close + end.length; if (!keepStrings) blank(start, i); continue;
    }
    if (text[i] === '"' || ((text[i] === 'b' || text[i] === 'c') && text[i + 1] === '"')) {
      if (text[i] !== '"') i++;
      i++; let closed = false;
      while (i < text.length) { if (text[i] === "\\") i += 2; else if (text[i++] === '"') { closed = true; break; } }
      if (!closed) throw new Error("unterminated Rust string");
      if (!keepStrings) blank(start, i); continue;
    }
    // A character literal, unlike a lifetime, has a closing apostrophe.
    const ch = /^(?:b)?'(?:\\.|[^'\\\n])'/u.exec(text.slice(i));
    if (ch) { i += ch[0].length; blank(start, i); continue; }
    i++;
  }
  return out.join("");
}

function rustProductionMask(text: string, keepStrings = false): string {
  const code = maskRust(text);
  const out = maskRust(text, keepStrings).split("");
  const cfg = /#\s*\[\s*(?:cfg\s*\(\s*test\s*\)|(?:\w+::)*test)\s*\]\s*(?:(?:#\s*\[[^\]]*\]\s*)*)(?:(?:pub(?:\s*\([^)]*\))?\s+)?(?:async\s+)?(?:mod|fn)\s+\w+[^;{]*)([;{])/gu;
  for (const m of code.matchAll(cfg)) {
    let end = (m.index ?? 0) + m[0].length;
    if (m[1] === "{") { let depth = 1; while (end < code.length && depth) { if (code[end] === "{") depth++; else if (code[end] === "}") depth--; end++; } if (depth) throw new Error("unterminated Rust test item"); }
    for (let i = m.index ?? 0; i < end; i++) if (text[i] !== "\n") out[i] = " ";
  }
  return out.join("");
}

const PLACEHOLDER = /\b(?:not available yet|coming soon)\b/giu;
function addMatches(findings: RatchetFinding[], file: string, text: string, pattern: RegExp, ratchet: RatchetId): void {
  for (const m of text.matchAll(pattern)) findings.push({ ratchet, file, line: (text.slice(0, m.index).match(/\n/gu)?.length ?? 0) + 1, detail: m[0] });
}
export function analyzeRustSource(file: string, text: string): RatchetFinding[] {
  if (!isProductionRust(file)) return [];
  const findings: RatchetFinding[] = [];
  const lines = countLines(text);
  if (lines > MAX_FILE_LINES) findings.push({ ratchet: "rust-file-lines-over-1000", file, line: lines, detail: `${lines} lines (> ${MAX_FILE_LINES})` });
  addMatches(findings, file, rustProductionMask(text), /\b(?:todo|unimplemented)\s*!/gu, "rust-unimplemented-macros");
  addMatches(findings, file, rustProductionMask(text, true), PLACEHOLDER, "unwired-stub-placeholders");
  return findings;
}
function isProductionRust(file: string): boolean {
  return /^crates\/.*\.rs$/u.test(file) && !isTestCode(file) && !/(?:^|\/)tests?\.rs$/u.test(file) && !/(?:^|\/)(?:target|generated|_generated|build|examples|benches)\//u.test(file) && !/(?:_test|_tests|\.test)\.rs$/u.test(file);
}
function isProductionApp(file: string): boolean {
  return /^(?:apps|crates)\//u.test(file) && CODE_FILE_PATTERN.test(file) && !DECLARATION_FILE_PATTERN.test(file) && !isTestCode(file) && !IGNORED_DIRS_PATTERN.test(file) && !GENERATED_PATTERN.test(file);
}
export function analyzePlaceholderSource(file: string, text: string): RatchetFinding[] {
  if (!isProductionApp(file)) return [];
  const source = ts.createSourceFile(file, text, ts.ScriptTarget.Latest, true, scriptKindFor(file));
  const diagnostics = (source as ts.SourceFile & { parseDiagnostics: readonly ts.Diagnostic[] }).parseDiagnostics;
  const diagnostic = diagnostics[0];
  if (diagnostic) throw new Error(`${file}: parse error: ${ts.flattenDiagnosticMessageText(diagnostic.messageText, " ")}`);
  const findings: RatchetFinding[] = [];
  const visit = (node: ts.Node): void => {
    if (ts.isStringLiteral(node) || ts.isNoSubstitutionTemplateLiteral(node) || ts.isJsxText(node) || ts.isTemplateHead(node) || ts.isTemplateMiddle(node) || ts.isTemplateTail(node)) {
      const start = node.getStart(source);
      const part = text.slice(start, node.end);
      for (const m of part.matchAll(PLACEHOLDER)) findings.push({ ratchet: "unwired-stub-placeholders", file, line: source.getLineAndCharacterOfPosition(start + (m.index ?? 0)).line + 1, detail: m[0] });
    }
    if (ts.isJsxAttribute(node) && node.name.getText(source) === "snapshot" && node.initializer && ts.isJsxExpression(node.initializer) && node.initializer.expression?.kind === ts.SyntaxKind.NullKeyword) findings.push({ ratchet: "unwired-stub-placeholders", file, line: source.getLineAndCharacterOfPosition(node.getStart(source)).line + 1, detail: "snapshot={null}" });
    ts.forEachChild(node, visit);
  };
  visit(source);
  return findings;
}

export function listBudgetedRepoFiles(repoRoot: string): string[] {
  const raw = NodeChildProcess.execFileSync(
    "git",
    ["ls-files", "-z", "--cached", "--others", "--exclude-standard"],
    { cwd: repoRoot, encoding: "utf8", maxBuffer: 64 * 1024 * 1024 },
  );
  const unique = new Set<string>();
  for (const entry of raw.split("\0")) {
    if (entry.length === 0 || !(isBudgetedFile(entry) || isProductionRust(entry) || isProductionApp(entry))) continue;
    try {
      if (NodeFS.statSync(NodePath.join(repoRoot, entry)).isFile()) {
        unique.add(entry);
      }
    } catch (error) {
      if ((error as NodeJS.ErrnoException).code !== "ENOENT") throw error;
      // A tracked deletion is not part of the working tree.
    }
  }
  return [...unique].sort();
}

export function measureRepoRatchets(
  repoRoot: string,
  files: readonly string[] = listBudgetedRepoFiles(repoRoot),
): Readonly<Record<RatchetId, RatchetFinding[]>> {
  const byRatchet: Record<RatchetId, RatchetFinding[]> = {
    "rust-file-lines-over-1000": [],
    "rust-unimplemented-macros": [],
    "unwired-stub-placeholders": [],
    "file-lines-over-1000": [],
    "non-null-assertions": [],
    "casts-to-any": [],
    "react-effect-hooks": [],
    "manual-memo-directives": [],
    "manual-memo-hooks": [],
    "native-title-tooltips": [],
    "raw-resize-observer": [],
    "unscoped-css-has": [],
    "suppression-without-reason": [],
  };

  for (const file of files) {
    const text = NodeFS.readFileSync(NodePath.join(repoRoot, file), "utf8");
    const findings = file.endsWith(".rs") ? analyzeRustSource(file, text) : [
      ...(isBudgetedFile(file) ? analyzeSource(file, text) : []),
      ...analyzePlaceholderSource(file, text),
    ];
    for (const finding of findings) {
      byRatchet[finding.ratchet].push(finding);
    }
  }
  return byRatchet;
}

export function evaluateRatchets(
  measured: Readonly<Record<RatchetId, readonly RatchetFinding[]>>,
  config: RatchetConfig,
): RatchetEvaluation[] {
  return RATCHET_IDS.map((id) => {
    const findings = measured[id];
    const ceiling = config.ratchets[id];
    const current = findings.length;
    const max = ceiling.max;
    const status = current > max ? "fail" : current < max ? "lowerable" : "pass";
    return {
      id,
      current,
      max,
      status,
      description: ceiling.description,
      findings,
    };
  });
}

export function formatRatchetReport(
  evaluations: readonly RatchetEvaluation[],
  scannedFiles: number,
  options?: { readonly verbose?: boolean },
): string {
  const lines: string[] = [];
  const nameWidth = Math.max(...evaluations.map((item) => item.id.length), 10);
  lines.push(`GOAT 2 Ratchets (${scannedFiles} source files scanned)`);
  lines.push("");
  for (const item of evaluations) {
    const tag =
      item.status === "fail" ? "FAIL     " : item.status === "lowerable" ? "LOWERABLE" : "PASS     ";
    const ratio = `${String(item.current).padStart(4)} / ${String(item.max).padEnd(4)}`;
    lines.push(`  [${tag}] ${item.id.padEnd(nameWidth)}  ${ratio}  ${item.description}`);
  }

  const failures = evaluations.filter((item) => item.status === "fail");
  if (failures.length > 0) {
    lines.push("");
    lines.push("Ratchet regressions (current > max):");
    for (const item of failures) {
      lines.push(`  ${item.id}: ${item.current} / ${item.max} (+${item.current - item.max})`);
      for (const finding of item.findings.slice(0, 20)) {
        lines.push(`    - ${finding.file}:${finding.line} (${finding.detail})`);
      }
      if (item.findings.length > 20) {
        lines.push(`    ... and ${item.findings.length - 20} more`);
      }
    }
  } else if (options?.verbose) {
    lines.push("");
    for (const item of evaluations) {
      if (item.findings.length === 0) continue;
      lines.push(`  ${item.id} (${item.current} / ${item.max}):`);
      for (const finding of item.findings.slice(0, 10)) {
        lines.push(`    - ${finding.file}:${finding.line} (${finding.detail})`);
      }
      if (item.findings.length > 10) {
        lines.push(`    ... and ${item.findings.length - 10} more`);
      }
    }
  }

  const lowerable = evaluations.filter((item) => item.status === "lowerable");
  if (failures.length === 0 && lowerable.length > 0) {
    lines.push("");
    lines.push(
      `Tip: ${lowerable.length} ratchet(s) improved below ceiling; run \`node scripts/check-ratchets.ts --lower\` to lock in the gains.`,
    );
  }
  return lines.join("\n");
}
