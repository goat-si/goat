import * as NodeChildProcess from "node:child_process";
import * as NodeFS from "node:fs";
import * as NodePath from "node:path";
import { countLines, normalizeRepoPath } from "./ratchet-source.ts";
import type { RatchetConfig, RatchetFinding } from "./ratchets.ts";

export const TEST_BLOAT_RATCHET_IDS = ["test-files-total", "test-lines-total", "test-files-over-1000", "comment-lines-total"] as const;
export type TestBloatRatchetId = (typeof TEST_BLOAT_RATCHET_IDS)[number];
export const TEST_FILE_MAX_LINES = 1000;

export const TEST_BLOAT_DESCRIPTIONS: Readonly<Record<TestBloatRatchetId, string>> = {
  "test-files-total": "Authored test files across TS/JS, Rust, Swift and Kotlin/Java excluding generated fixtures (downward-only; scripts/lib/ratchet-test-bloat.ts)",
  "test-lines-total": "Total lines across authored test files in TS/JS, Rust, Swift and Kotlin/Java (downward-only ceiling; scripts/lib/ratchet-test-bloat.ts)",
  "test-files-over-1000": "Authored test files exceeding 1000 lines across TS/JS, Rust, Swift and Kotlin/Java (downward-only ceiling; scripts/lib/ratchet-test-bloat.ts)",
  "comment-lines-total": "Total comment lines across authored TS/JS, Rust, Swift and Kotlin/Java code (downward-only comment diet; scripts/lib/ratchet-test-bloat.ts)",
};

const IGNORED_DIRS = /(?:^|\/)(?:dist|dist-electron|node_modules|build|coverage|\.vite-plus|target|vendor)\//u;
const GENERATED_OR_FIXTURE = /(?:^|\/)(?:_?generated|__snapshots__|fixtures?)\/|\.(?:gen|generated|graphql)\.[cm]?[jt]sx?$|\.generated\.(?:rs|swift|kt|java)$/iu;
const TS_EXT = /\.[cm]?[jt]sx?$/u;
const DTS_EXT = /\.d\.[cm]?ts$/u;
const TS_ROOT = /^(?:apps|packages|scripts|tools|native)\//u;
const RUST_ROOT = /^(?:crates|native)\//u;
const MOBILE_OR_APP_ROOT = /^(?:apps|native)\//u;
const TS_TEST_PATH = /(?:\.(?:test|spec)\.[cm]?[jt]sx?$)|(?:(?:^|\/)(?:tests?|__tests__|e2e)\/)/u;
const RUST_TEST_PATH = /(?:(?:^|\/)(?:tests|[^/]+_tests)\/)|(?:(?:^|\/)tests(?:_[^/]+)?\.rs$)|(?:(?:_tests?(?:_[^/]+)?|\.test)\.rs$)/u;
const SWIFT_TEST_PATH = /(?:(?:^|\/)[Tt]ests\/)|(?:Tests?\.swift$)/u;
const JVM_TEST_PATH = /(?:(?:^|\/)src\/(?:test|androidTest)[^/]*\/)|(?:Tests?\.(?:kt|java)$)/u;
const RUST_CHAR_LITERAL = /^(?:b)?'(?:\\.|[^'\\\n])'/u;
const REGEX_PRECEDING_WORD = /(?:^|[^\w$])(?:return|typeof|in|of|throw|case|yield|await|void|delete|new)$/u;

export function isAuthoredCodeFile(filePath: string): boolean {
  const file = normalizeRepoPath(filePath);
  if (IGNORED_DIRS.test(file) || GENERATED_OR_FIXTURE.test(file)) return false;
  if (TS_EXT.test(file) && !DTS_EXT.test(file)) return TS_ROOT.test(file);
  if (file.endsWith(".rs")) return RUST_ROOT.test(file);
  return (file.endsWith(".swift") || file.endsWith(".kt") || file.endsWith(".java")) && MOBILE_OR_APP_ROOT.test(file);
}

export function isAuthoredTestFile(filePath: string): boolean {
  const file = normalizeRepoPath(filePath);
  if (!isAuthoredCodeFile(file)) return false;
  if (TS_EXT.test(file)) return TS_TEST_PATH.test(file);
  if (file.endsWith(".rs")) return RUST_TEST_PATH.test(file);
  if (file.endsWith(".swift")) return SWIFT_TEST_PATH.test(file);
  return (file.endsWith(".kt") || file.endsWith(".java")) && JVM_TEST_PATH.test(file);
}

