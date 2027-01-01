#!/usr/bin/env node
import * as NodeFS from "node:fs";
import * as NodePath from "node:path";
import { fileURLToPath } from "node:url";

export const SECRET_ACCESS_SYMBOLS = [
  "read_secret_value_by_name",
  "resolve_for_app",
  "inspect_for_app",
  "resolve_for_origin",
  "load_sealed_connector_secret",
  "open_record",
  "open_record_as",
  "open_record_held",
  "current_code",
  "open_item",
  "open_item_held",
  "read_item",
  "read_named",
  "pick_for_origin",
  "random_record",
  "open_sealed_record",
  "open_sealed_bytes",
  "expose_master_key",
  "consume_for_origin",
  "consume_for_device_if",
  "consume_provider_auth_secret_if",
  "use_login",
  "use_secret",
  "use_device_secret",
  "use_app_secret",
  "use_app_login",
  "use_card",
  "use_one_time_code",
  "FileSecretStore::open",
  "HeldStore::open",
  "consume",
  "save_to_file",
] as const;

export type SecretAccessSymbol = (typeof SECRET_ACCESS_SYMBOLS)[number];

export interface SecretAccessFinding {
  readonly symbol: SecretAccessSymbol;
  readonly path: string;
  readonly line: number;
}

export interface SecretAccessRow {
  readonly symbol: SecretAccessSymbol;
  readonly path: string;
  readonly count: number;
  readonly reason: string;
  readonly line: number;
}

export interface SecretAccessListError {
  readonly line: number;
  readonly symbol: string;
  readonly path: string;
  readonly message: string;
}

export interface ParsedSecretAccessList {
  readonly rows: readonly SecretAccessRow[];
  readonly errors: readonly SecretAccessListError[];
}

export interface SecretAccessDifference {
  readonly symbol: string;
  readonly path: string;
  readonly expected: number | undefined;
  readonly found: number | undefined;
  readonly lines: readonly number[];
  readonly listLine?: number;
  readonly message: string;
}

const SERVICE_METHODS = new Set<string>([
  "consume_for_origin",
  "consume_for_device_if",
  "consume_provider_auth_secret_if",
  "use_login",
  "use_secret",
  "use_device_secret",
  "use_app_secret",
  "use_app_login",
  "use_card",
  "use_one_time_code",
  "consume",
  "save_to_file",
]);
/**
 * Declared pub(crate) in goat2-host-secrets, so no other crate can call them. Other crates may use the same names for
 * functions of their own. The test checks that the declarations stay crate-private.
 */
export const VAULT_PRIVATE_SYMBOLS: ReadonlySet<string> = new Set([
  "open_record",
  "open_record_as",
  "open_record_held",
  "open_item",
  "open_item_held",
  "read_item",
  "read_named",
  "pick_for_origin",
  "random_record",
  "open_sealed_record",
  "open_sealed_bytes",
  "expose_master_key",
]);
const VAULT_CRATE = "crates/goat2-host-secrets/";
const DIRECT_METHODS = SECRET_ACCESS_SYMBOLS.filter((symbol) => !symbol.includes("::") && !SERVICE_METHODS.has(symbol));
const KNOWN_SYMBOLS = new Set<string>(SECRET_ACCESS_SYMBOLS);
const RUST_SOURCE = /^crates\/[^/]+\/src\/.*\.rs$/u;
const SERVICE_RECEIVER = /(?:^|[.\s])(?:self\.)?(?:secrets|secret_requests)\s*\.\s*$/u;
const SELF_RECEIVER = /(?:^|[.\s])self\s*\.\s*$/u;

// Not localeCompare: the order of the list must not depend on the machine's language.
function byCodeUnit(a: string, b: string): number {
  return a < b ? -1 : a > b ? 1 : 0;
}

function normalizeRepoPath(filePath: string): string {
  return filePath.replaceAll("\\", "/").replace(/^\.\//u, "");
}

function isProductionRust(file: string): boolean {
  return /^crates\/.*\.rs$/u.test(file)
    && !/(?:^|\/)(?:target|generated|_generated|build|examples|benches)\//u.test(file)
    && !/(?:^|\/)(?:tests?|testUtils|testing|__tests__)\//u.test(file)
    && !/(?:^|\/)(?:tests?|_tests|\.test)\.rs$/u.test(file);
}

// This is the Rust production filtering used by scripts/lib/ratchet-source.ts, kept local so this check has no package
// dependencies. It preserves offsets and line numbers while blanking comments, literals and test-only items.
const RAW_STRING = /(?:b|c)?r(#{0,255})"/uy;
const CHARACTER = /b?'(?:\\.|[^'\\\n])'/uy;

