// discipline-allow: pr-oversized-diff The initial scanner must count both pinned trees with identical rules.
import * as NodeChildProcess from "node:child_process";
import * as NodeFS from "node:fs";
import * as NodePath from "node:path";
import type { RatchetConfig, RatchetFinding } from "./ratchets.ts";

export const TEST_BLOAT_RATCHET_IDS = ["test-files-total", "test-lines-total", "test-files-over-1000", "comment-lines-total"] as const;
export type TestBloatRatchetId = (typeof TEST_BLOAT_RATCHET_IDS)[number];
export const REPORT_ONLY_RATCHET_IDS: ReadonlySet<string> = new Set([
  "test-files-total", "test-lines-total", "comment-lines-total",
] satisfies TestBloatRatchetId[]);
export const TEST_FILE_MAX_LINES = 1000;

export const TEST_BLOAT_DESCRIPTIONS: Readonly<Record<TestBloatRatchetId, string>> = {
  "test-files-total": "Authored test files across TS/JS, Rust, Go, Swift and Kotlin/Java excluding generated fixtures (report only)",
  "test-lines-total": "Total test lines including inline Rust in TS/JS, Rust, Go, Swift and Kotlin/Java (report only)",
  "test-files-over-1000": "Authored test files exceeding 1000 lines across TS/JS, Rust, Go, Swift and Kotlin/Java (downward-only ceiling; scripts/lib/ratchet-test-bloat.ts)",
  "comment-lines-total": "Total comment lines across authored TS/JS, Rust, Go, Swift and Kotlin/Java code (report only)",
};

const SOURCE = /\.(?:[cm]?[jt]sx?|rs|swift|kt|java|go)$/iu;
const IGNORED_DIRS = /(?:^|\/)(?:dist|dist-electron|node_modules|build|coverage|\.vite-plus|target|vendor|_?generated|__generated__|__snapshots__|__fixtures__|fixtures?|test-fixtures|testdata)\//iu;
const GENERATED = /\.(?:gen|generated|graphql|fixture)\.[^/]+$|\.d\.[cm]?ts$|\.pb\.go$/iu;
const TEST_DIR = /(?:^|\/)(?:tests?|testing|testUtils|__tests__|e2e|[^/]+_tests)\//iu;
const TEST_NAME = /[._-](?:tests?|spec)\.[^/]+$/iu;
const RUST_TEST = /(?:^|\/)tests?(?:_[^/]+)?\.rs$|_tests?_[^/]+\.rs$/iu;
const JVM_TEST = /(?:^|\/)src\/(?:test|androidTest)(?:[A-Z][^/]*)?\//u;
const RUST_CHAR_LITERAL = /^(?:b)?'(?:\\(?:x[\da-fA-F]{2}|u\{[\da-fA-F_]+\}|.)|[^'\\\n])'/u;
const REGEX_PRECEDING_WORD = /(?:^|[^\w$])(?:return|typeof|in|of|throw|case|yield|await|void|delete|new)$/u;

function classify(path: string): "test" | "source" | undefined {
  const file = path.replaceAll("\\", "/");
  if (!SOURCE.test(file) || IGNORED_DIRS.test(file) || GENERATED.test(file)) return undefined;
  if (TEST_DIR.test(file) || TEST_NAME.test(file) || RUST_TEST.test(file)
    || /Tests?\.(?:swift|kt|java)$/u.test(file)
    || (/\.(?:kt|java)$/u.test(file) && JVM_TEST.test(file))) return "test";
  return "source";
}

export function isAuthoredCodeFile(filePath: string): boolean {
  return classify(filePath) !== undefined;
}

export function isAuthoredTestFile(filePath: string): boolean {
  return classify(filePath) === "test";
}

function countLines(text: string): number {
  let count = text.length > 0 && !text.endsWith("\n") ? 1 : 0;
  for (let i = text.indexOf("\n"); i !== -1; i = text.indexOf("\n", i + 1)) count++;
  return count;
}

