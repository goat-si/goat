// Static guards for web work that repeats while nothing the person sees changes: intervals that run on a hidden page, and
// subscriptions that run on every streamed frame. Backs scripts/lib/perf-guards.ts.
//
// They read syntax in one file. These pass them: an aliased setInterval, a self-rearming setTimeout, a walk behind an
// imported helper that is not named below, a destructured subscribe, a client under a name that does not end in "client",
// and a class method given as the listener. apps/web/src/perf/idleWork.test.tsx covers the known readers by behaviour.
// Object.values(cards) belongs to sync-callback-cards-scan.
import ts from "typescript";
import { normalizeRepoPath, scriptKindFor } from "./ratchet-source.ts";
import type { PerfGuardFinding, PerfGuardId } from "./perf-guards.ts";
import {
  bodyReachesPredicate,
  buildLexicalFunctionIndex,
  enclosingTsOwnerChain,
  isProductionTs,
  lineOfNode,
  unwrapExpr,
  type LexicalFunctionIndex,
} from "./perf-guards-sqlite.ts";

export const WEB_WAKE_PREFIX = "apps/web/src/";
const VISIBLE_INTERVAL_FILE = "apps/web/src/lib/visibleInterval.ts";

/** Lookups that walk the card map (all of them, or on a miss). */
const CARD_WALKS = new Set(["findThreadCard", "keyMachine", "machineForNode", "placeMachine", "resolveThreadLinkKey", "resolveThreadOpenKey"]);

export function mayWakeWeb(file: string, text: string): boolean {
  return file.startsWith(WEB_WAKE_PREFIX) && /setInterval|useSyncExternalStore|useHostSelector|useOptionalHostSelector|\.subscribe\b/u.test(text);
}

function calleeName(call: ts.CallExpression): string {
  const callee = unwrapExpr(call.expression);
  if (ts.isIdentifier(callee)) return callee.text;
  return ts.isPropertyAccessExpression(callee) ? callee.name.text : "";
}

function isClientExpr(expr: ts.Expression): boolean {
  const cur = unwrapExpr(expr);
  const name = ts.isIdentifier(cur) ? cur.text : ts.isPropertyAccessExpression(cur) ? cur.name.text : "";
  return /client$/iu.test(name);
}

function isClientMember(node: ts.Node, member: string): boolean {
  return ts.isPropertyAccessExpression(node) && node.name.text === member && isClientExpr(node.expression);
}

function isCardWalk(node: ts.Node): boolean {
  if (ts.isForInStatement(node)) return isCardMap(node.expression);
  if (!ts.isCallExpression(node)) return false;
  const name = calleeName(node);
  if (CARD_WALKS.has(name)) return true;
  const callee = unwrapExpr(node.expression);
  return (name === "keys" || name === "entries") && ts.isPropertyAccessExpression(callee) && ts.isIdentifier(callee.expression) &&
    callee.expression.text === "Object" && node.arguments[0] !== undefined && isCardMap(node.arguments[0]);
}

function isCardMap(raw: ts.Expression): boolean {
  const over = unwrapExpr(raw);
  if (ts.isBinaryExpression(over)) return isCardMap(over.left);
  const name = ts.isIdentifier(over) ? over.text : ts.isPropertyAccessExpression(over) ? over.name.text : "";
  return /(?:^cards|Cards)$/u.test(name);
}

/** The initializer of the nearest const/let of that name in an enclosing block. */
function initializerOf(name: ts.Identifier): ts.Expression | undefined {
  for (let scope: ts.Node | undefined = name.parent; scope !== undefined; scope = scope.parent) {
    if (!ts.isBlock(scope) && !ts.isSourceFile(scope)) continue;
    for (const statement of scope.statements) {
      if (!ts.isVariableStatement(statement)) continue;
      for (const declaration of statement.declarationList.declarations) {
        if (ts.isIdentifier(declaration.name) && declaration.name.text === name.text) return declaration.initializer;
      }
    }
  }
  return undefined;
}

/** The expressions an argument can stand for: both sides of a condition, a named const, the function inside useCallback. */
function meanings(raw: ts.Expression | undefined, seen = new Set<ts.Node>()): ts.Expression[] {
  if (raw === undefined) return [];
  const expr = unwrapExpr(raw);
  if (seen.has(expr)) return [];
  seen.add(expr);
  if (ts.isConditionalExpression(expr)) return [...meanings(expr.whenTrue, seen), ...meanings(expr.whenFalse, seen)];
  if (ts.isBinaryExpression(expr)) return [...meanings(expr.left, seen), ...meanings(expr.right, seen)];
  if (ts.isCallExpression(expr) && /^use(?:Callback|Memo)$/u.test(calleeName(expr))) return meanings(expr.arguments[0], seen);
  if (ts.isIdentifier(expr)) {
    const init = initializerOf(expr);
    return init === undefined ? [expr] : meanings(init, seen);
  }
  return [expr];
}

function reaches(raw: ts.Expression | undefined, predicate: (node: ts.Node) => boolean, index: LexicalFunctionIndex): boolean {
  return meanings(raw).some((expr) => {
    if (ts.isIdentifier(expr)) {
      const target = index.resolve(expr.text, expr);
      return target !== undefined && bodyReachesPredicate(target.body, predicate, index);
    }
    return bodyReachesPredicate(expr, predicate, index);
  });
}