const LITERAL_STARTS = "bcr'";

/** The match that starts exactly at index, without copying the rest of the file. */
function matchAt(sticky: RegExp, text: string, index: number): RegExpExecArray | null {
  sticky.lastIndex = index;
  return sticky.exec(text);
}

function maskRust(text: string): string {
  const out = text.split("");
  const blank = (start: number, end: number): void => {
    for (let index = start; index < end; index++) if (text[index] !== "\n") out[index] = " ";
  };
  for (let index = 0; index < text.length;) {
    const start = index;
    if (text.startsWith("//", index)) {
      index = text.indexOf("\n", index);
      if (index < 0) index = text.length;
      blank(start, index);
      continue;
    }
    if (text.startsWith("/*", index)) {
      index += 2;
      let depth = 1;
      while (index < text.length && depth > 0) {
        if (text.startsWith("/*", index)) { depth++; index += 2; }
        else if (text.startsWith("*/", index)) { depth--; index += 2; }
        else index++;
      }
      blank(start, index);
      continue;
    }
    const raw = LITERAL_STARTS.includes(text[index]) ? matchAt(RAW_STRING, text, index) : null;
    if (raw) {
      const close = `"${raw[1]}`;
      const end = text.indexOf(close, index + raw[0].length);
      index = end < 0 ? text.length : end + close.length;
      blank(start, index);
      continue;
    }
    if (text[index] === "\"" || ((text[index] === "b" || text[index] === "c") && text[index + 1] === "\"")) {
      if (text[index] !== "\"") index++;
      index++;
      while (index < text.length) {
        if (text[index] === "\\") index += 2;
        else if (text[index++] === "\"") break;
      }
      blank(start, index);
      continue;
    }
    const character = LITERAL_STARTS.includes(text[index]) ? matchAt(CHARACTER, text, index) : null;
    if (character) {
      index += character[0].length;
      blank(start, index);
      continue;
    }
    index++;
  }
  return out.join("");
}

const CFG_ALL_TEST = String.raw`all\s*\((?:(?:[^()]|\([^()]*\))*,)?\s*test\s*(?:,(?:[^()]|\([^()]*\))*)?\)`;
const CFG_TEST = String.raw`#\s*\[\s*cfg\s*\(\s*(?:test|${CFG_ALL_TEST})\s*\)\s*\]`;

function rustTestItemSpans(text: string): Array<[number, number]> {
  const code = maskRust(text);
  const pattern = new RegExp(
    String.raw`#\s*\[\s*(?:cfg\s*\(\s*(?:test|${CFG_ALL_TEST})\s*\)|(?:\w+::)*test)\s*\]\s*(?:(?:#\s*\[[^\]]*\]\s*)*)(?:(?:pub(?:\s*\([^)]*\))?\s+)?(?:async\s+)?(?:mod|fn)\s+\w+[^;{]*)([;{])`,
    "gu",
  );
  const spans: Array<[number, number]> = [];
  for (const match of code.matchAll(pattern)) {
    let end = (match.index ?? 0) + match[0].length;
    if (match[1] === "{") {
      let depth = 1;
      while (end < code.length && depth > 0) {
        if (code[end] === "{") depth++;
        else if (code[end] === "}") depth--;
        end++;
      }
    }
    spans.push([match.index ?? 0, end]);
  }
  return spans;
}

function rustCfgTestRegionEnd(code: string, start: number): number {
  let depth = 0;
  for (let index = start; index < code.length; index++) {
    const character = code[index];
    if (character === "(" || character === "[" || character === "{") depth++;
    else if (character === ")" || character === "]" || character === "}") {
      if (depth === 0) return index;
      depth--;
      if (depth === 0 && character === "}" && !/^(?:else\b|[.?;,])/u.test(code.slice(index + 1).trimStart())) return index + 1;
    } else if (depth === 0 && (character === ";" || character === ",")) return index + 1;
  }
  return code.length;
}