function skipRustSpecial(text: string, i: number): [number, number] | null {
  const ch = text.charCodeAt(i);
  if (ch === 39 || (ch === 98 && text.charCodeAt(i + 1) === 39)) {
    const m = RUST_CHAR_LITERAL.exec(text.slice(i, i + 8));
    return [i + (m ? m[0].length : 1), 0];
  }
  const start = ch === 114 ? i + 1 : (ch === 98 || ch === 99) && text.charCodeAt(i + 1) === 114 ? i + 2 : -1;
  if (start < 0) return null;
  let j = start;
  while (j < text.length && j - start < 255 && text.charCodeAt(j) === 35) j++;
  if (text.charCodeAt(j) !== 34) return null;
  const end = `"${"#".repeat(j - start)}`;
  const close = text.indexOf(end, j + 1);
  const target = close < 0 ? text.length : close + end.length;
  let nl = 0;
  for (let k = j + 1; k < target; k++) if (text.charCodeAt(k) === 10) nl++;
  return [target, nl];
}

function skipQuoted(text: string, i: number, quote: number, multiline: boolean): [number, number] {
  let nl = 0;
  for (i++; i < text.length; ) {
    const c = text.charCodeAt(i);
    if (c === 92) { i += 2; continue; }
    if (c === 10) { if (!multiline) return [i, nl]; nl++; i++; continue; }
    if (c === quote) return [i + 1, nl];
    i++;
  }
  return [text.length, nl];
}

function skipTripleQuoted(text: string, i: number, allowEscape: boolean): [number, number] {
  let nl = 0;
  for (i += 3; i < text.length; ) {
    if (allowEscape && text.charCodeAt(i) === 92) { i += 2; continue; }
    if (text.startsWith('"""', i)) return [i + 3, nl];
    if (text.charCodeAt(i) === 10) nl++;
    i++;
  }
  return [text.length, nl];
}

function skipJsRegex(text: string, i: number): number {
  let j = i - 1;
  while (j >= 0 && (text.charCodeAt(j) === 32 || text.charCodeAt(j) === 9)) j--;
  if (j >= 0 && !"=([,:!&|?{};\n".includes(text[j]) && !REGEX_PRECEDING_WORD.test(text.slice(Math.max(0, j - 16), j + 1))) return -1;
  let inClass = false;
  for (let k = i + 1; k < text.length; k++) {
    const c = text.charCodeAt(k);
    if (c === 10) return -1;
    if (c === 92) { k++; continue; }
    if (c === 91) inClass = true; else if (c === 93) inClass = false; else if (c === 47 && !inClass) return k + 1;
  }
  return -1;
}

export function countCommentLines(text: string, filePath = "file.ts"): number {
  const isRust = filePath.endsWith(".rs");
  const isTriple = filePath.endsWith(".swift") || filePath.endsWith(".kt") || filePath.endsWith(".java");
  const isJs = !isRust && !isTriple;
  const nested = isRust || filePath.endsWith(".swift") || filePath.endsWith(".kt");
  let count = 0, blockDepth = 0, lineHasComment = false;
  const advanceSpan = (next: number, nl: number) => { if (nl > 0) { if (lineHasComment) count++; lineHasComment = false; } return next; };
  for (let i = 0; i < text.length; ) {
    const ch = text.charCodeAt(i);
    if (ch === 10) { if (lineHasComment) count++; lineHasComment = blockDepth > 0; i++; continue; }
    if (blockDepth > 0) {
      lineHasComment = true;
      if (nested && ch === 47 && text.charCodeAt(i + 1) === 42) { blockDepth++; i += 2; }
      else if (ch === 42 && text.charCodeAt(i + 1) === 47) { blockDepth--; i += 2; }
      else i++;
      continue;
    }
    if (isRust) { const r = skipRustSpecial(text, i); if (r) { i = advanceSpan(r[0], r[1]); continue; } }
    if (isTriple && ch === 34 && text.startsWith('"""', i)) { const r = skipTripleQuoted(text, i, !filePath.endsWith(".kt")); i = advanceSpan(r[0], r[1]); continue; }
    if (ch === 34 || ch === 39 || (isJs && ch === 96)) { const r = skipQuoted(text, i, ch, ch === 96 || (isRust && ch === 34)); i = advanceSpan(r[0], r[1]); continue; }
    if (ch === 47) {
      const next = text.charCodeAt(i + 1);
      if (next === 47) { lineHasComment = true; const nl = text.indexOf("\n", i + 2); i = nl < 0 ? text.length : nl; continue; }
      if (next === 42) { lineHasComment = true; blockDepth = 1; i += 2; continue; }
      if (isJs) { const reEnd = skipJsRegex(text, i); if (reEnd > 0) { i = reEnd; continue; } }
    }
    i++;
  }
  return lineHasComment ? count + 1 : count;
}