/** What a function answers when returning is all it does. */
function onlyAnswer(expr: ts.Expression): ts.Expression | undefined {
  if (!ts.isArrowFunction(expr) && !ts.isFunctionExpression(expr)) return undefined;
  if (!ts.isBlock(expr.body)) return unwrapExpr(expr.body);
  const [only] = expr.body.statements;
  return expr.body.statements.length === 1 && only !== undefined && ts.isReturnStatement(only) && only.expression !== undefined
    ? unwrapExpr(only.expression)
    : undefined;
}

/** The snapshot or its whole state: both are new objects on every streamed frame. */
function isWhole(answer: ts.Expression | undefined, isSnapshot: (expr: ts.Expression) => boolean): boolean {
  if (answer === undefined) return false;
  return isSnapshot(answer) || (ts.isPropertyAccessExpression(answer) && answer.name.text === "state" && isSnapshot(unwrapExpr(answer.expression)));
}

/** A read of client.getSnapshot itself, or one that only returns client.getSnapshot() or its state. */
function readsWholeSnapshot(raw: ts.Expression | undefined): boolean {
  return meanings(raw).some((expr) => isClientMember(expr, "getSnapshot") ||
    isWhole(onlyAnswer(expr), (answer) => ts.isCallExpression(answer) && isClientMember(unwrapExpr(answer.expression), "getSnapshot")));
}

/** A selector that answers its own argument or the state of it. */
function selectsWholeSnapshot(raw: ts.Expression | undefined): boolean {
  return meanings(raw).some((expr) => {
    const parameter = ts.isArrowFunction(expr) || ts.isFunctionExpression(expr) ? expr.parameters[0]?.name : undefined;
    if (parameter === undefined || !ts.isIdentifier(parameter)) return false;
    return isWhole(onlyAnswer(expr), (answer) => ts.isIdentifier(answer) && answer.text === parameter.text);
  });
}

/** An equality function written at the call decides what renders, such as (a, b) => a.cards === b.cards. */
function comparesItself(raw: ts.Expression | undefined): boolean {
  return meanings(raw).some((expr) => ts.isArrowFunction(expr) || ts.isFunctionExpression(expr));
}

function subscribesToWholeSnapshot(call: ts.CallExpression): boolean {
  const name = calleeName(call);
  if (name === "useSyncExternalStore") return readsWholeSnapshot(call.arguments[1]);
  if (name === "useHostSelector") return selectsWholeSnapshot(call.arguments[0]) && !comparesItself(call.arguments[1]);
  return name === "useOptionalHostSelector" && selectsWholeSnapshot(call.arguments[1]) && !comparesItself(call.arguments[3]);
}

export function analyzeWebWakes(filePath: string, text: string, sf?: ts.SourceFile): PerfGuardFinding[] {
  const file = normalizeRepoPath(filePath);
  if (!isProductionTs(file) || !mayWakeWeb(file, text)) return [];
  const source = sf ?? ts.createSourceFile(file, text, ts.ScriptTarget.Latest, true, scriptKindFor(file));
  const index = buildLexicalFunctionIndex(source);
  const findings: PerfGuardFinding[] = [];
  const seenKey = new Map<string, number>();

  const record = (guard: PerfGuardId, tag: string, call: ts.CallExpression, detail: string) => {
    const base = `${tag}:${enclosingTsOwnerChain(call)}:${calleeName(call)}`;
    const ord = (seenKey.get(base) ?? 0) + 1;
    seenKey.set(base, ord);
    findings.push({ guard, file, site: `${file}#${base}#${ord}`, line: lineOfNode(source, call), detail });
  };

  const walksOnFrame = (call: ts.CallExpression): boolean => {
    const name = calleeName(call);
    if (name === "useHostSelector") return reaches(call.arguments[0], isCardWalk, index);
    if (name === "useOptionalHostSelector") return reaches(call.arguments[1], isCardWalk, index);
    if (name === "useSyncExternalStore") {
      return reaches(call.arguments[0], (node) => isClientMember(node, "subscribe"), index) && reaches(call.arguments[1], isCardWalk, index);
    }
    return isClientMember(unwrapExpr(call.expression), "subscribe") && reaches(call.arguments[0], isCardWalk, index);
  };

  const visit = (node: ts.Node): void => {
    if (ts.isCallExpression(node)) {
      const name = calleeName(node);
      if (name === "setInterval" && file !== VISIBLE_INTERVAL_FILE) {
        record("web-raw-interval", "interval", node, "setInterval runs on while the page is hidden (use visibleInterval from lib/visibleInterval.ts)");
      }
      if (subscribesToWholeSnapshot(node)) {
        record("whole-snapshot-subscription", "snapshot", node, "renders on every streamed frame (select a slice with useHostSelector or useCardsSelector)");
      }
      if (walksOnFrame(node)) {
        record("stream-frame-card-walk", "walk", node, "walks the cards on every streamed frame (use useCardsSelector or cardsSubscribeOf; a listener that returns early while the card map is the same may be listed by hand in the allowlist with that reason)");
      }
    }
    ts.forEachChild(node, visit);
  };
  visit(source);
  return findings;
}
