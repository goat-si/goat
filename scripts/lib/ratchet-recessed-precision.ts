// Permanent CI regression ratchet for GOAT 2 Recessed Precision web invariants (Phase 18, DESIGN.md §1–§11).
// Independently enumerates ALL production files under apps/web/src/**/*.{ts,tsx,css} (including CSS, lifted TSX,
// and paper/parts files that listBudgetedRepoFiles/isBudgetedFile skip) and enforces a zero-regression ceiling (max: 0) on:
//   - INV-02: zero one-sided accent stripes (border-s-2/3/4, border-l-2/3/4, border-inline-start/left 2-4px, inset stripe shadows)
//   - INV-06: zero default backdrop-blur / backdrop-filter: blur(...) outside positive opt-in Liquid Glass selector arms
//   - INV-07: zero <12px CSS font-size (standalone or embedded), Tailwind text-[<12px], or positive numeric/string fontSize < 12
//   - INV-09: zero solar.ghost / solar.command / solar.brain / solar.rocket / solar.stars bindings in solar.generated consumers
//   - INV-10: zero standing will-change on ui/button.tsx & ui/dialog-styles.ts, zero CSS box-shadow/all transitions,
//             zero transition-shadow / transition-[...box-shadow...] in ui/*.tsx, and rowVisibility.css content-visibility: auto intact.
import * as NodeChildProcess from "node:child_process";
import * as NodeFS from "node:fs";
import * as NodePath from "node:path";
import ts from "typescript";
import { isTestCode, normalizeRepoPath } from "./ratchet-source.ts";
import type { RatchetFinding } from "./ratchets.ts";

export const RECESSED_PRECISION_RATCHET_ID = "recessed-precision-web-invariants" as const;

export const RECESSED_PRECISION_DESCRIPTION =
  "Recessed Precision web invariants across production apps/web/src/**/*.{ts,tsx,css} (incl. lifted files): zero INV-02 side accent stripes, zero INV-06 unguarded backdrop-blur/filter, zero INV-07 <12px font literals, zero INV-09 forbidden solar.* glyphs, zero INV-10 ui will-change / box-shadow transitions, and timeline/rowVisibility.css content-visibility: auto intact (scripts/lib/ratchet-recessed-precision.ts)";

const WEB_SRC_PREFIX = "apps/web/src/";
const SCANNED_EXT = /\.(?:[cm]?tsx?|css)$/u;
const GENERATED_FILE = /(?:^|\/)(?:generated\/|[^/]+\.gen\.[cm]?tsx?$|solar\.generated\.ts$)/u;

/**
 * Frozen shrink-only allowlist for generated Paper board reference slices & the 13px circular rail icon-corner
 * numeric count badge (`RailBadge`, DESIGN.md §8.1 non-reading indicator badge exception). Any new finding in these
 * files or any other `paper/parts/` file fails the ratchet.
 */
export const RECESSED_PRECISION_PAPER_ALLOWLIST: Readonly<
  Record<string, { readonly maxFindings: number; readonly reason: string }>
> = {
  "apps/web/src/paper/parts/1OXX-1.tsx": {
    maxFindings: 1,
    reason: "unmounted Paper board reference QueueBanner (not imported by runtime P.*)",
  },
  "apps/web/src/paper/parts/1NEM-1.tsx": {
    maxFindings: 1,
    reason: "unmounted Paper board reference ThreadModelChip (not imported by runtime P.*)",
  },
  "apps/web/src/paper/parts/2R-1.tsx": {
    maxFindings: 2,
    reason: "RailBadge (8.5px non-reading 13px circular rail icon-corner numeric count badge, DESIGN.md §8.1) + unmounted PinnedTile reference",
  },
};

const OPT_IN_GLASS_CSS_FILES = new Set([
  "apps/web/src/appearance/liquidGlass.css",
  "apps/web/src/popup/popupPolish.css",
]);

const ROW_VISIBILITY_CSS = "apps/web/src/timeline/rowVisibility.css";
const WILL_CHANGE_GUARDED_FILES = new Set([
  "apps/web/src/components/ui/button.tsx",
  "apps/web/src/components/ui/dialog-styles.ts",
]);

