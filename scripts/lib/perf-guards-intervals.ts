// Guard 8: Unpaused setInterval loops in mobile hooks/screens.
// Requires either:
//   (a) active-polarity foreground guard + reactive effect dependency + clearInterval cleanup, OR
//   (b) an AppState "change" / subscribeAppState listener that clears the exact timer on
//       background/inactive (not exclusively inside an active-only branch).
import * as NodeCrypto from "node:crypto";
import ts from "typescript";
import { normalizeRepoPath, scriptKindFor } from "./ratchet-source.ts";
import type { PerfGuardFinding } from "./perf-guards.ts";
import {
  bodyReachesPredicate,
  buildLexicalFunctionIndex,
  enclosingTsOwnerChain,
  isProductionTs,
  lineOfNode,
  unwrapExpr,
  type LexicalFunctionIndex,
} from "./perf-guards-sqlite.ts";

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

function isInactiveAppStateLiteral(expr: ts.Expression): boolean {
  const cur = unwrapExpr(expr);
  return ts.isStringLiteral(cur) && (cur.text === "background" || cur.text === "inactive");
}

function isAppStateExpr(expr: ts.Expression, stateParam: string | null): boolean {
  const cur = unwrapExpr(expr);
  if (isAppStateCurrentState(cur)) return true;
  return stateParam !== null && ts.isIdentifier(cur) && cur.text === stateParam;
}

/**
 * Classify whether `expr` requires active/foreground (`"positive"`) or inactive/background
 * (`"negative"`). When `stateParam` is non-null, also recognizes comparisons against the AppState
 * change listener's state parameter (`nextState === "active"`, `state === "background"`, etc.).
 */
