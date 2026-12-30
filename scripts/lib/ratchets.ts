// Static quality ratchets adapted from goat-si/goat @ 916b5ccc1b2
// (oxlint-plugin-goat/codeBudget.ts, rules/{code-budget,react-effect-budget,no-manual-memo,
// no-native-title-tooltip,no-raw-resize-observer,no-unscoped-has,require-suppression-reason}.ts).
import * as NodeChildProcess from "node:child_process";
import * as NodeFS from "node:fs";
import * as NodePath from "node:path";
import ts from "typescript";
import { windowsSpawnFindings } from "./ratchet-windows-spawns.ts";
import { measureCrateLayers } from "./ratchet-crate-layers.ts";
import { windowsReadonlySyncFindings, windowsSplitPathsFindings } from "./ratchet-windows-sync.ts";

import {
  CODE_FILE_PATTERN, DECLARATION_FILE_PATTERN, MAX_FILE_LINES, analyzePlaceholderSource, analyzeRustSource, countLines,
  isBudgetedFile, isProductionApp, isProductionRust, isTestCode, isWebCode,
  rustModuleDeclarations, rustTestOnlyFiles, rustTestSourceModules,
  normalizeRepoPath, scriptKindFor, spreadsLiteralTitle, staleAllowlistFindings,
} from "./ratchet-source.ts";
import { analyzeOsSideEffects, isOsSideEffectSource } from "./os-side-effects.ts";
import { measurePromptBudget } from "./ratchets-prompt-budget.ts";
import { loadWebCompiler, measureReactCompilerRatchets } from "./react-compiler-bailouts.ts";
import { measureHostFacadeLines } from "./ratchet-host-facade.ts";
import { measurePartHotW4, PART_HOT_W4_DESCRIPTIONS, PART_HOT_W4_RATCHET_IDS } from "./ratchet-part-hot-w4.ts";
import { LIFTED_WEB_FILES } from "./web-lift-manifest.ts";
import { CLIENT_CORE_DESCRIPTIONS, CLIENT_CORE_RATCHET_IDS, measureClientCoreRatchets } from "./ratchet-client-core.ts";
import { HOT_MAP_CONTEXT_READERS, PERF_SAFETY_DESCRIPTIONS, PERF_SAFETY_RATCHET_IDS, hotMapContextReaderStaleFindings, measureLiftedPerfSafety, perfSafetyFindings } from "./ratchet-perf-safety.ts";
import { LATTICE_DESCRIPTIONS, LATTICE_RATCHET_IDS, measureLatticeRatchets } from "./ratchet-lattice.ts";
import { FEATURE_DESCRIPTIONS, FEATURE_RATCHET_IDS, measureFeatureRatchets } from "./ratchet-features.ts";
import { NATIVE_MOBILE_DESCRIPTIONS, NATIVE_MOBILE_RATCHET_IDS, measureNativeMobileRatchets } from "./ratchet-native-mobile.ts";
import { RECESSED_PRECISION_DESCRIPTION, RECESSED_PRECISION_RATCHET_ID, measureRecessedPrecisionRatchet } from "./ratchet-recessed-precision.ts";
import { REGEX_LINEAR_ALLOW_DESCRIPTION, REGEX_LINEAR_ALLOW_RATCHET_ID, measureRegexLinearAllowComments } from "./regex-linear-scan.ts";
import { REPORT_ONLY_RATCHET_IDS, TEST_BLOAT_DESCRIPTIONS, TEST_BLOAT_RATCHET_IDS, measureTestBloatRatchets } from "./ratchet-test-bloat.ts";
export { measureCrateLayers } from "./ratchet-crate-layers.ts";
export { MAX_FILE_LINES, analyzePlaceholderSource, analyzeRustSource, countLines,
  isBudgetedFile, isTestCode, isWebCode, normalizeRepoPath, staleAllowlistFindings, stalePlaceholderWaitStateFindings } from "./ratchet-source.ts";