const INV02_TS_PATTERNS: ReadonlyArray<{ readonly re: RegExp; readonly label: string }> = [
  { re: /\bborder-[sl]-(?:[234]|\[[234]px\])(?![\w-])/gu, label: "INV-02 one-sided Tailwind accent stripe" },
  { re: /\bborderLeft\s*:\s*["'`][234]px\b/gu, label: "INV-02 inline borderLeft 2-4px stripe" },
  { re: /\bshadow-\[inset_[234]px_0/gu, label: "INV-02 inset-shadow side accent stripe" },
];
const INV02_CSS_RE = /\bborder-(?:inline-start|left)(?:-width)?\s*:\s*[234]px\b/gu;

const INV06_TS_PATTERNS: ReadonlyArray<{ readonly re: RegExp; readonly label: string }> = [
  { re: /\bbackdrop-blur(?!-none\b)(?:-[\w[\]./%-]+)?/gu, label: "INV-06 unguarded backdrop-blur class" },
  { re: /\[backdrop-filter\s*:\s*[^\]\n]*blur\(/gu, label: "INV-06 arbitrary [backdrop-filter:blur(...)]" },
  { re: /\b(?:Webkit)?[Bb]ackdropFilter\s*:\s*["'`][^"'`\n]*blur\(/gu, label: "INV-06 inline backdropFilter blur" },
];

const INV07_CSS_RE = /\bfont-size\s*:\s*(?:[0-9]|1[01])(?:\.[0-9]+)?px\b/gu;
const INV07_TS_PATTERNS: ReadonlyArray<{ readonly re: RegExp; readonly label: string }> = [
  { re: /\btext-\[(?:[0-9]|1[01])(?:\.[0-9]+)?px\]/gu, label: "INV-07 Tailwind text-[<12px]" },
  // Allow fontSize: 0 (hidden caret/measurement spans such as WordDocument.tsx); forbid positive <12px numeric & string literals.
  { re: /\bfontSize\s*:\s*(?:[1-9]|1[01])(?:\.[0-9]+)?(?=\s*[,}\n])/gu, label: "INV-07 inline numeric fontSize < 12" },
  { re: /\bfontSize\s*:\s*["'`](?:[1-9]|1[01])(?:\.[0-9]+)?px["'`]/gu, label: "INV-07 inline string fontSize < 12px" },
  { re: /\bfont-size\s*:\s*(?:[0-9]|1[01])(?:\.[0-9]+)?px\b/gu, label: "INV-07 embedded CSS font-size < 12px" },
];

const SOLAR_GENERATED_IMPORT_RE = /from\s+["'][^"']*solar\.generated(?:\.ts)?["']/u;
const INV09_FORBIDDEN_SOLAR_RE =
  /\bsolar(?:\.(?:ghost|command|brain|rocket|stars)\b|\[\s*["'](?:ghost|command|brain|rocket|stars)["']\s*\])/gu;

const INV10_WILL_CHANGE_RE = /\bwill-change\b/gu;
const INV10_CSS_BOX_SHADOW_TRANSITION_RE = /\btransition(?:-property)?\s*:[^;{}]*\bbox-shadow\b/gu;
const INV10_CSS_TRANSITION_ALL_RE = /\btransition\s*:\s*all\b/gu;
const INV10_UI_SHADOW_TRANSITION_RE = /\btransition-shadow\b|\btransition-\[[^\]\n]*\bbox-shadow\b[^\]\n]*\]/gu;
const INV10_ROW_VISIBILITY_AUTO_RE = /\bcontent-visibility\s*:\s*auto\b/u;

/**
 * Raw-text prefilter for the TS/TSX path of analyzeRecessedPrecisionFile: when it returns false, no TS pattern above can
 * match the comment-stripped text, so the TypeScript parse in stripTsComments is skipped with identical findings.
 *
 * stripTsComments only overwrites characters with spaces at the same offsets (newlines kept). A blanked run is either a
 * comment, which starts with `/`, or an empty JsxExpression interior, which starts right after a `{` (and no `\s*` in
 * the TS patterns follows a `{`). Hence:
 *   - a non-whitespace character inside a stripped-text match is the same character in the raw text, so the
 *     whitespace-free patterns (INV-02 Tailwind stripe and inset shadow, INV-07 Tailwind text-[<12px]) and the literal
 *     anchors (borderLeft, backdrop-blur, backdrop-filter, [Bb]ackdropFilter, font-size, solar.generated, will-change,
 *     transition-shadow, transition-[) appear verbatim in the raw text;
 *   - where a pattern allows `\s*`, the raw text holds the same whitespace up to the first blanked character, which is
 *     a `/`, so the fontSize clause below accepts a `/` at every `\s*` position the INV-07 fontSize patterns allow.
 * Update this prefilter (and the isolated-sample unit test) whenever a TS pattern above changes.
 */
const TS_CANDIDATE_ANCHOR_RE =
  /border-[sl]-(?:[234]|\[[234]px\])|borderLeft|shadow-\[inset_[234]px_0|backdrop-blur|backdrop-filter|[Bb]ackdropFilter|text-\[(?:[0-9]|1[01])(?:\.[0-9]+)?px\]|fontSize\s*(?:\/|:\s*(?:\/|(?:[1-9]|1[01])(?:\.[0-9]+)?(?=\s*[,}\n/])|["'`](?:[1-9]|1[01])(?:\.[0-9]+)?px["'`]))|font-size|solar\.generated/u;
/** INV-10 anchors, checked only for the files where analyzeRecessedPrecisionFile applies the matching patterns. */
const WILL_CHANGE_ANCHOR = "will-change";
const UI_SHADOW_TRANSITION_ANCHOR_RE = /transition-shadow|transition-\[/u;

/**
 * Text that stripTsComments may rewrite even without `//` or `/*`, because an empty JsxExpression interior (`{ }`)
 * is blanked wholesale: TypeScript trivia other than " " and "\n" (TypeScript isWhiteSpaceSingleLine / isLineBreak)
 * and merge-conflict marker lines (TypeScript isConflictMarkerTrivia).
 */
const TS_REWRITABLE_TRIVIA_RE =
  /[\t\v\f\r\u0085\u00a0\u1680\u2000-\u200b\u2028\u2029\u202f\u205f\u3000\ufeff]|^(?:<{7}|={7}|>{7}|\|{7})/mu;

export function isRecessedPrecisionWebSource(filePath: string): boolean {
  const file = normalizeRepoPath(filePath);
  if (!file.startsWith(WEB_SRC_PREFIX)) return false;
  if (!SCANNED_EXT.test(file) || file.endsWith(".d.ts")) return false;
  if (isTestCode(file) || GENERATED_FILE.test(file)) return false;
  return true;
}

/** Blank CSS block comments while preserving every newline so reported line numbers stay exact. */
export function stripCssComments(text: string): string {
  if (!text.includes("/*")) return text;
  const out = text.split("");
  for (let i = 0; i < text.length; ) {
    if (text[i] === "/" && text[i + 1] === "*") {
      const start = i;
      i += 2;
      while (i < text.length && !(text[i] === "*" && text[i + 1] === "/")) i++;
      const end = Math.min(text.length, i + 2);
      for (let k = start; k < end; k++) if (text[k] !== "\n") out[k] = " ";
      i = end;
      continue;
    }
    i++;
  }
  return out.join("");
}

/**
 * Blank JS/TS/JSX line and block comments using TypeScript's real AST comment scanner so JSX text apostrophes
 * (e.g. `Don't`) and template literal expressions never desynchronize comment stripping. Preserves all newlines.
 */
export function stripTsComments(text: string, filePath = "file.tsx"): string {
  // Without `//`, `/*`, or rewritable trivia, TypeScript reports no comment ranges and every empty JsxExpression holds
  // only spaces and newlines, so the AST walk below would return `text` unchanged.
  if (!text.includes("//") && !text.includes("/*") && !TS_REWRITABLE_TRIVIA_RE.test(text)) return text;
  const kind = filePath.endsWith(".tsx")
    ? ts.ScriptKind.TSX
    : filePath.endsWith(".jsx")
      ? ts.ScriptKind.JSX
      : ts.ScriptKind.TS;
  const sourceFile = ts.createSourceFile(filePath, text, ts.ScriptTarget.Latest, false, kind);
  const out = text.split("");
  const seen = new Set<number>();
  const blankRanges = (ranges: readonly ts.CommentRange[] | undefined) => {
    if (!ranges) return;
    for (const range of ranges) {
      if (seen.has(range.pos)) continue;
      seen.add(range.pos);
      for (let k = range.pos; k < range.end; k++) {
        if (text[k] !== "\n") out[k] = " ";
      }
    }
  };
  const visit = (node: ts.Node): void => {
    if (node.kind !== ts.SyntaxKind.JsxText && node.kind !== ts.SyntaxKind.JsxTextAllWhiteSpaces) {
      blankRanges(ts.getLeadingCommentRanges(text, node.pos));
      blankRanges(ts.getTrailingCommentRanges(text, node.end));
      if (ts.isJsxExpression(node) && !node.expression) {
        // An empty JsxExpression (`{/* ... */}`) contains only whitespace and comments between `{` and `}`.
        for (let k = node.getStart(sourceFile) + 1; k < node.end - 1; k++) {
          if (text[k] !== "\n") out[k] = " ";
        }
      }
    }
    ts.forEachChild(node, visit);
  };
  visit(sourceFile);
  return out.join("");
}

function lineAt(text: string, index: number): number {
  let line = 1;
  for (let i = 0; i < index && i < text.length; i++) {
    if (text[i] === "\n") line++;
  }
  return line;
}

function pushMatches(
  findings: RatchetFinding[],
  file: string,
  text: string,
  re: RegExp,
  label: string,
): void {
  re.lastIndex = 0;
  for (const match of text.matchAll(re)) {
    const idx = match.index ?? 0;
    const snippet = match[0].replace(/\s+/gu, " ").trim().slice(0, 64);
    findings.push({
      ratchet: RECESSED_PRECISION_RATCHET_ID,
      file,
      line: lineAt(text, idx),
      detail: `${label}: ${snippet}`,
    });
  }
}

/** Split a CSS selector list by top-level commas (ignoring commas inside `(...)` and `[...]`). */
function splitTopLevelCommas(selectorList: string): string[] {
  const arms: string[] = [];
  let paren = 0;
  let bracket = 0;
  let quote: string | null = null;
  let start = 0;
  for (let i = 0; i < selectorList.length; i++) {
    const ch = selectorList[i] ?? "";
    if (quote !== null) {
      if (ch === "\\") {
        i++;
        continue;
      }
      if (ch === quote) quote = null;
      continue;
    }
    if (ch === '"' || ch === "'") quote = ch;
    else if (ch === "(") paren++;
    else if (ch === ")" && paren > 0) paren--;
    else if (ch === "[") bracket++;
    else if (ch === "]" && bracket > 0) bracket--;
    else if (ch === "," && paren === 0 && bracket === 0) {
      arms.push(selectorList.slice(start, i).trim());
      start = i + 1;
    }
  }
  const tail = selectorList.slice(start).trim();
  if (tail) arms.push(tail);
  return arms;
}

/** Remove every `:not(...)` pseudo-class argument (balanced parens) so negated selectors never satisfy positive checks. */
function stripNotPseudoClasses(selector: string): string {
  let result = "";
  let i = 0;
  while (i < selector.length) {
    if (selector.slice(i, i + 5).toLowerCase() === ":not(") {
      let depth = 0;
      i += 4;
      while (i < selector.length) {
        if (selector[i] === "(") depth++;
        else if (selector[i] === ")" && --depth === 0) {
          i++;
          break;
        }
        i++;
      }
      continue;
    }
    result += selector[i] ?? "";
    i++;
  }
  return result;
}

/** Extract top-level `:is(...)` / `:where(...)` bodies and return the outer selector without those wrappers. */
function extractPseudoWrappers(selector: string): { readonly outer: string; readonly bodies: string[] } {
  let outer = "";
  const bodies: string[] = [];
  let i = 0;
  while (i < selector.length) {
    const rest = selector.slice(i);
    const match = /^:(?:is|where)\(/iu.exec(rest);
    if (match) {
      const bodyStart = i + match[0].length;
      let depth = 1;
      let j = bodyStart;
      let quote: string | null = null;
      while (j < selector.length && depth > 0) {
        const ch = selector[j] ?? "";
        if (quote !== null) {
          if (ch === "\\") {
            j += 2;
            continue;
          }
          if (ch === quote) quote = null;
        } else if (ch === '"' || ch === "'") {
          quote = ch;
        } else if (ch === "(") {
          depth++;
        } else if (ch === ")") {
          depth--;
        }
        j++;
      }
      if (depth === 0) {
        bodies.push(selector.slice(bodyStart, j - 1));
        i = j;
        continue;
      }
    }
    outer += selector[i] ?? "";
    i++;
  }
  return { outer, bodies };
}

/**
 * Returns true iff a single CSS selector arm positively opts into Liquid Glass via
 * `[data-appearance-preset="liquid-glass"]` or `[data-liquid-glass]` (never `="false"` and never inside `:not(...)`).
 * Never falls back into searching raw mixed `:is(...)`/`:where(...)` contents: either the outer selector carries a
 * positive gate, or at least one `:is(...)`/`:where(...)` wrapper has EVERY branch recursively passing.
 */
function isPositiveOptInGlassArm(arm: string): boolean {
  const positive = stripNotPseudoClasses(arm);
  const { outer, bodies } = extractPseudoWrappers(positive);
  if (isPositiveSingleAttr(outer)) return true;
  return bodies.some((inner) => {
    const innerArms = splitTopLevelCommas(inner);
    return innerArms.length > 0 && innerArms.every((sub) => isPositiveOptInGlassArm(sub));
  });
}

function isPositiveSingleAttr(fragment: string): boolean {
  if (/\[data-appearance-preset\s*=\s*["']liquid-glass["']\s*\]/iu.test(fragment)) return true;
  // Accept `[data-liquid-glass]` or `[data-liquid-glass="true"]`, never `[data-liquid-glass="false"]`.
  if (/\[data-liquid-glass(?:\s*=\s*["']true["'])?\s*\]/iu.test(fragment)) return true;
  return false;
}

/**
 * Returns true iff a CSS rule prelude (not an `@`-rule) positively gates ALL of its comma-separated selector arms
 * behind explicit Liquid Glass opt-in attributes.
 */
export function isPositiveOptInGlassPrelude(prelude: string): boolean {
  const trimmed = prelude.trim();
  if (!trimmed || trimmed.startsWith("@")) return false;
  const arms = splitTopLevelCommas(trimmed);
  return arms.length > 0 && arms.every((arm) => isPositiveOptInGlassArm(arm));
}

/**
 * Scan comment-stripped CSS for any non-`none` `backdrop-filter: ...blur(...)` declaration,
 * allowing blur ONLY inside a positively gated Liquid Glass opt-in selector prelude in `OPT_IN_GLASS_CSS_FILES`.
 */
function collectUnguardedCssBlurFindings(file: string, strippedCss: string, findings: RatchetFinding[]): void {
  const canOptIn = OPT_IN_GLASS_CSS_FILES.has(file);
  const stack: string[] = [];
  let tokenStart = 0;
  let inQuote: string | null = null;

  for (let i = 0; i < strippedCss.length; i++) {
    const ch = strippedCss[i] ?? "";
    if (inQuote !== null) {
      if (ch === "\\") {
        i++;
        continue;
      }
      if (ch === inQuote) inQuote = null;
      continue;
    }
    if (ch === '"' || ch === "'") {
      inQuote = ch;
      continue;
    }
    if (ch === "{") {
      const prelude = strippedCss.slice(tokenStart, i).trim();
      stack.push(prelude);
      tokenStart = i + 1;
      continue;
    }
    if (ch === ";" || ch === "}") {
      const decl = strippedCss.slice(tokenStart, i);
      const blurMatch = /\b(?:-webkit-)?backdrop-filter\s*:[^;{}]*\bblur\(/iu.exec(decl);
      if (blurMatch) {
        const insideOptIn = canOptIn && stack.some((prelude) => isPositiveOptInGlassPrelude(prelude));
        if (!insideOptIn) {
          findings.push({
            ratchet: RECESSED_PRECISION_RATCHET_ID,
            file,
            line: lineAt(strippedCss, tokenStart + (blurMatch.index ?? 0)),
            detail: `INV-06 unguarded CSS backdrop-filter blur outside positive opt-in Liquid Glass selector: ${blurMatch[0].replace(/\s+/gu, " ").trim()}`,
          });
        }
      }
      if (ch === "}") stack.pop();
      tokenStart = i + 1;
    }
  }
}

/** Analyze one production apps/web/src file (.ts, .tsx, or .css) for Recessed Precision regressions. */
export function analyzeRecessedPrecisionFile(filePath: string, text: string): RatchetFinding[] {
  const file = normalizeRepoPath(filePath);
  if (!isRecessedPrecisionWebSource(file)) return [];
  const findings: RatchetFinding[] = [];

  if (file.endsWith(".css")) {
    const stripped = stripCssComments(text);
    pushMatches(findings, file, stripped, INV02_CSS_RE, "INV-02 CSS side accent stripe");
    collectUnguardedCssBlurFindings(file, stripped, findings);
    pushMatches(findings, file, stripped, INV07_CSS_RE, "INV-07 CSS font-size < 12px");
    pushMatches(findings, file, stripped, INV10_CSS_BOX_SHADOW_TRANSITION_RE, "INV-10 CSS box-shadow transition");
    pushMatches(findings, file, stripped, INV10_CSS_TRANSITION_ALL_RE, "INV-10 CSS transition: all");
    return findings;
  }

  const isUiPrimitiveTsx = file.startsWith("apps/web/src/components/ui/") && file.endsWith(".tsx");
  if (
    !TS_CANDIDATE_ANCHOR_RE.test(text) &&
    !(WILL_CHANGE_GUARDED_FILES.has(file) && text.includes(WILL_CHANGE_ANCHOR)) &&
    !(isUiPrimitiveTsx && UI_SHADOW_TRANSITION_ANCHOR_RE.test(text))
  ) {
    return findings;
  }
  const stripped = stripTsComments(text, file);
  for (const { re, label } of INV02_TS_PATTERNS) {
    pushMatches(findings, file, stripped, re, label);
  }
  for (const { re, label } of INV06_TS_PATTERNS) {
    pushMatches(findings, file, stripped, re, label);
  }
  for (const { re, label } of INV07_TS_PATTERNS) {
    pushMatches(findings, file, stripped, re, label);
  }
  if (SOLAR_GENERATED_IMPORT_RE.test(stripped)) {
    pushMatches(findings, file, stripped, INV09_FORBIDDEN_SOLAR_RE, "INV-09 forbidden solar.* glyph binding");
  }
  if (WILL_CHANGE_GUARDED_FILES.has(file)) {
    pushMatches(findings, file, stripped, INV10_WILL_CHANGE_RE, "INV-10 standing will-change on UI primitive");
  }
  if (isUiPrimitiveTsx) {
    pushMatches(findings, file, stripped, INV10_UI_SHADOW_TRANSITION_RE, "INV-10 box-shadow transition on UI primitive");
  }
  return findings;
}

export function listRecessedPrecisionWebFiles(repoRoot: string): string[] {
  const raw = NodeChildProcess.execFileSync(
    "git",
    ["ls-files", "-z", "--cached", "--others", "--exclude-standard", "--", "apps/web/src"],
    { cwd: repoRoot, encoding: "utf8", maxBuffer: 64 * 1024 * 1024 },
  );
  const unique = new Set<string>();
  for (const entry of raw.split("\0")) {
    if (!entry || !isRecessedPrecisionWebSource(entry)) continue;
    try {
      if (NodeFS.statSync(NodePath.join(repoRoot, entry)).isFile()) unique.add(entry);
    } catch (error) {
      if ((error as NodeJS.ErrnoException).code !== "ENOENT") throw error;
    }
  }
  return [...unique].sort();
}

export function measureRecessedPrecisionRatchet(
  repoRoot: string,
  files: readonly string[] = listRecessedPrecisionWebFiles(repoRoot),
): RatchetFinding[] {
  const findings: RatchetFinding[] = [];
  let sawRowVisibility = false;

  for (const file of files) {
    const norm = normalizeRepoPath(file);
    const full = NodePath.join(repoRoot, norm);
    const text = NodeFS.readFileSync(full, "utf8");
    const fileFindings = analyzeRecessedPrecisionFile(norm, text);
    const cap = RECESSED_PRECISION_PAPER_ALLOWLIST[norm];
    if (cap) {
      if (fileFindings.length > cap.maxFindings) {
        findings.push(...fileFindings.slice(cap.maxFindings));
      } else if (fileFindings.length < cap.maxFindings) {
        findings.push({
          ratchet: RECESSED_PRECISION_RATCHET_ID,
          file: norm,
          line: 1,
          detail: `stale RECESSED_PRECISION_PAPER_ALLOWLIST cap (${fileFindings.length} < ${cap.maxFindings}): lower or remove it`,
        });
      }
    } else {
      findings.push(...fileFindings);
    }

    if (norm === ROW_VISIBILITY_CSS) {
      sawRowVisibility = true;
      if (!INV10_ROW_VISIBILITY_AUTO_RE.test(stripCssComments(text))) {
        findings.push({
          ratchet: RECESSED_PRECISION_RATCHET_ID,
          file: ROW_VISIBILITY_CSS,
          line: 1,
          detail: "INV-10 timeline/rowVisibility.css must preserve content-visibility: auto",
        });
      }
    }
  }

  if (!sawRowVisibility) {
    findings.push({
      ratchet: RECESSED_PRECISION_RATCHET_ID,
      file: ROW_VISIBILITY_CSS,
      line: 1,
      detail: "INV-10 timeline/rowVisibility.css is missing from scanned web sources",
    });
  }
  return findings;
}
