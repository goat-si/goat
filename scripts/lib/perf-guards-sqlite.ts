// Shared AST/masking helpers and SQLite WAL / LENGTH(CAST(... AS BLOB)) static analyzers
// backing scripts/lib/perf-guards.ts.
import ts from "typescript";
import {
  CODE_FILE_PATTERN,
  DECLARATION_FILE_PATTERN,
  GENERATED_PATTERN,
  IGNORED_DIRS_PATTERN,
  isProductionRust,
  isTestCode,
  normalizeRepoPath,
  rustProductionMask,
  scriptKindFor,
} from "./ratchet-source.ts";
import type { PerfGuardFinding } from "./perf-guards.ts";

const TEST_HELPER_FILE = /(?:TestHarness|testkit|\.(?:test|spec)\.|\/__tests__\/|\/tests\/)/iu;

export function isProductionTs(file: string): boolean {
  const norm = normalizeRepoPath(file);
  return (
    CODE_FILE_PATTERN.test(norm) &&
    !DECLARATION_FILE_PATTERN.test(norm) &&
    !isTestCode(norm) &&
    !TEST_HELPER_FILE.test(norm) &&
    !GENERATED_PATTERN.test(norm) &&
    !IGNORED_DIRS_PATTERN.test(norm)
  );
}

export function lineNumberAt(text: string, index: number): number {
  let line = 1;
  for (let i = 0; i < index && i < text.length; i++) {
    if (text[i] === "\n") line++;
  }
  return line;
}

export function unwrapExpr(node: ts.Expression): ts.Expression {
  let cur = node;
  while (
    ts.isParenthesizedExpression(cur) ||
    ts.isAsExpression(cur) ||
    ts.isNonNullExpression(cur) ||
    ts.isSatisfiesExpression(cur) ||
    ts.isTypeAssertionExpression(cur)
  ) {
    cur = cur.expression;
  }
  return cur;
}

export function lineOfNode(sf: ts.SourceFile, node: ts.Node): number {
  return sf.getLineAndCharacterOfPosition(node.getStart(sf)).line + 1;
}

export function enclosingTsSymbol(node: ts.Node): string {
  let cur: ts.Node | undefined = node.parent;
  while (cur !== undefined) {
    if (ts.isFunctionDeclaration(cur) && cur.name) return cur.name.text;
    if (ts.isMethodDeclaration(cur) && ts.isIdentifier(cur.name)) return cur.name.text;
    if (ts.isVariableDeclaration(cur) && ts.isIdentifier(cur.name)) return cur.name.text;
    if (ts.isPropertyAssignment(cur) && ts.isIdentifier(cur.name)) return cur.name.text;
    if (ts.isClassDeclaration(cur) && cur.name) return cur.name.text;
    cur = cur.parent;
  }
  return "<top>";
}

/**
 * Blank Swift/Kotlin line comments, nested block comments, triple-quoted strings,
 * double-quoted strings, and char literals while preserving newlines for exact line numbers.
 */
export function maskSwiftOrKotlin(text: string): string {
  const out = text.split("");
  const blank = (a: number, b: number) => {
    for (let k = a; k < b; k++) {
      if (text[k] !== "\n") out[k] = " ";
    }
  };
  for (let i = 0; i < text.length; ) {
    const start = i;
    if (text[i] === "/" && text[i + 1] === "/") {
      const end = text.indexOf("\n", i);
      const stop = end < 0 ? text.length : end;
      blank(start, stop);
      i = stop;
      continue;
    }
    if (text[i] === "/" && text[i + 1] === "*") {
      let depth = 1;
      i += 2;
      while (i < text.length && depth > 0) {
        if (text[i] === "/" && text[i + 1] === "*") {
          depth++;
          i += 2;
        } else if (text[i] === "*" && text[i + 1] === "/") {
          depth--;
          i += 2;
        } else {
          i++;
        }
      }
      blank(start, i);
      continue;
    }
    if (text.startsWith('"""', i)) {
      i += 3;
      const close = text.indexOf('"""', i);
      if (close < 0) {
        blank(start, text.length);
        break;
      }
      i = close + 3;
      while (text[i] === '"') i++;
      blank(start, i);
      continue;
    }
    if (text[i] === '"' || text[i] === "'") {
      const quote = text[i];
      i++;
      while (i < text.length) {
        if (text[i] === "\\") {
          i += 2;
          continue;
        }
        if (text[i] === quote || text[i] === "\n") {
          i++;
          break;
        }
        i++;
      }
      blank(start, i);
      continue;
    }
    i++;
  }
  return out.join("");
}