function skipRustSpecial(text: string, i: number): [number, number] | null {
  const ch = text.charCodeAt(i);
  if (ch === 39 || (ch === 98 && text.charCodeAt(i + 1) === 39)) {
    const m = RUST_CHAR_LITERAL.exec(text.slice(i, i + 20));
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

function skipQuoted(text: string, i: number, quote: number, multiline: boolean, escaped = true): [number, number] {
  let nl = 0;
  for (i++; i < text.length; ) {
    const c = text.charCodeAt(i);
    if (escaped && c === 92) { if (text.charCodeAt(i + 1) === 10) nl++; i += 2; continue; }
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
  if (j >= 0 && !"=([,:!&|?{};\n".includes(text.charAt(j)) && !REGEX_PRECEDING_WORD.test(text.slice(Math.max(0, j - 16), j + 1))) return -1;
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
  return scanSource(text, filePath.toLowerCase());
}

function scanSource(text: string, filePath: string, hide?: (start: number, end: number) => void): number {
  const isRust = filePath.endsWith(".rs");
  const isTriple = /\.(?:swift|kt|java)$/u.test(filePath);
  const isGo = filePath.endsWith(".go");
  const isJs = !isRust && !isTriple && !isGo;
  const nested = /\.(?:rs|swift|kt)$/u.test(filePath);
  let count = 0, blockDepth = 0, blockStart = 0, lineHasComment = false;
  const advanceSpan = (next: number, nl: number) => { if (nl > 0) { if (lineHasComment) count++; lineHasComment = false; } return next; };
  for (let i = 0; i < text.length; ) {
    const ch = text.charCodeAt(i);
    if (ch === 10) { if (lineHasComment) count++; lineHasComment = blockDepth > 0; i++; continue; }
    if (blockDepth > 0) {
      lineHasComment = true;
      if (nested && ch === 47 && text.charCodeAt(i + 1) === 42) { blockDepth++; i += 2; }
      else if (ch === 42 && text.charCodeAt(i + 1) === 47) { blockDepth--; i += 2; if (!blockDepth) hide?.(blockStart, i); }
      else i++;
      continue;
    }
    if (isRust) { const r = skipRustSpecial(text, i); if (r) { hide?.(i, r[0]); i = advanceSpan(r[0], r[1]); continue; } }
    if (isTriple && ch === 34 && text.startsWith('"""', i)) { const r = skipTripleQuoted(text, i, !filePath.endsWith(".kt")); i = advanceSpan(r[0], r[1]); continue; }
    if (ch === 34 || ch === 39 || ((isJs || isGo) && ch === 96)) {
      const [end, nl] = skipQuoted(text, i, ch, ch === 96 || isRust, !(isGo && ch === 96));
      hide?.(i, end);
      i = advanceSpan(end, nl);
      continue;
    }
    if (ch === 47) {
      const next = text.charCodeAt(i + 1);
      if (next === 47) { lineHasComment = true; const nl = text.indexOf("\n", i + 2); hide?.(i, nl < 0 ? text.length : nl); i = nl < 0 ? text.length : nl; continue; }
      if (next === 42) { lineHasComment = true; blockStart = i; blockDepth = 1; i += 2; continue; }
      if (isJs) { const reEnd = skipJsRegex(text, i); if (reEnd > 0) { i = reEnd; continue; } }
    }
    i++;
  }
  if (blockDepth) hide?.(blockStart, text.length);
  return lineHasComment ? count + 1 : count;
}

function testAttribute(attribute: string): boolean {
  const attr = attribute.replace(/\s+/gu, "");
  if (/^(?:\w+::)*test(?:\(.*\))?$/u.test(attr)) return true;
  if (!attr.startsWith("cfg(")) return false;
  // Only a path through cfg/all requires a test build. any(test, unix) can ship.
  let excluded = 0;
  for (const [token] of attr.matchAll(/\w+\(|[(),]|[^(),]+/gu)) {
    if (excluded) {
      if (token.endsWith("(")) excluded++;
      if (token === ")") excluded--;
    } else if (token === "test") return true;
    else if (token.endsWith("(") && token !== "cfg(" && token !== "all(") excluded++;
  }
  return false;
}

function rustTestLines(code: string, text: string): Set<number> {
  const result = new Set<number>();
  const attrs = /#\s*\[/gu;
  const item = /\s*(?:pub(?:\s*\([^)]*\))?\s+)?(?:(?:async|unsafe|const)\s+)*(?:mod|fn)\s+/uy;
  let start = 0, prev = -1, marked = false, line = 1, cursor = 0;
  for (let m; (m = attrs.exec(code)); ) {
    if (prev < 0 || code.slice(prev, m.index).trim()) {
      start = m.index;
      marked = false;
    }
    const attrStart = attrs.lastIndex;
    let brackets = 1;
    for (prev = attrStart; prev < code.length && brackets; prev++) {
      if (code[prev] === "[") brackets++;
      if (code[prev] === "]") brackets--;
    }
    attrs.lastIndex = prev;
    marked ||= testAttribute(code.slice(attrStart, prev - 1));
    item.lastIndex = prev;
    if (!marked || !item.test(code)) continue;
    let depth = 0, end = item.lastIndex;
    for (; end < code.length; end++) {
      const ch = code[end];
      if (depth === 0 && (ch === "{" || ch === ";")) break;
      if (ch === "[" || ch === "(") depth++;
      if (ch === "]" || ch === ")") depth--;
    }
    if (code[end] !== "{") continue;
    depth = 1;
    for (end++; end < code.length && depth; end++) {
      if (code[end] === "{") depth++;
      if (code[end] === "}") depth--;
    }
    if (depth) throw Error("unterminated Rust test body");
    for (; cursor < start; cursor++) if (text[cursor] === "\n") line++;
    result.add(line);
    for (; cursor < end; cursor++) if (text[cursor] === "\n") result.add(++line);
    attrs.lastIndex = end;
  }
  return result;
}

function scanInlineRust(path: string, text: string): { comments: number; lines: Set<number> } | undefined {
  if (!/\.rs$/iu.test(path) || !text.includes("test") || classify(path) !== "source") return undefined;
  let cursor = 0;
  const parts: string[] = [];
  const comments = scanSource(text, "file.rs", (start, end) => {
    parts.push(text.slice(cursor, start), " ".repeat(end - start));
    cursor = end;
  });
  parts.push(text.slice(cursor));
  return { comments, lines: rustTestLines(parts.join(""), text) };
}

export function inlineTestLines(path: string, text: string): Set<number> {
  return scanInlineRust(path, text)?.lines ?? new Set();
}

function* workingTree(repoRoot: string): Generator<[string, string]> {
  const raw = NodeChildProcess.execFileSync("git", ["ls-files", "-z", "--cached", "--others", "--exclude-standard"], { cwd: repoRoot, encoding: "utf8", maxBuffer: 64 * 1024 * 1024 });
  const files = [...new Set(raw.split("\0").filter((entry) => entry.length > 0 && isAuthoredCodeFile(entry)))].sort();
  for (const file of files) {
    let text: string;
    try {
      const fullPath = NodePath.join(repoRoot, file);
      if (!NodeFS.lstatSync(fullPath).isFile()) continue;
      text = NodeFS.readFileSync(fullPath, "utf8");
    } catch (error) {
      if ((error as NodeJS.ErrnoException).code === "ENOENT") continue;
      throw error;
    }
    yield [file, text];
  }
}

function* gitTree(repoRoot: string, ref: string): Generator<[string, string]> {
  const raw = NodeChildProcess.execFileSync("git", ["ls-tree", "-rlz", "--end-of-options", ref], {
    cwd: repoRoot, encoding: "utf8", maxBuffer: 64 * 1024 * 1024,
  });
  const batch: { oid: string; file: string; size: number }[] = [];
  let bytes = 0;
  function* readBatch(): Generator<[string, string]> {
    const data = NodeChildProcess.execFileSync("git", ["cat-file", "--batch"], {
      cwd: repoRoot, input: batch.map(b => b.oid + "\n").join(""), maxBuffer: bytes + 1024,
    });
    let offset = 0;
    for (const { file, oid, size } of batch) {
      const header = data.indexOf(10, offset);
      const end = header + 1 + size;
      if (header < 0 || data.toString("ascii", offset, header) !== oid + " blob " + size || data[end] !== 10) {
        throw Error("invalid git cat-file response for " + file);
      }
      yield [file, data.toString("utf8", header + 1, end)];
      offset = end + 1;
    }
    batch.length = 0;
    bytes = 0;
  }
  for (const entry of raw.split("\0")) {
    if (!entry.startsWith("100")) continue;
    const tab = entry.indexOf("\t");
    const file = entry.slice(tab + 1);
    if (!isAuthoredCodeFile(file)) continue;
    const [, , oid, length] = entry.slice(0, tab).split(/\s+/u);
    const size = Number(length);
    if (!oid || !Number.isSafeInteger(size) || size < 0) throw Error("invalid git ls-tree entry for " + file);
    batch.push({ oid, file, size });
    bytes += size + oid.length + 32;
    if (bytes >= 16 * 1024 * 1024) yield* readBatch();
  }
  if (batch.length) yield* readBatch();
}

export function measureTestBloatRatchets(repoRoot: string, ref?: string): Record<TestBloatRatchetId, RatchetFinding[]> {
  const testFiles: RatchetFinding[] = [], testLines: RatchetFinding[] = [], testOver1000: RatchetFinding[] = [], commentLines: RatchetFinding[] = [];
  for (const [file, text] of ref === undefined ? workingTree(repoRoot) : gitTree(repoRoot, ref)) {
    const test = isAuthoredTestFile(file);
    const inline = scanInlineRust(file, text);
    const comments = inline?.comments ?? countCommentLines(text, file);
    if (comments > 0) commentLines.push({ ratchet: "comment-lines-total", file, line: comments, detail: `${comments} comment lines`, weight: comments });
    const lines = test ? countLines(text) : inline?.lines.size ?? 0;
    if (!test && !lines) continue;
    if (test) {
      testFiles.push({ ratchet: "test-files-total", file, line: lines, detail: `${lines} lines` });
      if (lines > TEST_FILE_MAX_LINES) testOver1000.push({ ratchet: "test-files-over-1000", file, line: lines, detail: `${lines} lines (> ${TEST_FILE_MAX_LINES})` });
    }
    testLines.push({ ratchet: "test-lines-total", file, line: lines, detail: lines + (test ? " lines" : " inline test lines"), weight: lines });
  }
  const desc = (a: RatchetFinding, b: RatchetFinding) => b.line - a.line || a.file.localeCompare(b.file);
  return { "test-files-total": testFiles.sort(desc), "test-lines-total": testLines.sort(desc), "test-files-over-1000": testOver1000.sort(desc), "comment-lines-total": commentLines.sort(desc) };
}

type Limits = { ratchets?: Readonly<Record<string, { max?: number }>> };

export function checkDownwardOnlyCeilings(base: Limits, next: Limits): string[] {
  const errors: string[] = [];
  for (const id of new Set([...TEST_BLOAT_RATCHET_IDS, ...Object.keys(base?.ratchets ?? {})])) {
    const before = base?.ratchets?.[id]?.max, after = next?.ratchets?.[id]?.max;
    if (before == null || after == null || !Number.isSafeInteger(before) || !Number.isSafeInteger(after) || before < 0 || after < 0) {
      errors.push(`missing or invalid non-negative integer ceiling for ${id}`);
    } else if (after > before && !REPORT_ONLY_RATCHET_IDS.has(id)) {
      errors.push(`downward-only ratchet ceiling raised: ${id} (${after} > base ${before})`);
    }
  }
  return errors;
}

export function loadBaseRatchetConfig(repoRoot: string, ref = process.env.RATCHET_BASE) {
  const git = (...args: string[]) => NodeChildProcess.execFileSync("git", args, { cwd: repoRoot, encoding: "utf8", stdio: ["ignore", "pipe", "pipe"] }).trim();
  const base = ref || (process.env.GITHUB_ACTIONS === "true" ? "HEAD^1" : git("merge-base", "origin/goat2", "HEAD"));
  const sha = git("rev-parse", "--verify", "--end-of-options", `${base}^{commit}`);
  const config = JSON.parse(git("show", `${sha}:scripts/ratchets.json`));
  if (!config?.ratchets || !Object.keys(config.ratchets).length || !config.baselineCommit) throw Error("invalid base ratchets.json");
  for (const [id, entry] of Object.entries(config.ratchets) as [string, {max: number}][]) {
    if (!Number.isSafeInteger(entry?.max) || entry.max < 0) throw Error(`invalid base ceiling for ${id}`);
  }
  // Only a pre-policy tree can bootstrap. Pin the actual counts even after a cleanup leaves stale JSON headroom.
  const legacy = !git("ls-tree", sha, "--", "scripts/lib/ratchet-test-bloat.ts");
  const counts = measureTestBloatRatchets(repoRoot, sha);
  const measured: Partial<Record<TestBloatRatchetId, number>> = {};
  for (const id of TEST_BLOAT_RATCHET_IDS) {
    const actual = counts[id].reduce((n, finding) => n + (finding.weight ?? 1), 0);
    const limit = config.ratchets[id]?.max;
    if (limit === undefined && !legacy) throw Error(`missing base ceiling for ${id}`);
    if (!REPORT_ONLY_RATCHET_IDS.has(id)) measured[id] = actual;
    if (limit === undefined) config.ratchets[id] = { max: actual, description: TEST_BLOAT_DESCRIPTIONS[id] };
  }
  return { config: config as RatchetConfig, measured };
}