export const RATCHET_IDS = [
  "rust-file-lines-over-1000",
  "rust-file-lines-over-5000",
  "rust-unimplemented-macros",
  "rust-production-unwrap-expect",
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
  "raw-engine-cwd-reads",
  "goat2-host-src-lines",
  "crates-without-layer",
  "crate-layer-violations",
  "production-pre-exec",
  "unlocked-spawns-and-pipes",
  "windows-visible-child",
  "windows-readonly-sync",
  "windows-split-paths",
  "os-side-effect-apis",
  "prompt-budget",
  "react-compiler-bailouts",
  "react-compiler-unlisted-bailouts",
  "use-render-phase-calls",
  ...PART_HOT_W4_RATCHET_IDS,
  ...CLIENT_CORE_RATCHET_IDS,
  ...PERF_SAFETY_RATCHET_IDS,
  ...LATTICE_RATCHET_IDS,
  ...FEATURE_RATCHET_IDS, ...NATIVE_MOBILE_RATCHET_IDS, RECESSED_PRECISION_RATCHET_ID, REGEX_LINEAR_ALLOW_RATCHET_ID, ...TEST_BLOAT_RATCHET_IDS,
] as const;

export type RatchetId = (typeof RATCHET_IDS)[number];

export interface RatchetFinding {
  readonly ratchet: RatchetId;
  readonly file: string;
  readonly line: number;
  readonly detail: string;
  /** How much this finding adds to the ratchet's count (default 1); a line-count ratchet uses one finding per file. */
  readonly weight?: number;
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
  readonly status: "pass" | "lowerable" | "fail" | "report";
  readonly description: string;
  readonly findings: readonly RatchetFinding[];
}

export const RATCHET_DESCRIPTIONS: Readonly<Record<RatchetId, string>> = {
  "rust-file-lines-over-1000": "Production Rust files exceeding 1000 lines",
  "rust-file-lines-over-5000": "Production Rust files exceeding 5000 lines: giant files only get split (PART_HOT W3)",
  "rust-unimplemented-macros": "Rust todo! and unimplemented! outside tests",
  "rust-production-unwrap-expect":
    ".unwrap() and .expect( calls in production Rust under crates/*/src: test files, #[cfg(test)] code and modules, comments and strings excluded (scripts/lib/ratchet-source.ts)",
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
  "raw-engine-cwd-reads": "Raw engine.cwd reads in goat2-host/web outside the resolver and explicit allowlist",
  "goat2-host-src-lines": "Lines in crates/goat2-host/src: the facade only shrinks while it is split (PART_HOT)",
  "crates-without-layer": "Workspace crates without [package.metadata.goat2] layer (scripts/check-layers.py)",
  "crate-layer-violations": "Crate dependencies on a higher or unlisted same layer (scripts/check-layers.py)",
  "production-pre-exec":
    "Command::pre_exec in production Rust outside PRE_EXEC_ALLOWLIST (forces fork on macOS; scripts/lib/ratchet-source.ts)",
  "unlocked-spawns-and-pipes":
    "Child spawns, pipes and socketpairs in production Rust outside goat2_engine_api::spawn_guard beyond SPAWN_GUARD_ALLOWLIST (macOS CLOEXEC leak)",
  "windows-visible-child": "Production child process creation without Windows console hiding",
  "windows-readonly-sync":
    "Production Rust syncing a read-only File::open handle (a folder) outside cfg(unix): ERROR_ACCESS_DENIED on Windows (docs/design/windows-landmine-audit.md WA-1)",
  "windows-split-paths":
    "Production Rust calling std::env::split_paths instead of goat2_engine_api::path_env::split_paths: an unmatched quote hides the rest of PATH on Windows (docs/design/windows-landmine-audit.md WA-7)",
  "os-side-effect-apis":
    "OS prompt, window, focus, sound, sleep, background-item and non-loopback listen APIs beyond OS_SIDE_EFFECT_ALLOWLIST (docs/design/os-side-effects.md)",
  "prompt-budget":
    "Bytes of resident agent prompt text and tool listing: instructions.rs string literals, resident skill cores, goat_call Common paths list and the MCP tools listed to every engine with their contract schemas (scripts/lib/ratchets-prompt-budget.ts)",
  "react-compiler-bailouts":
    "apps/web/src components and hooks React Compiler leaves uncompiled (fresh identities every render; scripts/react-compiler-bailouts.ts)",
  "react-compiler-unlisted-bailouts":
    "React Compiler bailouts missing from scripts/react-compiler-bailouts.json, and entries there that compile now",
  "use-render-phase-calls": "useRenderPhase(...) calls in apps/web production code: render-time reads and writes kept out of React Compiler's caching (apps/web/src/lib/renderPhase.ts); each is an escape hatch, so the count only goes down",
  ...PART_HOT_W4_DESCRIPTIONS,
  ...CLIENT_CORE_DESCRIPTIONS,
  ...PERF_SAFETY_DESCRIPTIONS,
  ...LATTICE_DESCRIPTIONS,
  ...FEATURE_DESCRIPTIONS, ...NATIVE_MOBILE_DESCRIPTIONS,
  [RECESSED_PRECISION_RATCHET_ID]: RECESSED_PRECISION_DESCRIPTION,
  [REGEX_LINEAR_ALLOW_RATCHET_ID]: REGEX_LINEAR_ALLOW_DESCRIPTION, ...TEST_BLOAT_DESCRIPTIONS,
};