function classifyForegroundCondition(
  expr: ts.Expression,
  stateParam: string | null = null,
): {
  readonly polarity: "positive" | "negative" | null;
  readonly identifiers: readonly string[];
} {
  const cur = unwrapExpr(expr);
  if (ts.isIdentifier(cur) && FOREGROUND_IDENT_RE.test(cur.text)) {
    return { polarity: "positive", identifiers: [cur.text] };
  }
  if (ts.isPrefixUnaryExpression(cur) && cur.operator === ts.SyntaxKind.ExclamationToken) {
    const inner = classifyForegroundCondition(cur.operand, stateParam);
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
        (isAppStateExpr(left, stateParam) && isStringLiteralText(right, "active")) ||
        (isAppStateExpr(right, stateParam) && isStringLiteralText(left, "active"))
      ) {
        return { polarity: "positive", identifiers: [] };
      }
      if (
        (isAppStateExpr(left, stateParam) && isInactiveAppStateLiteral(right)) ||
        (isAppStateExpr(right, stateParam) && isInactiveAppStateLiteral(left))
      ) {
        return { polarity: "negative", identifiers: [] };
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
        (isAppStateExpr(left, stateParam) && isStringLiteralText(right, "active")) ||
        (isAppStateExpr(right, stateParam) && isStringLiteralText(left, "active"))
      ) {
        return { polarity: "negative", identifiers: [] };
      }
      if (
        (isAppStateExpr(left, stateParam) && isInactiveAppStateLiteral(right)) ||
        (isAppStateExpr(right, stateParam) && isInactiveAppStateLiteral(left))
      ) {
        return { polarity: "positive", identifiers: [] };
      }
    }
    // `a && b` is active-positive if EITHER operand requires active (`visible && appActive`);
    // otherwise if either operand requires inactive and neither requires active, it is negative.
    if (op === ts.SyntaxKind.AmpersandAmpersandToken) {
      const l = classifyForegroundCondition(cur.left, stateParam);
      const r = classifyForegroundCondition(cur.right, stateParam);
      const posIds: string[] = [];
      if (l.polarity === "positive") posIds.push(...l.identifiers);
      if (r.polarity === "positive") posIds.push(...r.identifiers);
      if (l.polarity === "positive" || r.polarity === "positive") {
        return { polarity: "positive", identifiers: posIds };
      }
      if (l.polarity === "negative" || r.polarity === "negative") {
        return {
          polarity: "negative",
          identifiers: [
            ...(l.polarity === "negative" ? l.identifiers : []),
            ...(r.polarity === "negative" ? r.identifiers : []),
          ],
        };
      }
    }
    // `a || b` is inactive-negative if EITHER operand triggers on inactive (`!visible || !appActive`).
    if (op === ts.SyntaxKind.BarBarToken) {
      const l = classifyForegroundCondition(cur.left, stateParam);
      const r = classifyForegroundCondition(cur.right, stateParam);
      const negIds: string[] = [];
      if (l.polarity === "negative") negIds.push(...l.identifiers);
      if (r.polarity === "negative") negIds.push(...r.identifiers);
      if (l.polarity === "negative" || r.polarity === "negative") {
        return { polarity: "negative", identifiers: negIds };
      }
      if (l.polarity === "positive" && r.polarity === "positive") {
        return { polarity: "positive", identifiers: [...l.identifiers, ...r.identifiers] };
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

/**
 * Requires at least one reactive foreground identifier AND its presence in the effect dependency
 * array. One-time reads like `AppState.currentState === "active"` yield `identifiers.length === 0`
 * and return `false` so they cannot satisfy effect reactivity without an AppState listener.
 */
function depsArrayContainsAny(depsArg: ts.Expression | undefined, identifiers: readonly string[]): boolean {
  if (identifiers.length === 0 || depsArg === undefined) return false;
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
    const eventArg = call.arguments[0];
    if (eventArg !== undefined && isStringLiteralText(eventArg, "change")) {
      return call.arguments[1];
    }
    return undefined;
  }
  if (ts.isIdentifier(callee) && callee.text === "subscribeAppState") {
    return call.arguments[0];
  }
  return undefined;
}

function firstParamIdentifier(fn: ts.Node): string | null {
  if (!ts.isArrowFunction(fn) && !ts.isFunctionExpression(fn) && !ts.isFunctionDeclaration(fn)) {
    return null;
  }
  const first = fn.parameters[0];
  if (first !== undefined && ts.isIdentifier(first.name)) {
    return first.name.text;
  }
  return null;
}

/**
 * Walks `body` along paths that can execute when the app transitions to background/inactive,
 * skipping active-only branches (`if (state === "active")`, `else` of `state === "background"`,
 * `switch` `case "active":`, and statements after `if (state !== "active") return;`).
 */
function bodyReachesClearOnBackground(
  body: ts.Node,
  stateParam: string | null,
  predicate: (node: ts.Node) => boolean,
  index: LexicalFunctionIndex,
  visited: Set<ts.Node> = new Set(),
  depth = 0,
): boolean {
  if (depth > 4 || visited.has(body)) return false;
  visited.add(body);

  let found = false;
  const walk = (node: ts.Node): void => {
    if (found) return;
    if (predicate(node)) {
      found = true;
      return;
    }
    if (node !== body && ts.isFunctionLike(node)) return;

    if (ts.isBlock(node)) {
      for (const stmt of node.statements) {
        if (found) return;
        walk(stmt);
        // After an early return on inactive/background (`if (state !== "active") return;`),
        // subsequent statements only execute while active.
        if (
          ts.isIfStatement(stmt) &&
          statementAlwaysReturns(stmt.thenStatement) &&
          classifyForegroundCondition(stmt.expression, stateParam).polarity === "negative"
        ) {
          return;
        }
      }
      return;
    }

    if (ts.isIfStatement(node)) {
      const cond = classifyForegroundCondition(node.expression, stateParam);
      if (cond.polarity !== "positive") {
        walk(node.thenStatement);
      }
      if (!found && node.elseStatement !== undefined && cond.polarity !== "negative") {
        walk(node.elseStatement);
      }
      return;
    }

    if (ts.isConditionalExpression(node)) {
      const cond = classifyForegroundCondition(node.condition, stateParam);
      if (cond.polarity !== "positive") walk(node.whenTrue);
      if (!found && cond.polarity !== "negative") walk(node.whenFalse);
      return;
    }

    if (ts.isBinaryExpression(node)) {
      if (node.operatorToken.kind === ts.SyntaxKind.AmpersandAmpersandToken) {
        const cond = classifyForegroundCondition(node.left, stateParam);
        if (cond.polarity !== "positive") walk(node.right);
        return;
      }
      if (node.operatorToken.kind === ts.SyntaxKind.BarBarToken) {
        const cond = classifyForegroundCondition(node.left, stateParam);
        if (cond.polarity !== "negative") walk(node.right);
        return;
      }
    }

    if (ts.isSwitchStatement(node) && isAppStateExpr(node.expression, stateParam)) {
      let activeOnlyFallthrough = false;
      for (const clause of node.caseBlock.clauses) {
        if (found) return;
        const isActiveCase =
          ts.isCaseClause(clause) && isStringLiteralText(clause.expression, "active");
        const isNonActiveCase =
          ts.isDefaultClause(clause) ||
          (ts.isCaseClause(clause) && !isStringLiteralText(clause.expression, "active"));
        if (isNonActiveCase) {
          activeOnlyFallthrough = false;
          for (const stmt of clause.statements) walk(stmt);
        } else if (isActiveCase) {
          activeOnlyFallthrough = clause.statements.length === 0;
          // Active-only case does not run on background/inactive.
        } else if (!activeOnlyFallthrough) {
          for (const stmt of clause.statements) walk(stmt);
        }
      }
      return;
    }

    if (ts.isCallExpression(node)) {
      const callee = unwrapExpr(node.expression);
      if (ts.isIdentifier(callee)) {
        const target = index.resolve(callee.text, node);
        if (
          target !== undefined &&
          bodyReachesClearOnBackground(target.body, null, predicate, index, visited, depth + 1)
        ) {
          found = true;
          return;
        }
      }
    }

    ts.forEachChild(node, walk);
  };

  walk(body);
  return found;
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
          if (target !== undefined) {
            const param = firstParamIdentifier(target.node);
            if (bodyReachesClearOnBackground(target.body, param, pred, index)) {
              paused = true;
              return;
            }
          }
        } else if (ts.isArrowFunction(cb) || ts.isFunctionExpression(cb)) {
          const param = firstParamIdentifier(cb);
          if (bodyReachesClearOnBackground(cb.body, param, pred, index)) {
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

      if (guardIds !== null && effectInfo !== null) {
        // Inside a React effect, foreground gating only pauses on background when the effect
        // re-runs on a reactive foreground signal (in deps) AND cleans up the interval on teardown.
        const reactive = depsArrayContainsAny(effectInfo.call.arguments[1], guardIds);
        const cleansUp = effectReturnsTimerCleanup(cur, timerName, index);
        if (reactive && cleansUp) return true;
      }

      if (effectInfo !== null) {
        return false;
      }
    }
    cur = cur.parent;
  }
  return false;
}

