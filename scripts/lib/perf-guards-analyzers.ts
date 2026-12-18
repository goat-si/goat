// File-level static analyzers backing scripts/lib/perf-guards.ts.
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

function lineNumberAt(text: string, index: number): number {
  let line = 1;
  for (let i = 0; i < index && i < text.length; i++) {
    if (text[i] === "\n") line++;
  }
  return line;
}

function unwrapExpr(node: ts.Expression): ts.Expression {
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

function lineOfNode(sf: ts.SourceFile, node: ts.Node): number {
  return sf.getLineAndCharacterOfPosition(node.getStart(sf)).line + 1;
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
    if (text[i] === '"') {
      i++;
      while (i < text.length) {
        if (text[i] === "\\") {
          i += 2;
          continue;
        }
        if (text[i] === '"' || text[i] === "\n") {
          i++;
          break;
        }
        i++;
      }
      blank(start, i);
      continue;
    }
    if (text[i] === "'") {
      i++;
      while (i < text.length) {
        if (text[i] === "\\") {
          i += 2;
          continue;
        }
        if (text[i] === "'" || text[i] === "\n") {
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

/** Collect all string and template literal chunks in a TS/JS AST with their line numbers. */
function collectTsStringChunks(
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
  visit(sf);
  return chunks;
}

// ---------------------------------------------------------------------------
// Guard 1 & 2: SQLite WAL pragmas & LENGTH(CAST(... AS BLOB))
// ---------------------------------------------------------------------------

const SQLITE_WAL_PRAGMA_RE =
  /PRAGMA\s+journal_mode\s*=\s*WAL\b|pragma_update\s*\(\s*[^,;]+,\s*["']journal_mode["']\s*,\s*["']WAL["']\s*\)/iu;
const SQLITE_LENGTH_CAST_BLOB_RE = /\bLENGTH\s*\(\s*CAST\s*\([^)]+\bAS\s+BLOB\s*\)\s*\)/giu;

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
    const masked = rustProductionMask(text, true);

    const walMatch = SQLITE_WAL_PRAGMA_RE.exec(masked);
    if (walMatch !== null) {
      const walLine = lineNumberAt(masked, walMatch.index);
      if (!/\bjournal_size_limit\b/iu.test(masked)) {
        findings.push({
          guard: "sqlite-wal-missing-pragmas",
          file,
          line: walLine,
          detail: "SQLite WAL open site missing PRAGMA journal_size_limit",
        });
      }
      if (!/\bauto_vacuum\b/iu.test(masked)) {
        findings.push({
          guard: "sqlite-wal-missing-pragmas",
          file,
          line: walLine,
          detail: "SQLite WAL open site missing PRAGMA auto_vacuum",
        });
      }
    }

    for (const m of masked.matchAll(SQLITE_LENGTH_CAST_BLOB_RE)) {
      findings.push({
        guard: "sqlite-length-cast-blob",
        file,
        line: lineNumberAt(masked, m.index ?? 0),
        detail: `Use octet_length(...) instead of ${m[0]}`,
      });
    }
    return findings;
  }

  if (file.endsWith(".sql")) {
    if (TEST_HELPER_FILE.test(file) || isTestCode(file)) return findings;
    for (const m of text.matchAll(SQLITE_LENGTH_CAST_BLOB_RE)) {
      findings.push({
        guard: "sqlite-length-cast-blob",
        file,
        line: lineNumberAt(text, m.index ?? 0),
        detail: `Use octet_length(...) instead of ${m[0]}`,
      });
    }
    return findings;
  }

  if (!isProductionTs(file)) return findings;
  if (!/journal_mode|length\s*\(/iu.test(text)) return findings;

  const source =
    sf ?? ts.createSourceFile(file, text, ts.ScriptTarget.Latest, true, scriptKindFor(file));
  const chunks = collectTsStringChunks(source);
  const joined = chunks.map((c) => c.text).join("\n");

  const walChunk = chunks.find((c) => SQLITE_WAL_PRAGMA_RE.test(c.text));
  if (walChunk !== undefined) {
    if (!/\bjournal_size_limit\b/iu.test(joined)) {
      findings.push({
        guard: "sqlite-wal-missing-pragmas",
        file,
        line: walChunk.line,
        detail: "SQLite WAL open site missing PRAGMA journal_size_limit",
      });
    }
    if (!/\bauto_vacuum\b/iu.test(joined)) {
      findings.push({
        guard: "sqlite-wal-missing-pragmas",
        file,
        line: walChunk.line,
        detail: "SQLite WAL open site missing PRAGMA auto_vacuum",
      });
    }
  }

  for (const chunk of chunks) {
    for (const m of chunk.text.matchAll(SQLITE_LENGTH_CAST_BLOB_RE)) {
      const offsetLines = (chunk.text.slice(0, m.index ?? 0).match(/\n/gu) ?? []).length;
      findings.push({
        guard: "sqlite-length-cast-blob",
        file,
        line: chunk.line + offsetLines,
        detail: `Use octet_length(...) instead of ${m[0]}`,
      });
    }
  }

  return findings;
}

// ---------------------------------------------------------------------------
// Guard 3: Unbounded Atom.keepAlive on mobile detail atoms
// ---------------------------------------------------------------------------

function importedReactivityAliases(sf: ts.SourceFile): {
  readonly atomNamespaces: Set<string>;
  readonly familyNames: Set<string>;
  readonly keepAliveNames: Set<string>;
} {
  const atomNamespaces = new Set<string>(["Atom"]);
  const familyNames = new Set<string>();
  const keepAliveNames = new Set<string>();
  for (const stmt of sf.statements) {
    if (!ts.isImportDeclaration(stmt) || !ts.isStringLiteral(stmt.moduleSpecifier)) continue;
    const spec = stmt.moduleSpecifier.text;
    if (!/(?:^|\/)effect\/reactivity(?:\/Atom)?$/u.test(spec)) continue;
    const clause = stmt.importClause;
    if (!clause?.namedBindings) continue;
    if (ts.isNamespaceImport(clause.namedBindings)) {
      atomNamespaces.add(clause.namedBindings.name.text);
    } else if (ts.isNamedImports(clause.namedBindings)) {
      for (const el of clause.namedBindings.elements) {
        const exported = (el.propertyName ?? el.name).text;
        const local = el.name.text;
        if (exported === "Atom") atomNamespaces.add(local);
        if (exported === "family") familyNames.add(local);
        if (exported === "keepAlive") keepAliveNames.add(local);
      }
    }
  }
  return { atomNamespaces, familyNames, keepAliveNames };
}

export function analyzeMobileKeepAliveAtoms(
  filePath: string,
  text: string,
  sf?: ts.SourceFile,
): PerfGuardFinding[] {
  const file = normalizeRepoPath(filePath);
  if (!file.startsWith("apps/mobile/src/") || !isProductionTs(file)) return [];
  if (!text.includes("keepAlive") || !text.includes("family")) return [];

  const source =
    sf ?? ts.createSourceFile(file, text, ts.ScriptTarget.Latest, true, scriptKindFor(file));
  const { atomNamespaces, familyNames, keepAliveNames } = importedReactivityAliases(source);
  const findings: PerfGuardFinding[] = [];

  const isFamilyCall = (node: ts.Node): boolean => {
    if (!ts.isCallExpression(node)) return false;
    const callee = unwrapExpr(node.expression);
    if (ts.isIdentifier(callee)) return familyNames.has(callee.text);
    if (ts.isPropertyAccessExpression(callee) && callee.name.text === "family") {
      const base = unwrapExpr(callee.expression);
      return ts.isIdentifier(base) && atomNamespaces.has(base.text);
    }
    return false;
  };

  const isKeepAliveRef = (node: ts.Node): boolean => {
    if (ts.isPropertyAccessExpression(node) && node.name.text === "keepAlive") {
      const base = unwrapExpr(node.expression);
      return ts.isIdentifier(base) && atomNamespaces.has(base.text);
    }
    if (ts.isIdentifier(node) && keepAliveNames.has(node.text)) {
      const parent = node.parent;
      // Ignore the import specifier itself.
      if (ts.isImportSpecifier(parent)) return false;
      // Avoid double-counting `Atom.keepAlive` where `keepAlive` is the property name.
      if (ts.isPropertyAccessExpression(parent) && parent.name === node) return false;
      return true;
    }
    return false;
  };

  const visit = (node: ts.Node, inFamily: boolean): void => {
    if (isFamilyCall(node)) {
      const call = node as ts.CallExpression;
      for (const arg of call.arguments) visit(arg, true);
      return;
    }
    if (inFamily && isKeepAliveRef(node)) {
      findings.push({
        guard: "mobile-unbounded-keepalive-atom",
        file,
        line: lineOfNode(source, node),
        detail: "Unbounded Atom.keepAlive inside Atom.family retains every key for the mobile session",
      });
      return;
    }
    ts.forEachChild(node, (child) => visit(child, inFamily));
  };

  visit(source, false);
  return findings;
}

// ---------------------------------------------------------------------------
// Guard 4: Raw Date.parse(...) inside .sort()/.toSorted() comparators
// ---------------------------------------------------------------------------

export const SORT_DATE_PARSE_PREFIXES = [
  "packages/client-runtime/src/",
  "apps/mobile/src/",
  "apps/web/src/",
] as const;

function isDateParseCall(node: ts.Node): boolean {
  if (!ts.isCallExpression(node)) return false;
  const callee = unwrapExpr(node.expression);
  return (
    ts.isPropertyAccessExpression(callee) &&
    callee.name.text === "parse" &&
    ts.isIdentifier(unwrapExpr(callee.expression)) &&
    (unwrapExpr(callee.expression) as ts.Identifier).text === "Date"
  );
}

interface LocalFnInfo {
  readonly directHit: boolean;
  readonly calls: ReadonlySet<string>;
}

function buildLocalCallGraph(
  sf: ts.SourceFile,
  predicate: (node: ts.Node) => boolean,
): Map<string, LocalFnInfo> {
  const graph = new Map<string, LocalFnInfo>();
  const scanBody = (root: ts.Node): LocalFnInfo => {
    let directHit = false;
    const calls = new Set<string>();
    const walk = (n: ts.Node): void => {
      if (predicate(n)) directHit = true;
      if (ts.isCallExpression(n)) {
        const callee = unwrapExpr(n.expression);
        if (ts.isIdentifier(callee)) calls.add(callee.text);
      }
      ts.forEachChild(n, walk);
    };
    walk(root);
    return { directHit, calls };
  };
  const collect = (node: ts.Node): void => {
    if (ts.isFunctionDeclaration(node) && node.name && node.body) {
      graph.set(node.name.text, scanBody(node.body));
    } else if (ts.isVariableDeclaration(node) && ts.isIdentifier(node.name) && node.initializer) {
      const init = unwrapExpr(node.initializer);
      if (ts.isArrowFunction(init) || ts.isFunctionExpression(init)) {
        graph.set(node.name.text, scanBody(init.body));
      }
    }
    ts.forEachChild(node, collect);
  };
  collect(sf);
  return graph;
}

function reachesHit(
  name: string,
  graph: ReadonlyMap<string, LocalFnInfo>,
  seen = new Set<string>(),
): boolean {
  if (seen.has(name)) return false;
  seen.add(name);
  const info = graph.get(name);
  if (info === undefined) return false;
  if (info.directHit) return true;
  for (const callee of info.calls) {
    if (reachesHit(callee, graph, seen)) return true;
  }
  return false;
}

function expressionReachesPredicate(
  node: ts.Node,
  predicate: (n: ts.Node) => boolean,
  graph: ReadonlyMap<string, LocalFnInfo>,
): boolean {
  let found = false;
  const walk = (n: ts.Node): void => {
    if (found) return;
    if (predicate(n)) {
      found = true;
      return;
    }
    if (ts.isCallExpression(n)) {
      const callee = unwrapExpr(n.expression);
      if (ts.isIdentifier(callee) && reachesHit(callee.text, graph)) {
        found = true;
        return;
      }
    }
    ts.forEachChild(n, walk);
  };
  walk(node);
  return found;
}

export function analyzeSortComparatorDateParse(
  filePath: string,
  text: string,
  sf?: ts.SourceFile,
): PerfGuardFinding[] {
  const file = normalizeRepoPath(filePath);
  if (!SORT_DATE_PARSE_PREFIXES.some((p) => file.startsWith(p)) || !isProductionTs(file)) return [];
  if (!text.includes("Date.parse") || (!text.includes(".sort(") && !text.includes(".toSorted("))) {
    return [];
  }

  const source =
    sf ?? ts.createSourceFile(file, text, ts.ScriptTarget.Latest, true, scriptKindFor(file));
  const graph = buildLocalCallGraph(source, isDateParseCall);
  const findings: PerfGuardFinding[] = [];

  const visit = (node: ts.Node): void => {
    if (ts.isCallExpression(node)) {
      const callee = unwrapExpr(node.expression);
      if (
        ts.isPropertyAccessExpression(callee) &&
        (callee.name.text === "sort" || callee.name.text === "toSorted") &&
        node.arguments.length >= 1
      ) {
        const rawCb = node.arguments[0];
        if (rawCb !== undefined) {
          const cb = unwrapExpr(rawCb);
          let hasDateParse = false;
          if (ts.isArrowFunction(cb) || ts.isFunctionExpression(cb)) {
            hasDateParse = expressionReachesPredicate(cb.body, isDateParseCall, graph);
          } else if (ts.isIdentifier(cb)) {
            hasDateParse = reachesHit(cb.text, graph);
          }
          if (hasDateParse) {
            findings.push({
              guard: "sort-comparator-date-parse",
              file,
              line: lineOfNode(source, node),
              detail: `Date.parse() inside .${callee.name.text}() comparator (pre-parse timestamps before sorting)`,
            });
          }
        }
      }
    }
    ts.forEachChild(node, visit);
  };

  visit(source);
  return findings;
}

// ---------------------------------------------------------------------------
// Guard 5: Object.values(cards) scans inside high-frequency sync callbacks
// ---------------------------------------------------------------------------

export const SYNC_CARDS_SCAN_PREFIXES = [
  "apps/web/src/",
  "apps/mobile/src/",
  "packages/client-runtime/src/",
  "packages/goat2-client/src/",
] as const;

function isCardsExpr(expr: ts.Expression): boolean {
  const cur = unwrapExpr(expr);
  if (ts.isIdentifier(cur)) return /(?:^cards$|Cards$)/u.test(cur.text);
  if (ts.isPropertyAccessExpression(cur)) return /(?:^cards$|Cards$)/u.test(cur.name.text);
  if (
    ts.isBinaryExpression(cur) &&
    (cur.operatorToken.kind === ts.SyntaxKind.QuestionQuestionToken ||
      cur.operatorToken.kind === ts.SyntaxKind.BarBarToken)
  ) {
    return isCardsExpr(cur.left);
  }
  return false;
}

function isObjectValuesCardsCall(node: ts.Node): boolean {
  if (!ts.isCallExpression(node)) return false;
  const callee = unwrapExpr(node.expression);
  if (
    !ts.isPropertyAccessExpression(callee) ||
    callee.name.text !== "values" ||
    !ts.isIdentifier(unwrapExpr(callee.expression)) ||
    (unwrapExpr(callee.expression) as ts.Identifier).text !== "Object"
  ) {
    return false;
  }
  const firstArg = node.arguments[0];
  return firstArg !== undefined && isCardsExpr(firstArg);
}

export function analyzeSyncCallbackCardsScan(
  filePath: string,
  text: string,
  sf?: ts.SourceFile,
): PerfGuardFinding[] {
  const file = normalizeRepoPath(filePath);
  if (!SYNC_CARDS_SCAN_PREFIXES.some((p) => file.startsWith(p)) || !isProductionTs(file)) return [];
  if (!text.includes("Object.values") || !/cards/iu.test(text)) return [];

  const source =
    sf ?? ts.createSourceFile(file, text, ts.ScriptTarget.Latest, true, scriptKindFor(file));
  const graph = buildLocalCallGraph(source, isObjectValuesCardsCall);
  const findings: PerfGuardFinding[] = [];

  const checkCallbackArg = (
    rawCb: ts.Expression | undefined,
    kind: string,
    callNode: ts.Node,
  ): void => {
    if (rawCb === undefined) return;
    const cb = unwrapExpr(rawCb);
    let hits = false;
    if (ts.isIdentifier(cb)) {
      hits = reachesHit(cb.text, graph);
    } else if (ts.isArrowFunction(cb) || ts.isFunctionExpression(cb)) {
      hits = expressionReachesPredicate(cb.body, isObjectValuesCardsCall, graph);
    }
    if (hits) {
      findings.push({
        guard: "sync-callback-cards-scan",
        file,
        line: lineOfNode(source, callNode),
        detail: `Object.values(cards) scan inside high-frequency sync callback (${kind})`,
      });
    }
  };

  const visit = (node: ts.Node): void => {
    if (ts.isCallExpression(node)) {
      const callee = unwrapExpr(node.expression);
      if (ts.isPropertyAccessExpression(callee)) {
        const method = callee.name.text;
        if (method === "subscribe" || method === "watchCards") {
          checkCallbackArg(node.arguments[0], method, node);
        } else if (
          method === "make" &&
          ts.isIdentifier(unwrapExpr(callee.expression)) &&
          (unwrapExpr(callee.expression) as ts.Identifier).text === "Atom"
        ) {
          checkCallbackArg(node.arguments[0], "Atom.make", node);
        }
      } else if (ts.isIdentifier(callee)) {
        if (callee.text === "useHostSelector") {
          checkCallbackArg(node.arguments[0], "useHostSelector", node);
        } else if (callee.text === "useSyncExternalStore") {
          checkCallbackArg(node.arguments[1], "useSyncExternalStore", node);
        }
      }
    } else if (
      ts.isFunctionDeclaration(node) &&
      node.name !== undefined &&
      /Delta$/u.test(node.name.text) &&
      node.body !== undefined
    ) {
      if (expressionReachesPredicate(node.body, isObjectValuesCardsCall, graph)) {
        findings.push({
          guard: "sync-callback-cards-scan",
          file,
          line: lineOfNode(source, node),
          detail: `Object.values(cards) scan inside incremental delta function (${node.name.text})`,
        });
      }
    }
    ts.forEachChild(node, visit);
  };

  visit(source);
  return findings;
}

// ---------------------------------------------------------------------------
// Guard 6: Strong Swift/Kotlin UniFFI listener retain cycles
// ---------------------------------------------------------------------------

export const UNIFFI_MODULE_PREFIX = "apps/mobile/modules/goat-pen-rs/";
const SWIFT_STRONG_LISTENER_RE = /\.\s*(?:subscribe|subscribeActivity)\s*\(\s*(?:listener\s*:\s*)?self\b/gu;
const KOTLIN_STRONG_LISTENER_RE = /\.\s*(?:subscribe|subscribeActivity)\s*\(\s*(?:listener\s*=\s*)?this\b/gu;

export function analyzeUniffiStrongListeners(filePath: string, text: string): PerfGuardFinding[] {
  const file = normalizeRepoPath(filePath);
  if (!file.startsWith(UNIFFI_MODULE_PREFIX)) return [];
  if (/(?:\/tests?\/|Tests?\.swift$|Test\.kt$)/iu.test(file)) return [];
  const isSwift = file.endsWith(".swift");
  const isKotlin = file.endsWith(".kt");
  if (!isSwift && !isKotlin) return [];

  const masked = maskSwiftOrKotlin(text);
  const pattern = isSwift ? SWIFT_STRONG_LISTENER_RE : KOTLIN_STRONG_LISTENER_RE;
  const findings: PerfGuardFinding[] = [];
  for (const m of masked.matchAll(pattern)) {
    findings.push({
      guard: "uniffi-strong-self-listener",
      file,
      line: lineNumberAt(masked, m.index ?? 0),
      detail: `Strong ${isSwift ? "Swift" : "Kotlin"} UniFFI listener retain cycle (${m[0].trim()}); wrap in a weak proxy`,
    });
  }
  return findings;
}

// ---------------------------------------------------------------------------
// Guard 7: Effect.raceFirst per-frame reader pull regressions in RPC protocol
// ---------------------------------------------------------------------------

export const RPC_PROTOCOL_FILE_RE = /^packages\/client-runtime\/src\/rpc\/protocol(?:\.[cm]?[jt]sx?|\/.*)$/u;

export function analyzeRpcProtocolRaceFirst(
  filePath: string,
  text: string,
  sf?: ts.SourceFile,
): PerfGuardFinding[] {
  const file = normalizeRepoPath(filePath);
  if (!RPC_PROTOCOL_FILE_RE.test(file) || !isProductionTs(file)) return [];
  if (!text.includes("raceFirst")) return [];

  const source =
    sf ?? ts.createSourceFile(file, text, ts.ScriptTarget.Latest, true, scriptKindFor(file));
  const findings: PerfGuardFinding[] = [];

  const visit = (node: ts.Node): void => {
    if (ts.isCallExpression(node)) {
      const callee = unwrapExpr(node.expression);
      const isRaceFirst =
        (ts.isIdentifier(callee) && callee.text === "raceFirst") ||
        (ts.isPropertyAccessExpression(callee) && callee.name.text === "raceFirst");
      if (isRaceFirst) {
        findings.push({
          guard: "rpc-protocol-racefirst-pull",
          file,
          line: lineOfNode(source, node),
          detail: "Avoid Effect.raceFirst on per-frame reader.pull in RPC protocol",
        });
      }
    }
    ts.forEachChild(node, visit);
  };

  visit(source);
  return findings;
}

// ---------------------------------------------------------------------------
// Guard 8: Unpaused setInterval loops in mobile hooks/screens
// ---------------------------------------------------------------------------

export const MOBILE_INTERVAL_PRIMITIVES = new Set<string>([
  "apps/mobile/src/lib/useForegroundInterval.ts",
  "apps/mobile/src/lib/useLiveClock.ts",
]);

const FOREGROUND_SIGNAL_RE =
  /\b(?:appActive|isAppActive|foreground|isForeground|appForeground|screenActive|isScreenActive)\b/u;

function isSetIntervalCall(node: ts.Node): boolean {
  if (!ts.isCallExpression(node)) return false;
  const callee = unwrapExpr(node.expression);
  if (ts.isIdentifier(callee)) return callee.text === "setInterval";
  if (ts.isPropertyAccessExpression(callee) && callee.name.text === "setInterval") {
    const base = unwrapExpr(callee.expression);
    return ts.isIdentifier(base) && (base.text === "globalThis" || base.text === "window");
  }
  return false;
}

function isClearIntervalCall(node: ts.Node): boolean {
  if (!ts.isCallExpression(node)) return false;
  const callee = unwrapExpr(node.expression);
  if (ts.isIdentifier(callee)) return callee.text === "clearInterval";
  if (ts.isPropertyAccessExpression(callee) && callee.name.text === "clearInterval") {
    const base = unwrapExpr(callee.expression);
    return ts.isIdentifier(base) && (base.text === "globalThis" || base.text === "window");
  }
  return false;
}

function scopeHasAppStateClearInterval(
  scopeNode: ts.Node,
  clearGraph: ReadonlyMap<string, LocalFnInfo>,
): boolean {
  let paused = false;
  const walk = (n: ts.Node): void => {
    if (paused) return;
    if (ts.isCallExpression(n)) {
      const callee = unwrapExpr(n.expression);
      if (
        ts.isPropertyAccessExpression(callee) &&
        callee.name.text === "addEventListener" &&
        ts.isIdentifier(unwrapExpr(callee.expression)) &&
        (unwrapExpr(callee.expression) as ts.Identifier).text === "AppState"
      ) {
        const handler = n.arguments[1];
        if (handler !== undefined) {
          const cb = unwrapExpr(handler);
          if (ts.isIdentifier(cb)) {
            if (reachesHit(cb.text, clearGraph)) {
              paused = true;
              return;
            }
          } else if (ts.isArrowFunction(cb) || ts.isFunctionExpression(cb)) {
            if (expressionReachesPredicate(cb.body, isClearIntervalCall, clearGraph)) {
              paused = true;
              return;
            }
          }
        }
      }
    }
    ts.forEachChild(n, walk);
  };
  walk(scopeNode);
  return paused;
}

function hasForegroundPauseInScope(
  callNode: ts.CallExpression,
  sf: ts.SourceFile,
  clearGraph: ReadonlyMap<string, LocalFnInfo>,
): boolean {
  // Walk up through enclosing function/effect scopes; a setInterval inside a hook/effect is
  // foreground-paused when its enclosing effect/function explicitly checks a foreground/AppState
  // signal or wires AppState.addEventListener("change", handler) where `handler` reaches
  // clearInterval (not merely an unmount cleanup or an active-only refresh).
  let cur: ts.Node | undefined = callNode.parent;
  let inspectedFunctions = 0;
  while (cur !== undefined && inspectedFunctions < 3) {
    if (
      ts.isArrowFunction(cur) ||
      ts.isFunctionExpression(cur) ||
      ts.isFunctionDeclaration(cur)
    ) {
      inspectedFunctions++;
      const scopeText = cur.getText(sf);
      if (
        /\bif\s*\([^)]*(?:appActive|isAppActive|foreground|isForeground|appForeground|screenActive|isScreenActive|AppState\.currentState)/u.test(
          scopeText,
        )
      ) {
        return true;
      }
      if (scopeHasAppStateClearInterval(cur, clearGraph)) {
        return true;
      }
      // Stop climbing at a useEffect/useFocusEffect call boundary so an unrelated AppState
      // listener in a sibling effect does not falsely exempt an unpaused interval.
      const parent = cur.parent;
      if (ts.isCallExpression(parent)) {
        const callee = unwrapExpr(parent.expression);
        const hookName = ts.isIdentifier(callee)
          ? callee.text
          : ts.isPropertyAccessExpression(callee)
            ? callee.name.text
            : "";
        if (hookName === "useEffect" || hookName === "useLayoutEffect") {
          const deps = parent.arguments[1];
          if (deps !== undefined && FOREGROUND_SIGNAL_RE.test(deps.getText(sf))) {
            return true;
          }
          return false;
        }
        if (hookName === "useFocusEffect") {
          return false;
        }
      }
    }
    cur = cur.parent;
  }
  return false;
}

export function analyzeMobileUnpausedIntervals(
  filePath: string,
  text: string,
  sf?: ts.SourceFile,
): PerfGuardFinding[] {
  const file = normalizeRepoPath(filePath);
  if (!file.startsWith("apps/mobile/src/") || !isProductionTs(file)) return [];
  if (MOBILE_INTERVAL_PRIMITIVES.has(file)) return [];
  if (!text.includes("setInterval")) return [];

  const source =
    sf ?? ts.createSourceFile(file, text, ts.ScriptTarget.Latest, true, scriptKindFor(file));
  const clearGraph = buildLocalCallGraph(source, isClearIntervalCall);
  const findings: PerfGuardFinding[] = [];

  const visit = (node: ts.Node): void => {
    if (isSetIntervalCall(node)) {
      const call = node as ts.CallExpression;
      if (!hasForegroundPauseInScope(call, source, clearGraph)) {
        findings.push({
          guard: "mobile-unpaused-setinterval",
          file,
          line: lineOfNode(source, call),
          detail:
            "Unpaused setInterval in mobile code; use useForegroundInterval/useFocusedForegroundInterval or pause on AppState background",
        });
      }
    }
    ts.forEachChild(node, visit);
  };

  visit(source);
  return findings;
}