const EFFECT_HOOKS = new Set(["useEffect", "useLayoutEffect", "useInsertionEffect"]);
const MANUAL_MEMO_HOOKS = new Set(["useCallback", "useMemo"]);
const RENDER_PHASE_HOOKS = new Set(["useRenderPhase"]);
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

const MAY_HAVE_SUPPRESSION_DIRECTIVE = /@ts-(?:expect-error|ignore|nocheck)|(?:oxlint|eslint)-disable/u;

function collectSuppressionFindings(
  file: string,
  sourceFile: ts.SourceFile,
  text: string,
  lines: readonly string[],
  findings: RatchetFinding[],
): void {
  if (!MAY_HAVE_SUPPRESSION_DIRECTIVE.test(text)) return;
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

export function analyzeSource(filePath: string, text: string, existingSourceFile?: ts.SourceFile): RatchetFinding[] {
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

  const sourceFile = existingSourceFile ?? ts.createSourceFile(file, text, ts.ScriptTarget.Latest, true, scriptKindFor(file));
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
          // A reason comment moves the hook to react-effect-hooks-justified, which is frozen too (Part 13 P13-0).
          const justified = JUSTIFIED_EFFECT_PATTERN.test(lines[line - 2] ?? "");
          findings.push({ ratchet: justified ? "react-effect-hooks-justified" : "react-effect-hooks", file, line, detail: effectName });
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
        if (calledHookName(node.expression, RENDER_PHASE_HOOKS)) findings.push({ ratchet: "use-render-phase-calls", file, line: lineOf(node), detail: "useRenderPhase" });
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
          const named = ts.isJsxAttribute(attr) && ts.isIdentifier(attr.name) && attr.name.text === "title";
          // A spread that builds { title } ({...{ title }}, {...(c ? { title } : {})}) reaches the DOM the same way.
          if (named || (ts.isJsxSpreadAttribute(attr) && spreadsLiteralTitle(attr.expression))) {
            const detail = named ? `<${node.tagName.text} title=...>` : `<${node.tagName.text} {...{ title }}>`;
            findings.push({ ratchet: "native-title-tooltips", file, line: lineOf(attr), detail });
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

export function listBudgetedRepoFiles(repoRoot: string): string[] {
  const raw = NodeChildProcess.execFileSync(
    "git",
    ["ls-files", "-z", "--cached", "--others", "--exclude-standard"],
    { cwd: repoRoot, encoding: "utf8", maxBuffer: 64 * 1024 * 1024 },
  );
  const unique = new Set<string>();
  for (const entry of raw.split("\0")) {
    if (entry.length === 0 || !(isBudgetedFile(entry) || isProductionRust(entry) || isProductionApp(entry) || isOsSideEffectSource(entry) || /^pen\/.*\.go$/u.test(entry))) continue;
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
  const byRatchet = {
    ...(Object.fromEntries(RATCHET_IDS.map((id) => [id, [] as RatchetFinding[]])) as Record<RatchetId, RatchetFinding[]>),
    ...measurePartHotW4(repoRoot),
    ...measureClientCoreRatchets(repoRoot),
    ...measureLatticeRatchets(repoRoot),
    ...measureFeatureRatchets(repoRoot), ...measureNativeMobileRatchets(repoRoot), ...measureTestBloatRatchets(repoRoot),
  };

  const rustModules = new Map<string, ReturnType<typeof rustModuleDeclarations>>();
  for (const file of files) {
    const text = NodeFS.readFileSync(NodePath.join(repoRoot, file), "utf8");
    const budgeted = !file.endsWith(".rs") && !file.endsWith(".go") && isBudgetedFile(file);
    const shared = budgeted && isProductionApp(file) ? ts.createSourceFile(normalizeRepoPath(file), text, ts.ScriptTarget.Latest, true, scriptKindFor(file)) : undefined;
    const findings = file.endsWith(".rs") ? analyzeRustSource(file, text) : file.endsWith(".go") ? [] : [
      ...(budgeted ? analyzeSource(file, text, shared) : []),
      ...analyzePlaceholderSource(file, text, shared),
    ];
    findings.push(...windowsSpawnFindings(file, text));
    if (file.endsWith(".rs")) {
      findings.push(...windowsReadonlySyncFindings(file, text), ...windowsSplitPathsFindings(file, text));
      rustModules.set(file, rustModuleDeclarations(file, text));
    }
    for (const finding of [...findings, ...analyzeOsSideEffects(file, text), ...perfSafetyFindings(file, text)]) {
      byRatchet[finding.ratchet].push(finding);
    }
  }
  const testOnlyRust = rustTestOnlyFiles(new Map([...rustModules, ...rustTestSourceModules(repoRoot)]));
  byRatchet["rust-production-unwrap-expect"] = byRatchet["rust-production-unwrap-expect"].filter((f) => !testOnlyRust.has(f.file));
  byRatchet[RECESSED_PRECISION_RATCHET_ID].push(...measureRecessedPrecisionRatchet(repoRoot));
  byRatchet[REGEX_LINEAR_ALLOW_RATCHET_ID].push(...measureRegexLinearAllowComments(repoRoot));
  for (const finding of measureLiftedPerfSafety(repoRoot, files)) byRatchet[finding.ratchet].push(finding);
  byRatchet["raw-engine-cwd-reads"].push(...measureRawEngineCwdReads(repoRoot));
  byRatchet["hot-map-subscriptions"].push(...hotMapContextReaderStaleFindings(HOT_MAP_CONTEXT_READERS, (file) => (NodeFS.existsSync(NodePath.join(repoRoot, file)) ? NodeFS.readFileSync(NodePath.join(repoRoot, file), "utf8") : undefined)));
  byRatchet["production-pre-exec"].push(...staleAllowlistFindings(repoRoot));
  byRatchet["goat2-host-src-lines"].push(...measureHostFacadeLines(repoRoot));
  byRatchet["prompt-budget"].push(...measurePromptBudget(repoRoot));
  const transform = loadWebCompiler(NodePath.resolve(import.meta.dirname, "../.."));
  ({ bailouts: byRatchet["react-compiler-bailouts"], unlisted: byRatchet["react-compiler-unlisted-bailouts"] } = measureReactCompilerRatchets(repoRoot, { transform }));
  const layers = measureCrateLayers(repoRoot);
  byRatchet["crates-without-layer"].push(...layers.missing);
  byRatchet["crate-layer-violations"].push(...layers.violations);
  return byRatchet;
}

const ENGINE_CWD_PATTERN = /\bengine\??\.cwd\b/u;

/**
 * Explicit allowlist of non-test files permitted to reference `engine.cwd`, capped by exact
 * occurrence count so even allowlisted files cannot quietly add a new raw `engine.cwd` read.
 * Keys are repo paths: a PART_HOT lane that moves one of these files into a goat2-host-* crate
 * renames its key here in the same commit.
 */
export const ENGINE_CWD_ALLOWLIST: Readonly<
  Record<string, { readonly maxMatches: number; readonly reason: string }>
> = {
  "crates/goat2-host-core/src/worktree/wiring.rs": {
    maxMatches: 2,
    reason: "resolver engine_in_workspace and initial workspace creation",
  },
  "crates/goat2-host-worktree-runtime/src/worktree/wiring_cleanup.rs": {
    maxMatches: 1,
    reason: "cleanup project-root discovery (moved out of goat2-host-core/src/worktree/wiring.rs in P16-1 C2.2a)",
  },
  "crates/goat2-host-core/src/core/actor/permit.rs": {
    maxMatches: 6,
    reason: "reads resolved EngineConfig produced by engine_in_workspace(&card), never raw card.engine.cwd",
  },
  "crates/goat2-host-core/src/core/session_fence.rs": {
    maxMatches: 1,
    reason: "reads the SessionSpec that permit.rs built from the resolved EngineConfig, never raw card.engine.cwd",
  },
  "crates/goat2-host-core/src/core/commands/execute_2_3.rs": {
    maxMatches: 1,
    reason: "first-message workspace retry compares against initial_workspace(card.engine.cwd, strategy)",
  },
  "crates/goat2-host-mcp-dispatch/src/core/mcp_ops.rs": {
    maxMatches: 1,
    reason: "memory_remember keys shared project memory by project root rather than transient worktree",
  },
  "crates/goat2-host-mcp-dispatch/src/mcp/part5_ops.rs": {
    maxMatches: 1,
    reason: "worktree.handoff authorization resolves the repository root (w.root fallback engine.cwd)",
  },
  "crates/goat2-host-mcp-dispatch/src/mcp/part5_ops/worktree.rs": {
    maxMatches: 1,
    reason: "worktree.status resolves the repository root (w.root fallback engine.cwd); moved out of part5_ops.rs",
  },
  "crates/goat2-host-mcp-dispatch/src/mcp/part5_ops/thread_diff.rs": {
    maxMatches: 1,
    reason: "thread.diff resolves the worktree, then the repository root (w.root fallback engine.cwd); moved out of part5_ops.rs",
  },
  "crates/goat2-host-core/src/core/commands/worktree_handoff.rs": { maxMatches: 1, reason: "bind_worktree (from part5_ops.rs)" },
  "apps/web/src/host/threadCwd.ts": {
    maxMatches: 1,
    reason: "web thread cwd resolver fallback for non-worktree cards",
  },
  "apps/web/src/host/client/workspace.ts": {
    maxMatches: 1,
    reason: "legacy-worktree fail-closed save guard matching card.engine.cwd",
  },
  "apps/web/src/state/entities.ts": {
    maxMatches: 1,
    reason: "quietCardKeyOf change-detection tuple tracking both engineCwd and effectiveCwd",
  },
  "apps/web/src/threads/threadProject.ts": {
    maxMatches: 1,
    reason: "project breadcrumb title fallback when card has no registered project",
  },
  "apps/web/src/settings/ArchivedThreadsPage.tsx": {
    maxMatches: 2,
    reason: "archived threads grouping by project folder when projectId is null",
  },
  "apps/web/src/sidebar/ThreadSidebarList.tsx": {
    maxMatches: 2,
    reason: "sidebar fallback project group synthesis when projectId is null",
  },
  "apps/web/src/sidebar/cardShell.ts": {
    maxMatches: 1,
    reason: "sidebar fallback project id when projectId is null",
  },
  "apps/web/src/remoteProject.ts": {
    maxMatches: 1,
    reason: "a remote thread's repository folder name: its project root (engine cwd) when the card has no workspace root",
  },
  "crates/goat2-host-ports/src/core/repository_keys.rs": {
    maxMatches: 1,
    reason: "the repository key's folder: the project root (engine cwd) when the card has no workspace root; read-only git identity",
  },
  "apps/web/src/details/V1ThreadDetailsPopover.tsx": {
    maxMatches: 1,
    reason: "project lookup by workspaceRoot when card.projectId is null",
  },
  "apps/web/src/palette/search.ts": {
    maxMatches: 2,
    reason: "projectNameOf lookup by workspaceRoot when card.projectId is null",
  },
  "apps/web/src/terminal/projectScripts.tsx": {
    maxMatches: 1,
    reason: "threadProjectScriptsOf project lookup by workspaceRoot when card.projectId is null",
  },
};

function isRustOrWebProductionFile(file: string): boolean {
  const norm = normalizeRepoPath(file);
  // goat2-host and the goat2-host-* crates split out of it (PART_HOT).
  if (/^crates\/goat2-host(?:-[a-z0-9-]+)?\/src\//u.test(norm) && norm.endsWith(".rs")) {
    // The fake engine (engine/fake/) is a test fixture, not production.
    if (norm.endsWith("_tests.rs") || norm.endsWith("/tests.rs") || norm.startsWith("crates/goat2-host-engines/src/engine/fake/")) {
      return false;
    }
    return true;
  }
  if (norm.startsWith("apps/web/src/") && CODE_FILE_PATTERN.test(norm) && !DECLARATION_FILE_PATTERN.test(norm)) {
    if (isTestCode(norm) || LIFTED_WEB_FILES.has(norm)) {
      return false;
    }
    // The fake host (fakeHost.ts and its fake-host/ layers) and the demo world are demo fixtures, not production.
    if (norm === "apps/web/src/host/fakeHost.ts" || norm.startsWith("apps/web/src/host/fake-host/") || norm === "apps/web/src/host/demoWorld.ts") {
      return false;
    }
    return true;
  }
  return false;
}

export function scanRawEngineCwdInText(file: string, text: string): RatchetFinding[] {
  const norm = normalizeRepoPath(file);
  const lines = text.split(/\r?\n/u);
  const matches: Array<{ line: number; detail: string }> = [];
  const isRust = norm.endsWith(".rs");
  let inRustTestBlock = false;
  let rustTestOpened = false;
  let rustTestBraceDepth = 0;
  let inBlockComment = false;

  for (let i = 0; i < lines.length; i++) {
    const raw = lines[i] ?? "";
    const trimmed = raw.trim();
    if (
      isRust &&
      !inRustTestBlock &&
      /^#\[cfg\(.*\btest\b.*\)\]/u.test(trimmed) &&
      !/not\s*\(\s*test\s*\)/u.test(trimmed)
    ) {
      const next = lines[i + 1]?.trim() ?? "";
      if (/^(?:pub(?:\([^)]*\))?\s+)?mod\s+\w+\s*(?:\{|$)/u.test(next) && !next.endsWith(";")) {
        inRustTestBlock = true;
        rustTestOpened = false;
        rustTestBraceDepth = 0;
        continue;
      }
    }
    if (inRustTestBlock) {
      for (const ch of raw) {
        if (ch === "{") {
          rustTestBraceDepth++;
          rustTestOpened = true;
        } else if (ch === "}") {
          rustTestBraceDepth--;
        }
      }
      if (rustTestOpened && rustTestBraceDepth <= 0) {
        inRustTestBlock = false;
        rustTestOpened = false;
        rustTestBraceDepth = 0;
      }
      continue;
    }

    // Strip simple line/block comments so doc comments explaining the rule do not trip the ratchet.
    let code = raw;
    if (inBlockComment) {
      const end = code.indexOf("*/");
      if (end === -1) continue;
      code = code.slice(end + 2);
      inBlockComment = false;
    }
    const blockStart = code.indexOf("/*");
    if (blockStart !== -1) {
      const blockEnd = code.indexOf("*/", blockStart + 2);
      if (blockEnd === -1) {
        code = code.slice(0, blockStart);
        inBlockComment = true;
      } else {
        code = code.slice(0, blockStart) + code.slice(blockEnd + 2);
      }
    }
    const lineComment = code.indexOf("//");
    if (lineComment !== -1) code = code.slice(0, lineComment);

    if (ENGINE_CWD_PATTERN.test(code)) {
      matches.push({ line: i + 1, detail: code.trim().slice(0, 100) });
    }
  }

  const allowed = ENGINE_CWD_ALLOWLIST[norm];
  const limit = allowed?.maxMatches ?? 0;
  if (matches.length <= limit) return [];
  return matches.slice(limit).map((m) => ({
    ratchet: "raw-engine-cwd-reads" as const,
    file: norm,
    line: m.line,
    detail: allowed
      ? `${m.detail} (exceeds allowlist cap ${limit} for ${norm})`
      : `${m.detail} (use ThreadCard::resolved_cwd / resolve_existing_thread_cwd / effectiveThreadCwd)`,
  }));
}

export function measureRawEngineCwdReads(repoRoot: string): RatchetFinding[] {
  const raw = NodeChildProcess.execFileSync(
    "git",
    ["ls-files", "-z", "--cached", "--others", "--exclude-standard", "crates", "apps/web/src"],
    { cwd: repoRoot, encoding: "utf8", maxBuffer: 64 * 1024 * 1024 },
  );
  const findings: RatchetFinding[] = [];
  for (const entry of raw.split("\0")) {
    if (entry.length === 0 || !isRustOrWebProductionFile(entry)) continue;
    const full = NodePath.join(repoRoot, entry);
    try {
      if (!NodeFS.statSync(full).isFile()) continue;
      const text = NodeFS.readFileSync(full, "utf8");
      findings.push(...scanRawEngineCwdInText(entry, text));
    } catch {
      // Skip paths deleted or inaccessible in the working tree.
    }
  }
  return findings;
}

export function evaluateRatchets(
  measured: Readonly<Record<RatchetId, readonly RatchetFinding[]>>,
  config: RatchetConfig,
): RatchetEvaluation[] {
  return RATCHET_IDS.map((id) => {
    const findings = measured[id];
    const ceiling = config.ratchets[id];
    const current = findings.reduce((sum, finding) => sum + (finding.weight ?? 1), 0);
    const max = ceiling.max;
    if (!Number.isSafeInteger(max) || max < 0) throw new Error(`Invalid ratchet ceiling for ${id}`);
    const status = REPORT_ONLY_RATCHET_IDS.has(id) ? "report"
      : current > max ? "fail" : current < max ? "lowerable" : "pass";
    return { id, current, max, status, description: ceiling.description, findings };
  });
}

export function formatRatchetReport(
  evaluations: readonly RatchetEvaluation[],
  scannedFiles: number,
  options?: { readonly verbose?: boolean },
): string {
  const count = ({ status, current, max }: RatchetEvaluation) =>
    status === "report" ? String(current) : `${String(current).padStart(4)} / ${String(max).padEnd(4)}`;
  const lines: string[] = [];
  const nameWidth = Math.max(...evaluations.map((item) => item.id.length), 10);
  lines.push(`GOAT 2 Ratchets (${scannedFiles} source files scanned)`);
  lines.push("");
  for (const item of evaluations) {
    const tag = item.status.toUpperCase().padEnd(9);
    lines.push(`  [${tag}] ${item.id.padEnd(nameWidth)}  ${count(item)}  ${item.description}`);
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
      lines.push(`  ${item.id} (${count(item).trim()}):`);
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