/** Blank SQL `--` line comments and block comments while preserving newlines and string literals. */
function maskSqlComments(text: string): string {
  const out = text.split("");
  const blank = (a: number, b: number) => {
    for (let k = a; k < b; k++) {
      if (text[k] !== "\n") out[k] = " ";
    }
  };
  for (let i = 0; i < text.length; ) {
    const start = i;
    if (text[i] === "'" || text[i] === '"') {
      const quote = text[i];
      i++;
      while (i < text.length) {
        if (text[i] === quote) {
          if (text[i + 1] === quote) {
            i += 2;
            continue;
          }
          i++;
          break;
        }
        i++;
      }
      continue;
    }
    if (text[i] === "-" && text[i + 1] === "-") {
      const end = text.indexOf("\n", i);
      const stop = end < 0 ? text.length : end;
      blank(start, stop);
      i = stop;
      continue;
    }
    if (text[i] === "/" && text[i + 1] === "*") {
      const close = text.indexOf("*/", i + 2);
      const stop = close < 0 ? text.length : close + 2;
      blank(start, stop);
      i = stop;
      continue;
    }
    i++;
  }
  return out.join("");
}

// ---------------------------------------------------------------------------
// Lexical TS call-graph helper (avoids cross-scope same-name collisions)
// ---------------------------------------------------------------------------

export interface LexicalFnEntry {
  readonly node: ts.Node;
  readonly body: ts.Node;
  readonly name: string;
  readonly parentScope: ts.Node;
}

function isScopeOwner(node: ts.Node): boolean {
  return (
    ts.isSourceFile(node) ||
    ts.isBlock(node) ||
    ts.isFunctionDeclaration(node) ||
    ts.isFunctionExpression(node) ||
    ts.isArrowFunction(node) ||
    ts.isMethodDeclaration(node)
  );
}

function enclosingScopeOwner(node: ts.Node): ts.Node {
  let cur = node.parent;
  while (cur !== undefined && !isScopeOwner(cur)) {
    cur = cur.parent;
  }
  return cur ?? node.getSourceFile();
}

export interface LexicalFunctionIndex {
  resolve(name: string, useSite: ts.Node): LexicalFnEntry | undefined;
  readonly all: readonly LexicalFnEntry[];
}

export function buildLexicalFunctionIndex(sf: ts.SourceFile): LexicalFunctionIndex {
  const byScope = new Map<ts.Node, Map<string, LexicalFnEntry>>();
  const all: LexicalFnEntry[] = [];

  const register = (scope: ts.Node, entry: LexicalFnEntry) => {
    let map = byScope.get(scope);
    if (map === undefined) {
      map = new Map();
      byScope.set(scope, map);
    }
    map.set(entry.name, entry);
    all.push(entry);
  };

  const visit = (node: ts.Node): void => {
    if (ts.isFunctionDeclaration(node) && node.name && node.body) {
      const scope = enclosingScopeOwner(node);
      register(scope, { node, body: node.body, name: node.name.text, parentScope: scope });
    } else if (ts.isVariableDeclaration(node) && ts.isIdentifier(node.name) && node.initializer) {
      const init = unwrapExpr(node.initializer);
      if (ts.isArrowFunction(init) || ts.isFunctionExpression(init)) {
        const scope = enclosingScopeOwner(node);
        register(scope, { node: init, body: init.body, name: node.name.text, parentScope: scope });
      }
    }
    ts.forEachChild(node, visit);
  };
  visit(sf);

  const resolve = (name: string, useSite: ts.Node): LexicalFnEntry | undefined => {
    let cur: ts.Node | undefined = useSite;
    while (cur !== undefined) {
      if (isScopeOwner(cur)) {
        const hit = byScope.get(cur)?.get(name);
        if (hit !== undefined) return hit;
      }
      cur = cur.parent;
    }
    return byScope.get(sf)?.get(name);
  };

  return { resolve, all };
}