function compactExprToken(expr: ts.Expression | undefined, sf: ts.SourceFile, maxLen: number): string {
  if (expr === undefined) return "_";
  const normalized = expr
    .getText(sf)
    .replace(/\/\*[\s\S]*?\*\//gu, "")
    .replace(/\/\/[^\n]*/gu, "")
    .replace(/\s+/gu, "")
    .replace(/#/gu, "_");
  if (normalized.length <= maxLen) return normalized;
  const hash = NodeCrypto.createHash("sha256").update(normalized).digest("hex").slice(0, 8);
  return `${normalized.slice(0, Math.max(8, maxLen - 9))}~${hash}`;
}

/**
 * Stable, line-number-independent per-call discriminator so replacing one `useEffect` interval
 * inside a component while adding a different `useEffect` interval in the same component cannot
 * collide on `<Component>>useEffect#1`.
 */
function intervalCallSignature(call: ts.CallExpression, sf: ts.SourceFile): string {
  const cbSig = compactExprToken(call.arguments[0], sf, 36);
  const delaySig = compactExprToken(call.arguments[1], sf, 20);
  return `${cbSig}@${delaySig}`;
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
        const sig = intervalCallSignature(call, source);
        const key = `${owner}[${sig}]`;
        const ord = (seen.get(key) ?? 0) + 1;
        seen.set(key, ord);
        findings.push({
          guard: "mobile-unpaused-setinterval",
          file,
          site: `${file}#interval:${key}#${ord}`,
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
