// Static guards for web work that repeats while nothing the person sees changes: intervals that run on a hidden page, and
// subscriptions that run on every streamed frame. Backs scripts/lib/perf-guards.ts.
//
// They read syntax in one file. An aliased setInterval, a self-rearming setTimeout or a walk behind an imported helper
// that is not named below passes them; apps/web/src/perf/idleWork.test.tsx covers the known readers by behaviour.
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
  if (ts.isCallExpression(node)) return CARD_WALKS.has(calleeName(node));
  if (!ts.isForInStatement(node) && !ts.isForOfStatement(node)) return false;
  const over = unwrapExpr(node.expression);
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

/** client.getSnapshot itself, or a function that only returns client.getSnapshot(). */
function isWholeSnapshot(raw: ts.Expression | undefined): boolean {
  return meanings(raw).some((expr) => {
    if (isClientMember(expr, "getSnapshot")) return true;
    if (!ts.isArrowFunction(expr) || ts.isBlock(expr.body)) return false;
    const body = unwrapExpr(expr.body);
    return ts.isCallExpression(body) && isClientMember(unwrapExpr(body.expression), "getSnapshot");
  });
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
      if (name === "useSyncExternalStore" && isWholeSnapshot(node.arguments[1])) {
        record("whole-snapshot-subscription", "snapshot", node, "renders on every streamed frame (select a slice with useHostSelector or useCardsSelector)");
      }
      if (walksOnFrame(node)) {
        record("stream-frame-card-walk", "walk", node, "walks the cards on every streamed frame (use useCardsSelector or cardsSubscribeOf)");
      }
    }
    ts.forEachChild(node, visit);
  };
  visit(source);
  return findings;
}