function rustProductionCode(text: string): string {
  const code = maskRust(text);
  const out = code.split("");
  for (const [start, end] of rustTestItemSpans(text)) {
    for (let index = start; index < end; index++) if (text[index] !== "\n") out[index] = " ";
  }
  for (const match of code.matchAll(new RegExp(CFG_TEST + String.raw`(?:\s*#\s*\[[^\]]*\])*`, "gu"))) {
    const start = match.index ?? 0;
    const end = rustCfgTestRegionEnd(code, start + match[0].length);
    for (let index = start; index < end; index++) if (text[index] !== "\n") out[index] = " ";
  }
  return out.join("");
}

interface RustModuleDeclaration { readonly candidates: readonly string[]; readonly test: boolean; readonly inline: boolean; }

function rustModuleDeclarations(filePath: string, text: string): RustModuleDeclaration[] {
  if (!/\bmod\s+\w+\s*;/u.test(text)) return [];
  const file = normalizeRepoPath(filePath);
  const code = maskRust(text);
  const testSpans = rustTestItemSpans(text);
  const dir = NodePath.posix.dirname(file);
  const root = /(?:^|\/)(?:mod|lib|main)\.rs$/u.test(file) || /^crates\/[^/]+\/src\/bin\/[^/]+\.rs$/u.test(file);
  const own = root ? dir : file.replace(/\.rs$/u, "");
  const declarations: RustModuleDeclaration[] = [];
  let depth = 0;
  let scanned = 0;
  for (const match of code.matchAll(/((?:#\s*\[[^\]]*\]\s*)*)(?:pub(?:\s*\([^)]*\))?\s+)?\bmod\s+(\w+)\s*;/gu)) {
    for (; scanned < (match.index ?? 0); scanned++) depth += code[scanned] === "{" ? 1 : code[scanned] === "}" ? -1 : 0;
    const attributes = text.slice(match.index, (match.index ?? 0) + (match[1] ?? "").length);
    const path = /#\s*\[\s*path\s*=\s*"([^"]+)"\s*\]/u.exec(attributes)?.[1];
    const inline = depth !== 0;
    declarations.push({
      candidates: inline ? (path ? [NodePath.posix.basename(path)] : [`${match[2]}.rs`, `${match[2]}/mod.rs`]) : (path ? [NodePath.posix.normalize(`${dir}/${path}`)] : [`${own}/${match[2]}.rs`, `${own}/${match[2]}/mod.rs`]),
      test: new RegExp(CFG_TEST, "u").test(match[1] ?? "") || testSpans.some(([start, end]) => (match.index ?? 0) >= start && (match.index ?? 0) < end),
      inline,
    });
  }
  return declarations;
}

function rustTestOnlyFiles(modules: ReadonlyMap<string, readonly RustModuleDeclaration[]>): Set<string> {
  const testOnly = new Set<string>();
  const pending = [...modules].flatMap(([file, declarations]) => declarations.filter((declaration) => !declaration.inline && (declaration.test || !isProductionRust(file))).flatMap((declaration) => declaration.candidates));
  for (let file = pending.pop(); file !== undefined; file = pending.pop()) {
    if (testOnly.has(file)) continue;
    testOnly.add(file);
    for (const child of modules.get(file) ?? []) if (!child.inline) pending.push(...child.candidates);
  }
  for (let changed = true; changed;) {
    changed = false;
    for (const [file, declarations] of modules) {
      if (!isProductionRust(file) || testOnly.has(file)) continue;
      const crate = /^crates\/[^/]+\/src\//u.exec(file)?.[0] ?? "";
      for (const declaration of declarations) {
        if (declaration.test) continue;
        for (const candidate of declaration.candidates) {
          if (!declaration.inline) changed = testOnly.delete(candidate) || changed;
          else for (const tested of testOnly) if (tested.startsWith(crate) && tested.endsWith(`/${candidate}`)) changed = testOnly.delete(tested) || changed;
        }
      }
    }
  }
  return testOnly;
}

function escapeRegExp(value: string): string {
  return value.replace(/[.*+?^${}()|[\]\\]/gu, "\\$&");
}

function sourceFiles(repoRoot: string): string[] {
  const root = NodePath.join(repoRoot, "crates");
  const result: string[] = [];
  const visit = (directory: string): void => {
    let entries: NodeFS.Dirent[];
    try {
      entries = NodeFS.readdirSync(directory, { withFileTypes: true });
    } catch (error) {
      if ((error as NodeJS.ErrnoException).code === "ENOENT") return;
      throw error;
    }
    for (const entry of entries) {
      const absolute = NodePath.join(directory, entry.name);
      if (entry.isDirectory()) visit(absolute);
      else if (entry.isFile() && entry.name.endsWith(".rs")) {
        result.push(normalizeRepoPath(NodePath.relative(repoRoot, absolute)));
      }
    }
  };
  visit(root);
  return result.sort();
}

function isFunctionDefinition(code: string, index: number, symbol: string): boolean {
  void symbol;
  return /\bfn\s*$/u.test(code.slice(Math.max(0, index - 160), index));
}

function lineAt(text: string, index: number): number {
  return (text.slice(0, index).match(/\n/gu)?.length ?? 0) + 1;
}

function addMatches(
  findings: SecretAccessFinding[],
  file: string,
  code: string,
  symbol: SecretAccessSymbol,
  pattern: RegExp,
  receiverRule?: (code: string, index: number) => boolean,
): void {
  for (const match of code.matchAll(pattern)) {
    const index = match.index ?? 0;
    if (receiverRule && !receiverRule(code, index)) continue;
    if (!symbol.includes("::") && isFunctionDefinition(code, index, symbol)) continue;
    findings.push({ symbol, path: file, line: lineAt(code, index) });
  }
}

/**
 * Scan production Rust under crates/<crate>/src. The service-method rule is intentionally syntactic: it accepts a receiver
 * named `secrets` or `secret_requests`, plus `self` in a file declaring `impl SecretRequests`. It avoids unrelated
 * cursor, ticket, reader and cache methods, but aliases and longer inferred receiver chains can escape this check.
 */
export function scanSecretAccess(repoRoot: string): SecretAccessFinding[] {
  const files = sourceFiles(repoRoot);
  const texts = new Map<string, string>();
  const modules = new Map<string, ReturnType<typeof rustModuleDeclarations>>();
  for (const file of files) {
    const text = NodeFS.readFileSync(NodePath.join(repoRoot, file), "utf8");
    texts.set(file, text);
    modules.set(file, rustModuleDeclarations(file, text));
  }
  const testOnly = rustTestOnlyFiles(modules);
  const findings: SecretAccessFinding[] = [];
  for (const file of files) {
    if (!RUST_SOURCE.test(file) || !isProductionRust(file) || testOnly.has(file)) continue;
    const text = texts.get(file) ?? "";
    if (!SECRET_ACCESS_SYMBOLS.some((symbol) => text.includes(symbol.replace(/^.*::/u, "")))) continue;
    const code = rustProductionCode(text);
    for (const symbol of DIRECT_METHODS) {
      if (VAULT_PRIVATE_SYMBOLS.has(symbol) && !file.startsWith(VAULT_CRATE)) continue;
      const pattern = new RegExp(`\\b${escapeRegExp(symbol)}\\s*\\(`, "gu");
      addMatches(findings, file, code, symbol, pattern);
    }
    addMatches(findings, file, code, "FileSecretStore::open", /\bFileSecretStore\s*::\s*open\s*\(/gu);
    addMatches(findings, file, code, "HeldStore::open", /\bHeldStore\s*::\s*open\s*\(/gu);
    for (const symbol of SERVICE_METHODS) {
      const pattern = new RegExp(`\\b${escapeRegExp(symbol)}\\s*\\(`, "gu");
      addMatches(findings, file, code, symbol as SecretAccessSymbol, pattern, (masked, index) => {
        const before = masked.slice(Math.max(0, index - 180), index);
        if (SERVICE_RECEIVER.test(before)) return true;
        return SELF_RECEIVER.test(before) && /\bimpl\s+SecretRequests\b/u.test(masked.slice(0, index));
      });
    }
  }
  return findings.sort((a, b) => byCodeUnit(a.symbol, b.symbol) || byCodeUnit(a.path, b.path) || a.line - b.line);
}

export function parseSecretAccessList(text: string): ParsedSecretAccessList {
  if (text.length === 0) return { rows: [], errors: [] };
  const rows: SecretAccessRow[] = [];
  const errors: SecretAccessListError[] = [];
  const keys = new Set<string>();
  let previousKey: string | undefined;
  for (const [offset, raw] of text.split(/\r?\n/u).entries()) {
    const line = offset + 1;
    if (raw.startsWith("#")) continue;
    if (raw.length === 0) {
      if (line === text.split(/\r?\n/u).length && text.endsWith("\n")) continue;
      errors.push({ line, symbol: "<empty>", path: "<empty>", message: "empty list row" });
      continue;
    }
    const fields = raw.split("\t");
    const [symbol = "", path = "", countText = "", ...reasonParts] = fields;
    const reason = reasonParts.join("\t");
    const key = `${symbol}\0${path}`;
    let valid = true;
    const fail = (message: string): void => {
      errors.push({ line, symbol: symbol || "<empty>", path: path || "<empty>", message });
      valid = false;
    };
    if (fields.length !== 4) fail("expected four tab-separated columns: symbol, path, count, reason");
    if (!KNOWN_SYMBOLS.has(symbol)) fail("unknown secret-access symbol");
    if (!/^crates\/[^/]+\/src\/.*\.rs$/u.test(path)) fail("path must be production Rust under crates/*/src");
    const count = Number(countText);
    if (!/^\d+$/u.test(countText) || !Number.isSafeInteger(count) || count < 1) fail("count must be a positive integer");
    if (reason.trim() === "") fail("reason must not be empty");
    if (keys.has(key)) fail("duplicate symbol/path row");
    if (previousKey !== undefined && byCodeUnit(key, previousKey) < 0) fail("rows must be sorted by symbol, then path");
    if (valid) {
      rows.push({ symbol: symbol as SecretAccessSymbol, path, count, reason, line });
      keys.add(key);
      previousKey = key;
    }
  }
  return { rows, errors };
}

export function compareSecretAccess(
  findings: readonly SecretAccessFinding[],
  list: ParsedSecretAccessList,
): SecretAccessDifference[] {
  const byKey = new Map<string, SecretAccessFinding[]>();
  for (const finding of findings) {
    const key = `${finding.symbol}\0${finding.path}`;
    const values = byKey.get(key) ?? [];
    values.push(finding);
    byKey.set(key, values);
  }
  const rowsByKey = new Map(list.rows.map((row) => [`${row.symbol}\0${row.path}`, row]));
  const differences: SecretAccessDifference[] = list.errors.map((error) => ({
    symbol: error.symbol,
    path: error.path,
    expected: undefined,
    found: undefined,
    lines: [],
    listLine: error.line,
    message: error.message,
  }));
  for (const [key, found] of byKey) {
    const row = rowsByKey.get(key);
    if (!row) {
      differences.push({ symbol: found[0].symbol, path: found[0].path, expected: undefined, found: found.length, lines: found.map((item) => item.line), message: "unlisted reader" });
    } else if (row.count !== found.length) {
      differences.push({ symbol: row.symbol, path: row.path, expected: row.count, found: found.length, lines: found.map((item) => item.line), listLine: row.line, message: "pinned count does not match calls" });
    }
  }
  for (const row of list.rows) {
    const found = byKey.get(`${row.symbol}\0${row.path}`);
    if (!found) {
      differences.push({ symbol: row.symbol, path: row.path, expected: row.count, found: 0, lines: [], listLine: row.line, message: "stale pinned row: no reader remains" });
    }
  }
  return differences;
}

export function formatSecretAccessDifferences(differences: readonly SecretAccessDifference[]): string {
  return differences.map((difference) => {
    const lines = difference.lines.length > 0 ? difference.lines.join(",") : `list:${difference.listLine ?? "?"}`;
    const expected = difference.expected === undefined ? "n/a" : String(difference.expected);
    const found = difference.found === undefined ? "n/a" : String(difference.found);
    return `secret-access: symbol=${difference.symbol} path=${difference.path} lines=${lines} expected=${expected} found=${found}: ${difference.message}. Fix the call/list mismatch; adding a row needs a security review.`;
  }).join("\n");
}

function main(): void {
  const scriptsDir = fileURLToPath(new URL(".", import.meta.url));
  const repoRoot = NodePath.resolve(scriptsDir, "..");
  const listPath = NodePath.join(scriptsDir, "secret-access.tsv");
  const parsed = parseSecretAccessList(NodeFS.readFileSync(listPath, "utf8"));
  const differences = compareSecretAccess(scanSecretAccess(repoRoot), parsed);
  if (differences.length > 0) {
    console.error(formatSecretAccessDifferences(differences));
    process.exitCode = 1;
    return;
  }
  console.log(`secret-access: ${parsed.rows.length} pinned rows match all production readers`);
}

if (process.argv[1] && NodePath.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) main();