export function bodyReachesPredicate(
  root: ts.Node,
  predicate: (n: ts.Node) => boolean,
  index: LexicalFunctionIndex,
  visited = new Set<ts.Node>(),
): boolean {
  if (visited.has(root)) return false;
  visited.add(root);
  let found = false;
  const walk = (n: ts.Node): void => {
    if (found) return;
    if (predicate(n)) {
      found = true;
      return;
    }
    if (ts.isCallExpression(n)) {
      const callee = unwrapExpr(n.expression);
      if (ts.isIdentifier(callee)) {
        const target = index.resolve(callee.text, n);
        if (target !== undefined && bodyReachesPredicate(target.body, predicate, index, visited)) {
          found = true;
          return;
        }
      }
    }
    ts.forEachChild(n, walk);
  };
  walk(root);
  return found;
}

// ---------------------------------------------------------------------------
// Guard 1 & 2: SQLite WAL pragmas (per opening function) & LENGTH(CAST(... AS BLOB))
// ---------------------------------------------------------------------------

const SQLITE_WAL_PRAGMA_RE =
  /PRAGMA\s+journal_mode\s*=\s*WAL\b|pragma_update\s*\(\s*[^,;]+,\s*["']journal_mode["']\s*,\s*["']WAL["']\s*\)/iu;

/**
 * Find every `LENGTH(CAST(<expr> AS BLOB))` occurrence supporting arbitrary nested parentheses
 * inside `<expr>` (e.g. `LENGTH(CAST(COALESCE(col, '') AS BLOB))`).
 */
function findLengthCastBlobMatches(
  text: string,
): Array<{ readonly index: number; readonly match: string }> {
  const out: Array<{ readonly index: number; readonly match: string }> = [];
  const startRe = /\bLENGTH\s*\(\s*CAST\s*\(/giu;
  for (const m of text.matchAll(startRe)) {
    const start = m.index ?? 0;
    const castOpen = start + m[0].length - 1;
    let depth = 1;
    let i = castOpen + 1;
    let inQuote: string | null = null;
    while (i < text.length && depth > 0) {
      const ch = text[i];
      if (inQuote !== null) {
        if (ch === inQuote) {
          if (text[i + 1] === inQuote) {
            i += 2;
            continue;
          }
          inQuote = null;
        }
        i++;
        continue;
      }
      if (ch === "'" || ch === '"') {
        inQuote = ch;
        i++;
        continue;
      }
      if (ch === "(") depth++;
      else if (ch === ")") depth--;
      i++;
    }
    if (depth !== 0) continue;
    const castInner = text.slice(castOpen + 1, i - 1);
    if (!/\bAS\s+BLOB\s*$/iu.test(castInner)) continue;
    while (i < text.length && /\s/u.test(text[i] ?? "")) i++;
    if (text[i] !== ")") continue;
    out.push({ index: start, match: text.slice(start, i + 1) });
  }
  return out;
}

function collectTsStringChunks(
  root: ts.Node,
  sf: ts.SourceFile,
): Array<{ readonly text: string; readonly line: number }> {
  const chunks: Array<{ readonly text: string; readonly line: number }> = [];
  const visit = (node: ts.Node): void => {
    if (
      ts.isStringLiteral(node) ||
      ts.isNoSubstitutionTemplateLiteral(node) ||
      ts.isTemplateHead(node) ||
      ts.isTemplateMiddle(node) ||
      ts.isTemplateTail(node)
    ) {
      chunks.push({ text: node.text, line: lineOfNode(sf, node) });
    }
    ts.forEachChild(node, visit);
  };
  visit(root);
  return chunks;
}

interface RustFnBlock {
  readonly name: string;
  readonly hasWal: boolean;
  readonly walLine: number;
  readonly hasLimit: boolean;
  readonly hasAutoVac: boolean;
  readonly calls: ReadonlySet<string>;
}

function extractRustFunctions(codeNoStrings: string, codeWithStrings: string): RustFnBlock[] {
  const fns: RustFnBlock[] = [];
  const fnRe = /\bfn\s+([A-Za-z_][A-Za-z0-9_]*)\b/gu;
  for (const m of codeNoStrings.matchAll(fnRe)) {
    const start = m.index ?? 0;
    const name = m[1] ?? "";
    let i = start + m[0].length;
    let paren = 0;
    let angle = 0;
    let openBrace = -1;
    while (i < codeNoStrings.length) {
      const ch = codeNoStrings[i];
      if (ch === "(") paren++;
      else if (ch === ")" && paren > 0) paren--;
      else if (ch === "<") angle++;
      else if (ch === ">" && angle > 0) angle--;
      else if (paren === 0 && angle === 0) {
        if (ch === "{") {
          openBrace = i;
          break;
        }
        if (ch === ";") break;
      }
      i++;
    }
    if (openBrace < 0) continue;
    let depth = 1;
    let end = openBrace + 1;
    while (end < codeNoStrings.length && depth > 0) {
      if (codeNoStrings[end] === "{") depth++;
      else if (codeNoStrings[end] === "}") depth--;
      end++;
    }
    if (depth !== 0) continue;
    const bodyWithStrings = codeWithStrings.slice(openBrace + 1, end - 1);
    const bodyNoStrings = codeNoStrings.slice(openBrace + 1, end - 1);
    const walMatch = SQLITE_WAL_PRAGMA_RE.exec(bodyWithStrings);
    const calls = new Set<string>();
    for (const c of bodyNoStrings.matchAll(/\b([A-Za-z_][A-Za-z0-9_]*)\s*(?:::<[^>]*>)?\s*\(/gu)) {
      if (c[1] !== undefined) calls.add(c[1]);
    }
    const callsLimitHelper = [...calls].some((c) => /journal_size_limit/iu.test(c));
    const callsAutoVacHelper = [...calls].some((c) => /auto_vacuum/iu.test(c));
    fns.push({
      name,
      hasWal: walMatch !== null,
      walLine: walMatch !== null ? lineNumberAt(codeWithStrings, openBrace + 1 + walMatch.index) : 0,
      hasLimit: /\bjournal_size_limit\b/iu.test(bodyWithStrings) || callsLimitHelper,
      hasAutoVac: /\bauto_vacuum\b/iu.test(bodyWithStrings) || callsAutoVacHelper,
      calls,
    });
  }
  return fns;
}

function rustFnReaches(
  fn: RustFnBlock,
  byName: ReadonlyMap<string, readonly RustFnBlock[]>,
  pick: (f: RustFnBlock) => boolean,
  seen = new Set<RustFnBlock>(),
): boolean {
  if (seen.has(fn)) return false;
  seen.add(fn);
  if (pick(fn)) return true;
  for (const calleeName of fn.calls) {
    for (const candidate of byName.get(calleeName) ?? []) {
      if (rustFnReaches(candidate, byName, pick, seen)) return true;
    }
  }
  return false;
}

export function analyzeSqliteGuards(
  filePath: string,
  text: string,
  sf?: ts.SourceFile,
): PerfGuardFinding[] {
  const file = normalizeRepoPath(filePath);
  const findings: PerfGuardFinding[] = [];

  if (file.endsWith(".rs")) {
    if (!isProductionRust(file)) return findings;
    if (!/journal_mode|length\s*\(/iu.test(text)) return findings;
    const maskedWithStrings = rustProductionMask(text, true);
    const maskedNoStrings = rustProductionMask(text, false);

    if (SQLITE_WAL_PRAGMA_RE.test(maskedWithStrings)) {
      const fns = extractRustFunctions(maskedNoStrings, maskedWithStrings);
      const byName = new Map<string, RustFnBlock[]>();
      for (const f of fns) {
        const list = byName.get(f.name);
        if (list) list.push(f);
        else byName.set(f.name, [f]);
      }
      const walFns = fns.filter((f) => f.hasWal);
      if (walFns.length > 0) {
        const seenFnCount = new Map<string, number>();
        for (const fn of walFns) {
          const ord = (seenFnCount.get(fn.name) ?? 0) + 1;
          seenFnCount.set(fn.name, ord);
          const tag = ord > 1 ? `${fn.name}#${ord}` : fn.name;
          if (!rustFnReaches(fn, byName, (f) => f.hasLimit)) {
            findings.push({
              guard: "sqlite-wal-missing-pragmas",
              file,
              site: `${file}#wal:${tag}:journal_size_limit`,
              line: fn.walLine,
              detail: `SQLite WAL open in fn ${fn.name} missing PRAGMA journal_size_limit`,
            });
          }
          if (!rustFnReaches(fn, byName, (f) => f.hasAutoVac)) {
            findings.push({
              guard: "sqlite-wal-missing-pragmas",
              file,
              site: `${file}#wal:${tag}:auto_vacuum`,
              line: fn.walLine,
              detail: `SQLite WAL open in fn ${fn.name} missing PRAGMA auto_vacuum`,
            });
          }
        }
      } else {
        const walMatch = SQLITE_WAL_PRAGMA_RE.exec(maskedWithStrings);
        const walLine = walMatch !== null ? lineNumberAt(maskedWithStrings, walMatch.index) : 1;
        if (!/\bjournal_size_limit\b/iu.test(maskedWithStrings)) {
          findings.push({
            guard: "sqlite-wal-missing-pragmas",
            file,
            site: `${file}#wal:<top>:journal_size_limit`,
            line: walLine,
            detail: "SQLite WAL open site missing PRAGMA journal_size_limit",
          });
        }
        if (!/\bauto_vacuum\b/iu.test(maskedWithStrings)) {
          findings.push({
            guard: "sqlite-wal-missing-pragmas",
            file,
            site: `${file}#wal:<top>:auto_vacuum`,
            line: walLine,
            detail: "SQLite WAL open site missing PRAGMA auto_vacuum",
          });
        }
      }
    }

    const seenBlob = new Map<string, number>();
    for (const m of findLengthCastBlobMatches(maskedWithStrings)) {
      const normExpr = m.match.replace(/\s+/gu, " ").toLowerCase();
      const ord = (seenBlob.get(normExpr) ?? 0) + 1;
      seenBlob.set(normExpr, ord);
      findings.push({
        guard: "sqlite-length-cast-blob",
        file,
        site: `${file}#blob:${normExpr}#${ord}`,
        line: lineNumberAt(maskedWithStrings, m.index),
        detail: `Use octet_length(...) instead of ${m.match}`,
      });
    }
    return findings;
  }

  if (file.endsWith(".sql")) {
    if (TEST_HELPER_FILE.test(file) || isTestCode(file)) return findings;
    const cleaned = maskSqlComments(text);
    const walMatch = SQLITE_WAL_PRAGMA_RE.exec(cleaned);
    if (walMatch !== null) {
      const walLine = lineNumberAt(cleaned, walMatch.index);
      if (!/\bjournal_size_limit\b/iu.test(cleaned)) {
        findings.push({
          guard: "sqlite-wal-missing-pragmas",
          file,
          site: `${file}#wal:<sql>:journal_size_limit`,
          line: walLine,
          detail: "SQLite WAL open site missing PRAGMA journal_size_limit",
        });
      }
      if (!/\bauto_vacuum\b/iu.test(cleaned)) {
        findings.push({
          guard: "sqlite-wal-missing-pragmas",
          file,
          site: `${file}#wal:<sql>:auto_vacuum`,
          line: walLine,
          detail: "SQLite WAL open site missing PRAGMA auto_vacuum",
        });
      }
    }
    const seenBlob = new Map<string, number>();
    for (const m of findLengthCastBlobMatches(cleaned)) {
      const normExpr = m.match.replace(/\s+/gu, " ").toLowerCase();
      const ord = (seenBlob.get(normExpr) ?? 0) + 1;
      seenBlob.set(normExpr, ord);
      findings.push({
        guard: "sqlite-length-cast-blob",
        file,
        site: `${file}#blob:${normExpr}#${ord}`,
        line: lineNumberAt(cleaned, m.index),
        detail: `Use octet_length(...) instead of ${m.match}`,
      });
    }
    return findings;
  }

  if (!isProductionTs(file)) return findings;
  if (!/journal_mode|length\s*\(/iu.test(text)) return findings;

  const source =
    sf ?? ts.createSourceFile(file, text, ts.ScriptTarget.Latest, true, scriptKindFor(file));
  const index = buildLexicalFunctionIndex(source);
  const allChunks = collectTsStringChunks(source, source);

  const hasLimitPred = (n: ts.Node) =>
    (ts.isStringLiteral(n) ||
      ts.isNoSubstitutionTemplateLiteral(n) ||
      ts.isTemplateHead(n) ||
      ts.isTemplateMiddle(n) ||
      ts.isTemplateTail(n)) &&
    /\bjournal_size_limit\b/iu.test(n.text);

  const hasAutoVacPred = (n: ts.Node) =>
    (ts.isStringLiteral(n) ||
      ts.isNoSubstitutionTemplateLiteral(n) ||
      ts.isTemplateHead(n) ||
      ts.isTemplateMiddle(n) ||
      ts.isTemplateTail(n)) &&
    /\bauto_vacuum\b/iu.test(n.text);

  const walSites: Array<{ readonly fnName: string; readonly scope: ts.Node; readonly line: number }> = [];
  const handledScopes = new Set<ts.Node>();
  const findWalLiterals = (node: ts.Node): void => {
    if (
      (ts.isStringLiteral(node) ||
        ts.isNoSubstitutionTemplateLiteral(node) ||
        ts.isTemplateHead(node) ||
        ts.isTemplateMiddle(node) ||
        ts.isTemplateTail(node)) &&
      SQLITE_WAL_PRAGMA_RE.test(node.text)
    ) {
      let cur: ts.Node | undefined = node.parent;
      let fnScope: ts.Node = source;
      let fnName = "<top>";
      while (cur !== undefined) {
        if (
          ts.isFunctionDeclaration(cur) ||
          ts.isFunctionExpression(cur) ||
          ts.isArrowFunction(cur) ||
          ts.isMethodDeclaration(cur)
        ) {
          fnScope = cur;
          fnName = enclosingTsSymbol(node);
          break;
        }
        cur = cur.parent;
      }
      if (!handledScopes.has(fnScope)) {
        handledScopes.add(fnScope);
        walSites.push({ fnName, scope: fnScope, line: lineOfNode(source, node) });
      }
    }
    ts.forEachChild(node, findWalLiterals);
  };
  findWalLiterals(source);

  const seenWalFn = new Map<string, number>();
  for (const site of walSites) {
    const ord = (seenWalFn.get(site.fnName) ?? 0) + 1;
    seenWalFn.set(site.fnName, ord);
    const tag = ord > 1 ? `${site.fnName}#${ord}` : site.fnName;
    if (!bodyReachesPredicate(site.scope, hasLimitPred, index)) {
      findings.push({
        guard: "sqlite-wal-missing-pragmas",
        file,
        site: `${file}#wal:${tag}:journal_size_limit`,
        line: site.line,
        detail: `SQLite WAL open in ${site.fnName} missing PRAGMA journal_size_limit`,
      });
    }
    if (!bodyReachesPredicate(site.scope, hasAutoVacPred, index)) {
      findings.push({
        guard: "sqlite-wal-missing-pragmas",
        file,
        site: `${file}#wal:${tag}:auto_vacuum`,
        line: site.line,
        detail: `SQLite WAL open in ${site.fnName} missing PRAGMA auto_vacuum`,
      });
    }
  }

  const seenBlob = new Map<string, number>();
  for (const chunk of allChunks) {
    for (const m of findLengthCastBlobMatches(chunk.text)) {
      const offsetLines = (chunk.text.slice(0, m.index).match(/\n/gu) ?? []).length;
      const normExpr = m.match.replace(/\s+/gu, " ").toLowerCase();
      const ord = (seenBlob.get(normExpr) ?? 0) + 1;
      seenBlob.set(normExpr, ord);
      findings.push({
        guard: "sqlite-length-cast-blob",
        file,
        site: `${file}#blob:${normExpr}#${ord}`,
        line: chunk.line + offsetLines,
        detail: `Use octet_length(...) instead of ${m.match}`,
      });
    }
  }

  return findings;
}
