// TypeScript/Swift/Kotlin static analyzers (Guards 3-7) backing scripts/lib/perf-guards.ts.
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
  "packages/goat2-client/runtime/",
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
  "packages/goat2-client/runtime/",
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
