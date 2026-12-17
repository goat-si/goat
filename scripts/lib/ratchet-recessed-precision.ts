// Permanent CI regression ratchet for GOAT 2 Recessed Precision web invariants (Phase 18, DESIGN.md §1–§11).
// Independently enumerates ALL production files under apps/web/src/**/*.{ts,tsx,css} (including CSS and lifted TSX
// files that listBudgetedRepoFiles/isBudgetedFile skip) and enforces a zero-regression ceiling (max: 0) on:
//   - INV-02: zero one-sided accent stripes (border-s-2/3/4, border-l-2/3/4, border-inline-start/left 2-4px, inset stripe shadows)
//   - INV-06: zero default backdrop-blur / backdrop-filter: blur(...) outside opt-in Liquid Glass selectors
//   - INV-07: zero <12px CSS font-size declarations or explicit <12px Tailwind/inline font sizes (fontSize: 0 allowed)
//   - INV-09: zero solar.ghost / solar.command / solar.brain / solar.rocket / solar.stars bindings in solar.generated consumers
//   - INV-10: zero standing will-change on ui/button.tsx & ui/dialog-styles.ts, zero CSS box-shadow/all transitions,
//             zero transition-shadow / transition-[...box-shadow...] in ui/*.tsx, and rowVisibility.css content-visibility: auto intact.
import * as NodeChildProcess from "node:child_process";
import * as NodeFS from "node:fs";
import * as NodePath from "node:path";
import { isTestCode, normalizeRepoPath } from "./ratchet-source.ts";
import type { RatchetFinding } from "./ratchets.ts";

export const RECESSED_PRECISION_RATCHET_ID = "recessed-precision-web-invariants" as const;

export const RECESSED_PRECISION_DESCRIPTION =
  "Recessed Precision web invariants across production apps/web/src/**/*.{ts,tsx,css} (incl. lifted files): zero INV-02 side accent stripes, zero INV-06 unguarded backdrop-blur/filter, zero INV-07 <12px font literals, zero INV-09 forbidden solar.* glyphs, zero INV-10 ui will-change / box-shadow transitions, and timeline/rowVisibility.css content-visibility: auto intact (scripts/lib/ratchet-recessed-precision.ts)";

const WEB_SRC_PREFIX = "apps/web/src/";
const SCANNED_EXT = /\.(?:[cm]?tsx?|css)$/u;
const GENERATED_FILE = /(?:^|\/)(?:generated\/|[^/]+\.gen\.[cm]?tsx?$|solar\.generated\.ts$)/u;
// Static Paper board reference snapshots under apps/web/src/paper/parts/ are never mounted in runtime UI.
const PAPER_PARTS_PREFIX = "apps/web/src/paper/parts/";

const OPT_IN_GLASS_CSS_FILES = new Set([
  "apps/web/src/appearance/liquidGlass.css",
  "apps/web/src/popup/popupPolish.css",
]);
const OPT_IN_GLASS_SELECTOR = /\[data-appearance-preset\s*=\s*["']liquid-glass["']\]|\[data-liquid-glass\b/u;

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
  // Allow fontSize: 0 (hidden caret/measurement spans such as WordDocument.tsx); forbid positive <12px literals.
  { re: /\bfontSize\s*:\s*(?:[1-9]|1[01])(?:\.[0-9]+)?(?=\s*[,}\n])/gu, label: "INV-07 inline fontSize < 12" },
];

const SOLAR_GENERATED_IMPORT_RE = /from\s+["'][^"']*solar\.generated(?:\.ts)?["']/u;
const INV09_FORBIDDEN_SOLAR_RE =
  /\bsolar(?:\.(?:ghost|command|brain|rocket|stars)\b|\[\s*["'](?:ghost|command|brain|rocket|stars)["']\s*\])/gu;

const INV10_WILL_CHANGE_RE = /\bwill-change\b/gu;
const INV10_CSS_BOX_SHADOW_TRANSITION_RE = /\btransition(?:-property)?\s*:[^;{}]*\bbox-shadow\b/gu;
const INV10_CSS_TRANSITION_ALL_RE = /\btransition\s*:\s*all\b/gu;
const INV10_UI_SHADOW_TRANSITION_RE = /\btransition-shadow\b|\btransition-\[[^\]\n]*\bbox-shadow\b[^\]\n]*\]/gu;
const INV10_ROW_VISIBILITY_AUTO_RE = /\bcontent-visibility\s*:\s*auto\b/u;

export function isRecessedPrecisionWebSource(filePath: string): boolean {
  const file = normalizeRepoPath(filePath);
  if (!file.startsWith(WEB_SRC_PREFIX)) return false;
  if (!SCANNED_EXT.test(file) || file.endsWith(".d.ts")) return false;
  if (file.startsWith(PAPER_PARTS_PREFIX)) return false;
  if (isTestCode(file) || GENERATED_FILE.test(file)) return false;
  return true;
}

/** Blank CSS block comments while preserving every newline so reported line numbers stay exact. */
export function stripCssComments(text: string): string {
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
 * Blank JS/TS line and block comments while keeping strings, template literals, and newlines intact.
 * Prevents doc comments referencing removed classes/tokens from tripping static ratchets.
 */
export function stripTsComments(text: string): string {
  const out = text.split("");
  let i = 0;
  const blank = (start: number, end: number) => {
    for (let k = start; k < end; k++) if (text[k] !== "\n") out[k] = " ";
  };
  while (i < text.length) {
    const ch = text[i];
    const next = text[i + 1];
    if (ch === "'" || ch === '"' || ch === "`") {
      const quote = ch;
      i++;
      while (i < text.length) {
        if (text[i] === "\\") {
          i += 2;
          continue;
        }
        if (text[i] === quote) {
          i++;
          break;
        }
        i++;
      }
      continue;
    }
    if (ch === "/" && next === "/") {
      const start = i;
      const nl = text.indexOf("\n", i);
      const end = nl < 0 ? text.length : nl;
      blank(start, end);
      i = end;
      continue;
    }
    if (ch === "/" && next === "*") {
      const start = i;
      i += 2;
      while (i < text.length && !(text[i] === "*" && text[i + 1] === "/")) i++;
      const end = Math.min(text.length, i + 2);
      blank(start, end);
      i = end;
      continue;
    }
    i++;
  }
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

/**
 * Scan comment-stripped CSS for any non-`none` `backdrop-filter: ...blur(...)` declaration,
 * allowing blur ONLY inside opt-in Liquid Glass selector blocks in `OPT_IN_GLASS_CSS_FILES`.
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
        const insideOptIn = canOptIn && stack.some((prelude) => OPT_IN_GLASS_SELECTOR.test(prelude));
        if (!insideOptIn) {
          findings.push({
            ratchet: RECESSED_PRECISION_RATCHET_ID,
            file,
            line: lineAt(strippedCss, tokenStart + (blurMatch.index ?? 0)),
            detail: `INV-06 unguarded CSS backdrop-filter blur outside opt-in Liquid Glass selector: ${blurMatch[0].replace(/\s+/gu, " ").trim()}`,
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

  const stripped = stripTsComments(text);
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
  if (file.startsWith("apps/web/src/components/ui/") && file.endsWith(".tsx")) {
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
    findings.push(...analyzeRecessedPrecisionFile(norm, text));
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
