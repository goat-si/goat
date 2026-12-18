// TypeScript/Swift/Kotlin static analyzers (Guards 3-8) backing scripts/lib/perf-guards.ts.
import ts from "typescript";
import { normalizeRepoPath, scriptKindFor } from "./ratchet-source.ts";
import type { PerfGuardFinding } from "./perf-guards.ts";
import {
  bodyReachesPredicate,
  buildLexicalFunctionIndex,
  enclosingTsSymbol,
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
          const sym = enclosingTsSymbol(call);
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
            const base = `${enclosingTsSymbol(node)}:${callee.name.text}`;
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
    const base = `${enclosingTsSymbol(callNode)}:${kind}`;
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
// Guard 6: Strong Swift/Kotlin UniFFI listener retain cycles
// ---------------------------------------------------------------------------

export const UNIFFI_MODULE_PREFIX = "apps/mobile/modules/goat-pen-rs/";
// Require self/this to be the whole argument (followed by `)` or `,`), never `self.weakProxy`.
const SWIFT_STRONG_LISTENER_RE =
  /\.\s*(subscribe|subscribeActivity)\s*\(\s*(?:listener\s*:\s*)?self\s*(?=[),])/gu;
const KOTLIN_STRONG_LISTENER_RE =
  /\.\s*(subscribe|subscribeActivity)\s*\(\s*(?:listener\s*=\s*)?this\s*(?=[),])/gu;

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
  const seen = new Map<string, number>();
  for (const m of masked.matchAll(pattern)) {
    const method = m[1] ?? "subscribe";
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

function isInsideReaderOrPullContext(node: ts.Node, pullAliases: ReadonlySet<string>): boolean {
  let cur: ts.Node | undefined = node.parent;
  while (cur !== undefined) {
    if (
      ts.isPropertyAssignment(cur) &&
      ts.isIdentifier(cur.name) &&
      (cur.name.text === "reader" || cur.name.text === "pull")
    ) {
      return true;
    }
    if (
      ts.isVariableDeclaration(cur) &&
      ts.isIdentifier(cur.name) &&
      (cur.name.text === "reader" || cur.name.text === "pull" || pullAliases.has(cur.name.text))
    ) {
      return true;
    }
    if (ts.isCallExpression(cur)) {
      const exprText = cur.expression.getText();
      if (/\bpull\b/u.test(exprText)) return true;
      for (const alias of pullAliases) {
        if (new RegExp(`\\b${alias}\\b`, "u").test(exprText)) return true;
      }
      for (const arg of cur.arguments) {
        const argText = arg.getText();
        if (/\bpull\b/u.test(argText)) return true;
        for (const alias of pullAliases) {
          if (new RegExp(`\\b${alias}\\b`, "u").test(argText)) return true;
        }
      }
    }
    cur = cur.parent;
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
  const pullAliases = new Set<string>();
  const collectAliases = (node: ts.Node): void => {
    if (ts.isVariableDeclaration(node) && ts.isIdentifier(node.name) && node.initializer) {
      const init = unwrapExpr(node.initializer);
      if (ts.isPropertyAccessExpression(init) && init.name.text === "pull") {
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
        (ts.isIdentifier(callee) && callee.text === "raceFirst") ||
        (ts.isPropertyAccessExpression(callee) && callee.name.text === "raceFirst");
      if (isRaceFirst && isInsideReaderOrPullContext(node, pullAliases)) {
        const sym = enclosingTsSymbol(node);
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
// Guard 8: Unpaused setInterval loops in mobile hooks/screens (AST-only gating)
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

function exprTestsForegroundSignal(expr: ts.Expression): boolean {
  let matched = false;
  const walk = (n: ts.Node): void => {
    if (matched) return;
    if (ts.isIdentifier(n) && FOREGROUND_IDENT_RE.test(n.text)) {
      matched = true;
      return;
    }
    if (
      ts.isPropertyAccessExpression(n) &&
      n.name.text === "currentState" &&
      ts.isIdentifier(unwrapExpr(n.expression)) &&
      (unwrapExpr(n.expression) as ts.Identifier).text === "AppState"
    ) {
      matched = true;
      return;
    }
    ts.forEachChild(n, walk);
  };
  walk(expr);
  return matched;
}

function statementAlwaysReturns(stmt: ts.Statement): boolean {
  if (ts.isReturnStatement(stmt)) return true;
  if (ts.isBlock(stmt)) {
    return stmt.statements.some((s) => ts.isReturnStatement(s));
  }
  return false;
}

function isGuardedByForegroundAst(target: ts.CallExpression, boundary: ts.Node): boolean {
  let cur: ts.Node | undefined = target;
  while (cur !== undefined && cur !== boundary) {
    const parent: ts.Node | undefined = cur.parent;
    if (parent === undefined) break;
    if (ts.isIfStatement(parent) && cur === parent.thenStatement && exprTestsForegroundSignal(parent.expression)) {
      return true;
    }
    if (
      ts.isConditionalExpression(parent) &&
      (cur === parent.whenTrue || cur === parent.whenFalse) &&
      exprTestsForegroundSignal(parent.condition)
    ) {
      return true;
    }
    if (
      ts.isBinaryExpression(parent) &&
      parent.operatorToken.kind === ts.SyntaxKind.AmpersandAmpersandToken &&
      cur === parent.right &&
      exprTestsForegroundSignal(parent.left)
    ) {
      return true;
    }
    if (ts.isBlock(parent)) {
      const idx = parent.statements.indexOf(cur as ts.Statement);
      if (idx > 0) {
        for (let i = 0; i < idx; i++) {
          const earlier = parent.statements[i];
          if (
            earlier !== undefined &&
            ts.isIfStatement(earlier) &&
            statementAlwaysReturns(earlier.thenStatement) &&
            exprTestsForegroundSignal(earlier.expression)
          ) {
            return true;
          }
        }
      }
    }
    cur = parent;
  }
  return false;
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
      if (isGuardedByForegroundAst(callNode, cur)) {
        return true;
      }
      if (scopeHasAppStateClearOfTimer(cur, timerName, index)) {
        return true;
      }
      const parent = cur.parent;
      if (ts.isCallExpression(parent)) {
        const callee = unwrapExpr(parent.expression);
        const hookName = ts.isIdentifier(callee)
          ? callee.text
          : ts.isPropertyAccessExpression(callee)
            ? callee.name.text
            : "";
        if (
          hookName === "useEffect" ||
          hookName === "useLayoutEffect" ||
          hookName === "useFocusEffect"
        ) {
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
  const index = buildLexicalFunctionIndex(source);
  const findings: PerfGuardFinding[] = [];
  const seen = new Map<string, number>();

  const visit = (node: ts.Node): void => {
    if (isSetIntervalCall(node)) {
      const call = node as ts.CallExpression;
      if (!hasForegroundPauseInScope(call, index)) {
        const sym = enclosingTsSymbol(call);
        const ord = (seen.get(sym) ?? 0) + 1;
        seen.set(sym, ord);
        findings.push({
          guard: "mobile-unpaused-setinterval",
          file,
          site: `${file}#interval:${sym}#${ord}`,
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
