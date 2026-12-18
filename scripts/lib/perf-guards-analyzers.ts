// TypeScript/Swift/Kotlin static analyzers (Guards 3-8) backing scripts/lib/perf-guards.ts.
import ts from "typescript";
import { normalizeRepoPath, scriptKindFor } from "./ratchet-source.ts";
import type { PerfGuardFinding } from "./perf-guards.ts";
import {
  bodyReachesPredicate,
  buildLexicalFunctionIndex,
  enclosingTsOwnerChain,
  isProductionTs,
  lineNumberAt,
  lineOfNode,
  maskSwiftOrKotlin,
  unwrapExpr,
  type LexicalFunctionIndex,
} from "./perf-guards-sqlite.ts";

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
  const index = buildLexicalFunctionIndex(source);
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
      if (ts.isImportSpecifier(parent)) return false;
      if (ts.isPropertyAccessExpression(parent) && parent.name === node) return false;
      return true;
    }
    return false;
  };

  const seenSym = new Map<string, number>();
  const visit = (node: ts.Node): void => {
    if (isFamilyCall(node)) {
      const call = node as ts.CallExpression;
      const factoryArg = call.arguments[0];
      if (factoryArg !== undefined) {
        const arg = unwrapExpr(factoryArg);
        let leaks = false;
        if (ts.isIdentifier(arg)) {
          const target = index.resolve(arg.text, call);
          if (target !== undefined && bodyReachesPredicate(target.body, isKeepAliveRef, index)) {
            leaks = true;
          }
        } else {
          leaks = bodyReachesPredicate(arg, isKeepAliveRef, index);
        }
        if (leaks) {
          const sym = enclosingTsOwnerChain(call);
          const ord = (seenSym.get(sym) ?? 0) + 1;
          seenSym.set(sym, ord);
          findings.push({
            guard: "mobile-unbounded-keepalive-atom",
            file,
            site: `${file}#family:${sym}#${ord}`,
            line: lineOfNode(source, call),
            detail: "Unbounded Atom.keepAlive inside Atom.family retains every key for the mobile session",
          });
        }
      }
      return;
    }
    ts.forEachChild(node, visit);
  };

  visit(source);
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
  const index = buildLexicalFunctionIndex(source);
  const findings: PerfGuardFinding[] = [];
  const seenKey = new Map<string, number>();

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
            hasDateParse = bodyReachesPredicate(cb.body, isDateParseCall, index);
          } else if (ts.isIdentifier(cb)) {
            const target = index.resolve(cb.text, node);
            if (target !== undefined) {
              hasDateParse = bodyReachesPredicate(target.body, isDateParseCall, index);
            }
          }
          if (hasDateParse) {
            const base = `${enclosingTsOwnerChain(node)}:${callee.name.text}`;
            const ord = (seenKey.get(base) ?? 0) + 1;
            seenKey.set(base, ord);
            findings.push({
              guard: "sort-comparator-date-parse",
              file,
              site: `${file}#sort:${base}#${ord}`,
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

function isCallbackExpr(expr: ts.Expression, index: LexicalFunctionIndex, useSite: ts.Node): boolean {
  const cur = unwrapExpr(expr);
  if (ts.isArrowFunction(cur) || ts.isFunctionExpression(cur)) return true;
  if (ts.isIdentifier(cur)) return index.resolve(cur.text, useSite) !== undefined;
  return false;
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
  const index = buildLexicalFunctionIndex(source);
  const findings: PerfGuardFinding[] = [];
  const seenKey = new Map<string, number>();

  const recordHit = (kind: string, callNode: ts.Node, customDetail?: string) => {
    const base = `${enclosingTsOwnerChain(callNode)}:${kind}`;
    const ord = (seenKey.get(base) ?? 0) + 1;
    seenKey.set(base, ord);
    findings.push({
      guard: "sync-callback-cards-scan",
      file,
      site: `${file}#sync:${base}#${ord}`,
      line: lineOfNode(source, callNode),
      detail: customDetail ?? `Object.values(cards) scan inside high-frequency sync callback (${kind})`,
    });
  };

  const checkCallbackArg = (
    rawCb: ts.Expression | undefined,
    kind: string,
    callNode: ts.Node,
  ): boolean => {
    if (rawCb === undefined) return false;
    const cb = unwrapExpr(rawCb);
    let hits = false;
    if (ts.isIdentifier(cb)) {
      const target = index.resolve(cb.text, callNode);
      if (target !== undefined) {
        hits = bodyReachesPredicate(target.body, isObjectValuesCardsCall, index);
      }
    } else if (ts.isArrowFunction(cb) || ts.isFunctionExpression(cb)) {
      hits = bodyReachesPredicate(cb.body, isObjectValuesCardsCall, index);
    }
    if (hits) recordHit(kind, callNode);
    return hits;
  };

  const visit = (node: ts.Node): void => {
    if (ts.isCallExpression(node)) {
      const callee = unwrapExpr(node.expression);
      if (ts.isPropertyAccessExpression(callee)) {
        const method = callee.name.text;
        if (method === "subscribe") {
          const arg0 = node.arguments[0];
          const arg1 = node.arguments[1];
          if (arg0 !== undefined && isCallbackExpr(arg0, index, node)) {
            checkCallbackArg(arg0, method, node);
          } else if (arg1 !== undefined && isCallbackExpr(arg1, index, node)) {
            checkCallbackArg(arg1, method, node);
          }
        } else if (method === "watchCards") {
          checkCallbackArg(node.arguments[0], method, node);
        } else if (
          method === "make" &&
          ts.isIdentifier(unwrapExpr(callee.expression)) &&
          (unwrapExpr(callee.expression) as ts.Identifier).text === "Atom"
        ) {
          checkCallbackArg(node.arguments[0], "Atom.make", node);
        } else if (method === "useSyncExternalStore") {
          checkCallbackArg(node.arguments[1], "useSyncExternalStore", node);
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
      if (bodyReachesPredicate(node.body, isObjectValuesCardsCall, index)) {
        recordHit(
          `delta:${node.name.text}`,
          node,
          `Object.values(cards) scan inside incremental delta function (${node.name.text})`,
        );
      }
    } else if (
      ts.isVariableDeclaration(node) &&
      ts.isIdentifier(node.name) &&
      /Delta$/u.test(node.name.text) &&
      node.initializer !== undefined
    ) {
      const init = unwrapExpr(node.initializer);
      if (
        (ts.isArrowFunction(init) || ts.isFunctionExpression(init)) &&
        bodyReachesPredicate(init.body, isObjectValuesCardsCall, index)
      ) {
        recordHit(
          `delta:${node.name.text}`,
          node,
          `Object.values(cards) scan inside incremental delta function (${node.name.text})`,
        );
      }
    }
    ts.forEachChild(node, visit);
  };

  visit(source);
  return findings;
}

// ---------------------------------------------------------------------------
// Guard 6: Strong Swift/Kotlin UniFFI listener retain cycles (direct self/this + strong aliases)
// ---------------------------------------------------------------------------

export const UNIFFI_MODULE_PREFIX = "apps/mobile/modules/goat-pen-rs/";

function collectStrongSelfAliases(masked: string, isSwift: boolean): Set<string> {
  const aliases = new Set<string>([isSwift ? "self" : "this"]);
  const declRe = isSwift
    ? /\b(?:let|var)\s+([A-Za-z_][A-Za-z0-9_]*)(?:\s*:\s*[^=\n]+)?\s*=\s*([A-Za-z_][A-Za-z0-9_]*)\s*(?=[;\n]|$)/gu
    : /\b(?:val|var)\s+([A-Za-z_][A-Za-z0-9_]*)(?:\s*:\s*[^=\n]+)?\s*=\s*([A-Za-z_][A-Za-z0-9_]*)\s*(?=[;\n]|$)/gu;
  let changed = true;
  while (changed) {
    changed = false;
    for (const m of masked.matchAll(declRe)) {
      const lhs = m[1] ?? "";
      const rhs = m[2] ?? "";
      if (lhs && aliases.has(rhs) && !aliases.has(lhs)) {
        // Skip explicit weak bindings (`weak var x = self`).
        const prefix = masked.slice(Math.max(0, (m.index ?? 0) - 16), m.index ?? 0);
        if (/\b(?:weak|unowned)\s*$/u.test(prefix)) continue;
        aliases.add(lhs);
        changed = true;
      }
    }
  }
  return aliases;
}

export function analyzeUniffiStrongListeners(filePath: string, text: string): PerfGuardFinding[] {
  const file = normalizeRepoPath(filePath);
  if (!file.startsWith(UNIFFI_MODULE_PREFIX)) return [];
  if (/(?:\/tests?\/|Tests?\.swift$|Test\.kt$)/iu.test(file)) return [];
  const isSwift = file.endsWith(".swift");
  const isKotlin = file.endsWith(".kt");
  if (!isSwift && !isKotlin) return [];

  const masked = maskSwiftOrKotlin(text);
  const strongAliases = collectStrongSelfAliases(masked, isSwift);
  const callRe = isSwift
    ? /\.\s*(subscribe|subscribeActivity)\s*\(\s*(?:listener\s*:\s*)?([A-Za-z_][A-Za-z0-9_]*)\s*(?=[),])/gu
    : /\.\s*(subscribe|subscribeActivity)\s*\(\s*(?:listener\s*=\s*)?([A-Za-z_][A-Za-z0-9_]*)\s*(?=[),])/gu;

  const findings: PerfGuardFinding[] = [];
  const seen = new Map<string, number>();
  for (const m of masked.matchAll(callRe)) {
    const method = m[1] ?? "subscribe";
    const arg = m[2] ?? "";
    if (!strongAliases.has(arg)) continue;
    const ord = (seen.get(method) ?? 0) + 1;
    seen.set(method, ord);
    findings.push({
      guard: "uniffi-strong-self-listener",
      file,
      site: `${file}#uniffi:${method}#${ord}`,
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

function importedEffectRaceFirstNames(sf: ts.SourceFile): {
  readonly namespaces: Set<string>;
  readonly directNames: Set<string>;
} {
  const namespaces = new Set<string>(["Effect"]);
  const directNames = new Set<string>(["raceFirst"]);
  for (const stmt of sf.statements) {
    if (!ts.isImportDeclaration(stmt) || !ts.isStringLiteral(stmt.moduleSpecifier)) continue;
    const spec = stmt.moduleSpecifier.text;
    if (!/^effect(?:\/Effect)?$/u.test(spec)) continue;
    const clause = stmt.importClause;
    if (!clause?.namedBindings) continue;
    if (ts.isNamespaceImport(clause.namedBindings)) {
      namespaces.add(clause.namedBindings.name.text);
    } else if (ts.isNamedImports(clause.namedBindings)) {
      for (const el of clause.namedBindings.elements) {
        const exported = (el.propertyName ?? el.name).text;
        const local = el.name.text;
        if (exported === "Effect") namespaces.add(local);
        if (exported === "raceFirst") directNames.add(local);
      }
    }
  }
  return { namespaces, directNames };
}

function exprReferencesPull(expr: ts.Node, pullAliases: ReadonlySet<string>): boolean {
  let found = false;
  const walk = (n: ts.Node): void => {
    if (found) return;
    if (ts.isPropertyAccessExpression(n) && n.name.text === "pull") {
      found = true;
      return;
    }
    if (ts.isIdentifier(n) && pullAliases.has(n.text)) {
      found = true;
      return;
    }
    ts.forEachChild(n, walk);
  };
  walk(expr);
  return found;
}

function raceFirstTargetsPull(call: ts.CallExpression, pullAliases: ReadonlySet<string>): boolean {
  // Case 1: direct call `Effect.raceFirst(reader.pull, expired)` or `race(nextFrame, expired)`.
  for (const arg of call.arguments) {
    if (exprReferencesPull(arg, pullAliases)) return true;
  }
  // Case 2: piped call `reader.pull.pipe(..., Effect.raceFirst(expired))` or `pipe(nextFrame, race(expired))`.
  const parent = call.parent;
  if (parent !== undefined && ts.isCallExpression(parent)) {
    const pCallee = unwrapExpr(parent.expression);
    if (ts.isPropertyAccessExpression(pCallee) && pCallee.name.text === "pipe") {
      if (exprReferencesPull(pCallee.expression, pullAliases)) return true;
    } else if (ts.isIdentifier(pCallee) && pCallee.text === "pipe") {
      const firstArg = parent.arguments[0];
      if (firstArg !== undefined && exprReferencesPull(firstArg, pullAliases)) return true;
    }
  }
  return false;
}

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
  const { namespaces, directNames } = importedEffectRaceFirstNames(source);

  const pullAliases = new Set<string>(["pull"]);
  const collectAliases = (node: ts.Node): void => {
    if (ts.isVariableDeclaration(node) && ts.isIdentifier(node.name) && node.initializer) {
      const init = unwrapExpr(node.initializer);
      if (
        (ts.isPropertyAccessExpression(init) && init.name.text === "pull") ||
        (ts.isIdentifier(init) && pullAliases.has(init.text))
      ) {
        pullAliases.add(node.name.text);
      }
    }
    ts.forEachChild(node, collectAliases);
  };
  collectAliases(source);

  const findings: PerfGuardFinding[] = [];
  const seen = new Map<string, number>();

  const visit = (node: ts.Node): void => {
    if (ts.isCallExpression(node)) {
      const callee = unwrapExpr(node.expression);
      const isRaceFirst =
        (ts.isIdentifier(callee) && directNames.has(callee.text)) ||
        (ts.isPropertyAccessExpression(callee) &&
          callee.name.text === "raceFirst" &&
          ts.isIdentifier(unwrapExpr(callee.expression)) &&
          namespaces.has((unwrapExpr(callee.expression) as ts.Identifier).text));
      if (isRaceFirst && raceFirstTargetsPull(node, pullAliases)) {
        const sym = enclosingTsOwnerChain(node);
        const ord = (seen.get(sym) ?? 0) + 1;
        seen.set(sym, ord);
        findings.push({
          guard: "rpc-protocol-racefirst-pull",
          file,
          site: `${file}#rpc:${sym}:raceFirst#${ord}`,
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
// Requires active polarity + effect reactivity (deps) + clearInterval cleanup, OR
// AppState.addEventListener/subscribeAppState clearing the exact timer on background.
// ---------------------------------------------------------------------------

export const MOBILE_INTERVAL_PRIMITIVES = new Set<string>([
  "apps/mobile/src/lib/useForegroundInterval.ts",
  "apps/mobile/src/lib/useLiveClock.ts",
]);

const FOREGROUND_IDENT_RE =
  /^(?:appActive|isAppActive|foreground|isForeground|appForeground|screenActive|isScreenActive)$/u;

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

function assignedTimerIdentifier(callNode: ts.CallExpression): string | null {
  const parent = callNode.parent;
  if (ts.isVariableDeclaration(parent) && ts.isIdentifier(parent.name)) {
    return parent.name.text;
  }
  if (
    ts.isBinaryExpression(parent) &&
    parent.operatorToken.kind === ts.SyntaxKind.EqualsToken &&
    ts.isIdentifier(unwrapExpr(parent.left))
  ) {
    return (unwrapExpr(parent.left) as ts.Identifier).text;
  }
  return null;
}

function isAppStateCurrentState(expr: ts.Expression): boolean {
  const cur = unwrapExpr(expr);
  return (
    ts.isPropertyAccessExpression(cur) &&
    cur.name.text === "currentState" &&
    ts.isIdentifier(unwrapExpr(cur.expression)) &&
    (unwrapExpr(cur.expression) as ts.Identifier).text === "AppState"
  );
}

function isStringLiteralText(expr: ts.Expression, expected: string): boolean {
  const cur = unwrapExpr(expr);
  return ts.isStringLiteral(cur) && cur.text === expected;
}

/**
 * Determine whether `expr` guarantees the app is active (`"positive"` — active when true) or
 * inactive/backgrounded (`"negative"` — inactive when true), and return the foreground identifier(s)
 * checked so callers can verify effect dependency reactivity.
 */
function classifyForegroundCondition(expr: ts.Expression): {
  readonly polarity: "positive" | "negative" | null;
  readonly identifiers: readonly string[];
} {
  const cur = unwrapExpr(expr);
  if (ts.isIdentifier(cur) && FOREGROUND_IDENT_RE.test(cur.text)) {
    return { polarity: "positive", identifiers: [cur.text] };
  }
  if (ts.isPrefixUnaryExpression(cur) && cur.operator === ts.SyntaxKind.ExclamationToken) {
    const inner = classifyForegroundCondition(cur.operand);
    if (inner.polarity === "positive") return { polarity: "negative", identifiers: inner.identifiers };
    if (inner.polarity === "negative") return { polarity: "positive", identifiers: inner.identifiers };
    return { polarity: null, identifiers: [] };
  }
  if (ts.isBinaryExpression(cur)) {
    const op = cur.operatorToken.kind;
    if (op === ts.SyntaxKind.EqualsEqualsEqualsToken || op === ts.SyntaxKind.EqualsEqualsToken) {
      const left = unwrapExpr(cur.left);
      const right = unwrapExpr(cur.right);
      if (ts.isIdentifier(left) && FOREGROUND_IDENT_RE.test(left.text)) {
        if (right.kind === ts.SyntaxKind.TrueKeyword) return { polarity: "positive", identifiers: [left.text] };
        if (right.kind === ts.SyntaxKind.FalseKeyword) return { polarity: "negative", identifiers: [left.text] };
      }
      if (ts.isIdentifier(right) && FOREGROUND_IDENT_RE.test(right.text)) {
        if (left.kind === ts.SyntaxKind.TrueKeyword) return { polarity: "positive", identifiers: [right.text] };
        if (left.kind === ts.SyntaxKind.FalseKeyword) return { polarity: "negative", identifiers: [right.text] };
      }
      if (
        (isAppStateCurrentState(left) && isStringLiteralText(right, "active")) ||
        (isAppStateCurrentState(right) && isStringLiteralText(left, "active"))
      ) {
        return { polarity: "positive", identifiers: [] };
      }
    }
    if (op === ts.SyntaxKind.ExclamationEqualsEqualsToken || op === ts.SyntaxKind.ExclamationEqualsToken) {
      const left = unwrapExpr(cur.left);
      const right = unwrapExpr(cur.right);
      if (ts.isIdentifier(left) && FOREGROUND_IDENT_RE.test(left.text)) {
        if (right.kind === ts.SyntaxKind.FalseKeyword) return { polarity: "positive", identifiers: [left.text] };
        if (right.kind === ts.SyntaxKind.TrueKeyword) return { polarity: "negative", identifiers: [left.text] };
      }
      if (ts.isIdentifier(right) && FOREGROUND_IDENT_RE.test(right.text)) {
        if (left.kind === ts.SyntaxKind.FalseKeyword) return { polarity: "positive", identifiers: [right.text] };
        if (left.kind === ts.SyntaxKind.TrueKeyword) return { polarity: "negative", identifiers: [right.text] };
      }
      if (
        (isAppStateCurrentState(left) && isStringLiteralText(right, "active")) ||
        (isAppStateCurrentState(right) && isStringLiteralText(left, "active"))
      ) {
        return { polarity: "negative", identifiers: [] };
      }
    }
    // `a && b` is active-positive if EITHER operand requires active (`visible && appActive`).
    if (op === ts.SyntaxKind.AmpersandAmpersandToken) {
      const l = classifyForegroundCondition(cur.left);
      const r = classifyForegroundCondition(cur.right);
      const ids: string[] = [];
      if (l.polarity === "positive") ids.push(...l.identifiers);
      if (r.polarity === "positive") ids.push(...r.identifiers);
      if (l.polarity === "positive" || r.polarity === "positive") {
        return { polarity: "positive", identifiers: ids };
      }
    }
    // `a || b` is inactive-negative if EITHER operand triggers on inactive (`!visible || !appActive`).
    if (op === ts.SyntaxKind.BarBarToken) {
      const l = classifyForegroundCondition(cur.left);
      const r = classifyForegroundCondition(cur.right);
      const ids: string[] = [];
      if (l.polarity === "negative") ids.push(...l.identifiers);
      if (r.polarity === "negative") ids.push(...r.identifiers);
      if (l.polarity === "negative" || r.polarity === "negative") {
        return { polarity: "negative", identifiers: ids };
      }
    }
  }
  return { polarity: null, identifiers: [] };
}

function statementAlwaysReturns(stmt: ts.Statement): boolean {
  if (ts.isReturnStatement(stmt)) return true;
  if (ts.isBlock(stmt)) {
    return stmt.statements.some((s) => ts.isReturnStatement(s));
  }
  return false;
}

/**
 * Returns the list of foreground identifiers that guard `target` with POSITIVE active polarity
 * inside `boundary`, or null if no active-polarity guard protects `target`.
 */
function activeForegroundGuardIds(
  target: ts.CallExpression,
  boundary: ts.Node,
): readonly string[] | null {
  let cur: ts.Node | undefined = target;
  while (cur !== undefined && cur !== boundary) {
    const parent: ts.Node | undefined = cur.parent;
    if (parent === undefined) break;
    if (ts.isIfStatement(parent)) {
      const cond = classifyForegroundCondition(parent.expression);
      if (cur === parent.thenStatement && cond.polarity === "positive") {
        return cond.identifiers;
      }
      if (cur === parent.elseStatement && cond.polarity === "negative") {
        return cond.identifiers;
      }
    }
    if (ts.isConditionalExpression(parent)) {
      const cond = classifyForegroundCondition(parent.condition);
      if (cur === parent.whenTrue && cond.polarity === "positive") return cond.identifiers;
      if (cur === parent.whenFalse && cond.polarity === "negative") return cond.identifiers;
    }
    if (
      ts.isBinaryExpression(parent) &&
      parent.operatorToken.kind === ts.SyntaxKind.AmpersandAmpersandToken &&
      cur === parent.right
    ) {
      const cond = classifyForegroundCondition(parent.left);
      if (cond.polarity === "positive") return cond.identifiers;
    }
    if (ts.isBlock(parent)) {
      const idx = parent.statements.indexOf(cur as ts.Statement);
      if (idx > 0) {
        for (let i = 0; i < idx; i++) {
          const earlier = parent.statements[i];
          if (
            earlier !== undefined &&
            ts.isIfStatement(earlier) &&
            statementAlwaysReturns(earlier.thenStatement)
          ) {
            const cond = classifyForegroundCondition(earlier.expression);
            if (cond.polarity === "negative") {
              return cond.identifiers;
            }
          }
        }
      }
    }
    cur = parent;
  }
  return null;
}

function clearsTimerPredicate(timerName: string | null): (n: ts.Node) => boolean {
  return (n: ts.Node): boolean => {
    if (!ts.isCallExpression(n)) return false;
    const callee = unwrapExpr(n.expression);
    const isClear =
      (ts.isIdentifier(callee) && callee.text === "clearInterval") ||
      (ts.isPropertyAccessExpression(callee) &&
        callee.name.text === "clearInterval" &&
        ts.isIdentifier(unwrapExpr(callee.expression)) &&
        ((unwrapExpr(callee.expression) as ts.Identifier).text === "globalThis" ||
          (unwrapExpr(callee.expression) as ts.Identifier).text === "window"));
    if (!isClear || timerName === null) return false;
    const arg = n.arguments[0];
    return arg !== undefined && ts.isIdentifier(unwrapExpr(arg)) && (unwrapExpr(arg) as ts.Identifier).text === timerName;
  };
}

function depsArrayContainsAny(depsArg: ts.Expression | undefined, identifiers: readonly string[]): boolean {
  if (identifiers.length === 0) return true;
  if (depsArg === undefined) return false;
  const arr = unwrapExpr(depsArg);
  if (!ts.isArrayLiteralExpression(arr)) return false;
  const wanted = new Set(identifiers);
  for (const el of arr.elements) {
    const inner = unwrapExpr(el);
    if (ts.isIdentifier(inner) && wanted.has(inner.text)) return true;
  }
  return false;
}

/** True when an effect callback returns a cleanup that reaches `clearInterval(timerName)`. */
function effectReturnsTimerCleanup(
  effectFn: ts.ArrowFunction | ts.FunctionExpression | ts.FunctionDeclaration,
  timerName: string | null,
  index: LexicalFunctionIndex,
): boolean {
  if (timerName === null) return false;
  const pred = clearsTimerPredicate(timerName);
  const body = effectFn.body;
  if (body === undefined) return false;
  if (!ts.isBlock(body)) return bodyReachesPredicate(body, pred, index);
  let hasCleanup = false;
  const findReturns = (node: ts.Node): void => {
    if (hasCleanup) return;
    if (node !== body && ts.isFunctionLike(node)) return;
    if (ts.isReturnStatement(node) && node.expression !== undefined) {
      const ret = unwrapExpr(node.expression);
      if (ts.isArrowFunction(ret) || ts.isFunctionExpression(ret)) {
        if (bodyReachesPredicate(ret.body, pred, index)) {
          hasCleanup = true;
          return;
        }
      } else if (ts.isIdentifier(ret)) {
        const target = index.resolve(ret.text, node);
        if (target !== undefined && bodyReachesPredicate(target.body, pred, index)) {
          hasCleanup = true;
          return;
        }
      }
    }
    ts.forEachChild(node, findReturns);
  };
  findReturns(body);
  return hasCleanup;
}

function appStateListenerCallback(call: ts.CallExpression): ts.Expression | undefined {
  const callee = unwrapExpr(call.expression);
  if (
    ts.isPropertyAccessExpression(callee) &&
    callee.name.text === "addEventListener" &&
    ts.isIdentifier(unwrapExpr(callee.expression)) &&
    (unwrapExpr(callee.expression) as ts.Identifier).text === "AppState"
  ) {
    return call.arguments[1];
  }
  if (ts.isIdentifier(callee) && callee.text === "subscribeAppState") {
    return call.arguments[0];
  }
  return undefined;
}

function scopeHasAppStateClearOfTimer(
  scopeNode: ts.Node,
  timerName: string | null,
  index: LexicalFunctionIndex,
): boolean {
  if (timerName === null) return false;
  const pred = clearsTimerPredicate(timerName);
  let paused = false;
  const walk = (n: ts.Node): void => {
    if (paused) return;
    if (ts.isCallExpression(n)) {
      const handler = appStateListenerCallback(n);
      if (handler !== undefined) {
        const cb = unwrapExpr(handler);
        if (ts.isIdentifier(cb)) {
          const target = index.resolve(cb.text, n);
          if (target !== undefined && bodyReachesPredicate(target.body, pred, index)) {
            paused = true;
            return;
          }
        } else if (ts.isArrowFunction(cb) || ts.isFunctionExpression(cb)) {
          if (bodyReachesPredicate(cb.body, pred, index)) {
            paused = true;
            return;
          }
        }
      }
    }
    ts.forEachChild(n, walk);
  };
  walk(scopeNode);
  return paused;
}

function enclosingEffectCall(
  fn: ts.ArrowFunction | ts.FunctionExpression | ts.FunctionDeclaration,
): { readonly kind: "effect" | "callback"; readonly call: ts.CallExpression } | null {
  const parent = fn.parent;
  if (parent === undefined || !ts.isCallExpression(parent)) return null;
  const callee = unwrapExpr(parent.expression);
  const name = ts.isIdentifier(callee)
    ? callee.text
    : ts.isPropertyAccessExpression(callee)
      ? callee.name.text
      : "";
  if (name === "useEffect" || name === "useLayoutEffect") {
    return { kind: "effect", call: parent };
  }
  if (name === "useCallback") {
    const outer = parent.parent;
    if (outer !== undefined && ts.isCallExpression(outer)) {
      const oCallee = unwrapExpr(outer.expression);
      const oName = ts.isIdentifier(oCallee)
        ? oCallee.text
        : ts.isPropertyAccessExpression(oCallee)
          ? oCallee.name.text
          : "";
      if (oName === "useFocusEffect") {
        return { kind: "callback", call: parent };
      }
    }
  }
  if (name === "useFocusEffect") {
    return { kind: "effect", call: parent };
  }
  return null;
}

function hasForegroundPauseInScope(
  callNode: ts.CallExpression,
  index: LexicalFunctionIndex,
): boolean {
  const timerName = assignedTimerIdentifier(callNode);
  let cur: ts.Node | undefined = callNode.parent;
  let inspectedFunctions = 0;
  while (cur !== undefined && inspectedFunctions < 3) {
    if (
      ts.isArrowFunction(cur) ||
      ts.isFunctionExpression(cur) ||
      ts.isFunctionDeclaration(cur)
    ) {
      inspectedFunctions++;
      const effectInfo = enclosingEffectCall(cur);
      const guardIds = activeForegroundGuardIds(callNode, cur);

      if (scopeHasAppStateClearOfTimer(cur, timerName, index)) {
        return true;
      }

      if (guardIds !== null) {
        if (effectInfo !== null) {
          // Inside a React effect, foreground gating only pauses on background when the effect
          // re-runs on the foreground signal (in deps) AND cleans up the interval on teardown.
          const reactive = depsArrayContainsAny(effectInfo.call.arguments[1], guardIds);
          const cleansUp = effectReturnsTimerCleanup(cur, timerName, index);
          if (reactive && cleansUp) return true;
        } else if (guardIds.length === 0) {
          // Non-effect synchronous check like `if (AppState.currentState === "active") startWakeWatch()`.
          // Only valid when paired with an AppState listener clearing the timer (handled above).
        }
      }

      if (effectInfo !== null) {
        return false;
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
  const index = buildLexicalFunctionIndex(source);
  const findings: PerfGuardFinding[] = [];
  const seen = new Map<string, number>();

  const visit = (node: ts.Node): void => {
    if (isSetIntervalCall(node)) {
      const call = node as ts.CallExpression;
      if (!hasForegroundPauseInScope(call, index)) {
        const owner = enclosingTsOwnerChain(call);
        const ord = (seen.get(owner) ?? 0) + 1;
        seen.set(owner, ord);
        findings.push({
          guard: "mobile-unpaused-setinterval",
          file,
          site: `${file}#interval:${owner}#${ord}`,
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