export function measureTestBloatRatchets(repoRoot: string): Record<TestBloatRatchetId, RatchetFinding[]> {
  const raw = NodeChildProcess.execFileSync("git", ["ls-files", "-z", "--cached", "--others", "--exclude-standard"], { cwd: repoRoot, encoding: "utf8", maxBuffer: 64 * 1024 * 1024 });
  const files = [...new Set(raw.split("\0").filter((entry) => entry.length > 0 && isAuthoredCodeFile(entry)))].sort();
  const testFiles: RatchetFinding[] = [], testLines: RatchetFinding[] = [], testOver1000: RatchetFinding[] = [], commentLines: RatchetFinding[] = [];
  for (const file of files) {
    let text: string;
    try {
      const fullPath = NodePath.join(repoRoot, file);
      if (!NodeFS.statSync(fullPath).isFile()) continue;
      text = NodeFS.readFileSync(fullPath, "utf8");
    } catch (error) {
      if ((error as NodeJS.ErrnoException).code === "ENOENT") continue;
      throw error;
    }
    const comments = countCommentLines(text, file);
    if (comments > 0) commentLines.push({ ratchet: "comment-lines-total", file, line: comments, detail: `${comments} comment lines`, weight: comments });
    if (isAuthoredTestFile(file)) {
      const lines = countLines(text);
      testFiles.push({ ratchet: "test-files-total", file, line: lines, detail: `${lines} lines` });
      testLines.push({ ratchet: "test-lines-total", file, line: lines, detail: `${lines} lines`, weight: lines });
      if (lines > TEST_FILE_MAX_LINES) testOver1000.push({ ratchet: "test-files-over-1000", file, line: lines, detail: `${lines} lines (> ${TEST_FILE_MAX_LINES})` });
    }
  }
  const desc = (a: RatchetFinding, b: RatchetFinding) => b.line - a.line || a.file.localeCompare(b.file);
  return { "test-files-total": testFiles.sort(desc), "test-lines-total": testLines.sort(desc), "test-files-over-1000": testOver1000.sort(desc), "comment-lines-total": commentLines.sort(desc) };
}

export function checkDownwardOnlyCeilings(
  baseConfig: { readonly ratchets?: Readonly<Record<string, { readonly max?: number }>> } | null,
  currentConfig: RatchetConfig,
): string[] {
  if (!baseConfig?.ratchets) return [];
  const errors: string[] = [];
  for (const id of TEST_BLOAT_RATCHET_IDS) {
    const baseMax = baseConfig.ratchets[id]?.max, nextMax = currentConfig.ratchets[id]?.max;
    if (typeof baseMax === "number" && typeof nextMax === "number" && nextMax > baseMax) {
      errors.push(`downward-only ratchet ceiling raised: ${id} (${nextMax} > base ${baseMax}); prune bloat instead of raising scripts/ratchets.json`);
    }
  }
  return errors;
}

export function loadBaseRatchetConfig(repoRoot: string): { readonly ratchets?: Readonly<Record<string, { readonly max?: number }>> } | null {
  const baseRef = process.env.GITHUB_BASE_REF;
  const candidates = process.env.GITHUB_EVENT_NAME === "pull_request" ? ["HEAD^1", ...(baseRef ? [`origin/${baseRef}`] : []), "origin/goat2"] : ["origin/goat2", "HEAD^1"];
  const readAt = (rev: string) => {
    const shown = NodeChildProcess.spawnSync("git", ["show", `${rev}:scripts/ratchets.json`], { cwd: repoRoot, encoding: "utf8", maxBuffer: 4 * 1024 * 1024 });
    return shown.status === 0 && shown.stdout.trim() ? (JSON.parse(shown.stdout) as { readonly ratchets?: Readonly<Record<string, { readonly max?: number }>> }) : null;
  };
  for (const ref of candidates) {
    const mb = NodeChildProcess.spawnSync("git", ["merge-base", ref, "HEAD"], { cwd: repoRoot, encoding: "utf8" });
    const loaded = mb.status === 0 && mb.stdout.trim() ? readAt(mb.stdout.trim()) : null;
    if (loaded) return loaded;
  }
  if (process.env.GITHUB_EVENT_NAME === "pull_request" && baseRef) {
    const fetched = NodeChildProcess.spawnSync("git", ["fetch", "--no-tags", "--depth=1", "origin", baseRef], { cwd: repoRoot, encoding: "utf8" });
    if (fetched.status === 0) return readAt("FETCH_HEAD");
  }
  return null;
}
