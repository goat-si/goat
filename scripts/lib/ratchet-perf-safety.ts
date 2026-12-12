// Part 13 P13-0 visit-only TypeScript AST scanners (no oxlint dependency), wired into scripts/lib/ratchets.ts:
// store subscriptions that re-render on any change of a whole store or collection, strings built with += in a loop
// (Hermes copies the whole string each time), Enter-key handlers in DOM code with no IME composition guard, and
// import() of native mobile modules outside the reviewed lazy-load list (scripts/mobile-lazy-import-allowlist.json).
import * as NodeFS from "node:fs";
import * as NodePath from "node:path";
import { fileURLToPath } from "node:url";
import ts from "typescript";
import {
  CODE_FILE_PATTERN, DECLARATION_FILE_PATTERN, GENERATED_PATTERN, IGNORED_DIRS_PATTERN, LIFTED_V1_PACKAGE_FILES, isTestCode,
  normalizeRepoPath, scriptKindFor,
} from "./ratchet-source.ts";
import type { RatchetFinding } from "./ratchets.ts";

export const PERF_SAFETY_RATCHET_IDS = [
  "react-effect-hooks-justified",
  "hot-map-subscriptions",
  "loop-string-concat",
  "ime-enter-guard-missing",
  "form-ime-submit-guard-missing",
  "mobile-unsafe-dynamic-imports",
] as const;

export type PerfSafetyRatchetId = (typeof PERF_SAFETY_RATCHET_IDS)[number];

export const PERF_SAFETY_DESCRIPTIONS: Readonly<Record<PerfSafetyRatchetId, string>> = {
  "react-effect-hooks-justified":
    "React effect hooks in apps/web a reason comment takes out of react-effect-hooks: frozen, so comments cannot grow the effect count (Part 13 P13-0)",
  "hot-map-subscriptions":
    "use*Store calls with no selector, an identity selector, a new object/array/collection or a whole by*/*ById/*Map/*Set/*List/entries member, not wrapped in useShallow (scripts/lib/ratchet-perf-safety.ts)",
  "loop-string-concat":
    "String building with += or x = x + ... inside a loop or array-iteration callback (Hermes copies the string each time; scripts/lib/ratchet-perf-safety.ts)",
  "ime-enter-guard-missing":
    "Enter key checks (key/code Enter or NumpadEnter, keyCode 13) in DOM code with no isImeComposingEvent, isComposing or keyCode 229 guard on the same event in their function chain",
  "form-ime-submit-guard-missing":
    "<form onSubmit> elements in DOM code without the IME form props (useImeSafeFormProps / createImeSafeFormProps from ui-state/imeForm, not overridden by a later key, composition, blur or pointer handler): a form submits on Enter by itself, also on the Enter that ends an IME composition (#5660)",
  "mobile-unsafe-dynamic-imports":
    "import() of react-native, expo, @expo, @react-native, react-native-* or @goat/mobile modules in mobile and package code beyond scripts/mobile-lazy-import-allowlist.json; any import, re-export or require of apps/mobile/src/native/lazy/ outside lazyNativeModules.ts, and bridges other than one export * from an expo or @goat/mobile package",
};

export interface MobileLazyImportEntry {
  readonly file: string;
  readonly specifier: string;
  readonly count: number;
  readonly reason: string;
}

/** Reviewed lazy native imports; the list only shrinks (scripts/check-frontend-layers.py --changed). */
export const MOBILE_LAZY_IMPORT_ALLOWLIST_FILE = "scripts/mobile-lazy-import-allowlist.json";
export const MOBILE_LAZY_IMPORTS: readonly MobileLazyImportEntry[] = (
  JSON.parse(
    NodeFS.readFileSync(
      NodePath.join(NodePath.dirname(fileURLToPath(import.meta.url)), "../..", MOBILE_LAZY_IMPORT_ALLOWLIST_FILE),
      "utf8",
    ),
  ) as { entries: MobileLazyImportEntry[] }
).entries;

/** Production app and package source: apps/<app>/src, an app's root index, apps/mobile/modules and packages/<pkg>/src, no tests. */
export function isPerfSafetySource(filePath: string): boolean {
  const file = normalizeRepoPath(filePath);
  return (
    /^(?:apps\/[^/]+\/src\/|apps\/[^/]+\/index\.[cm]?[jt]sx?$|apps\/mobile\/modules\/|packages\/[^/]+\/src\/)/u.test(file) &&
    CODE_FILE_PATTERN.test(file) && !DECLARATION_FILE_PATTERN.test(file) && !isTestCode(file) &&
    !GENERATED_PATTERN.test(file) && !IGNORED_DIRS_PATTERN.test(file)
  );
}

const isMobile = (file: string) => file.startsWith("apps/mobile/");

function unwrap(node: ts.Expression): ts.Expression {
  let current = node;
  while (
    ts.isParenthesizedExpression(current) || ts.isAsExpression(current) || ts.isNonNullExpression(current) ||
    ts.isSatisfiesExpression(current) || ts.isTypeAssertionExpression(current)
  ) {
    current = current.expression;
  }
  return current;
}

/** The identifier a property, element or call chain starts from (s in s.a.b[0].c()), or null. */
function rootName(node: ts.Expression): string | null {
  let current = unwrap(node);
  for (;;) {
    if (ts.isIdentifier(current)) return current.text;
    if (ts.isPropertyAccessExpression(current) || ts.isElementAccessExpression(current) || ts.isCallExpression(current)) {
      current = unwrap(current.expression);
    } else {
      return null;
    }
  }
}

function calleeName(node: ts.CallExpression): string | null {
  const callee = unwrap(node.expression);
  if (ts.isIdentifier(callee)) return callee.text;
  return ts.isPropertyAccessExpression(callee) ? callee.name.text : null;
}

// hot-map-subscriptions ---------------------------------------------------------------------------------------------
const STORE_HOOK = /^use[A-Z]\w*Store$/u;
// Collection names at a camel-case boundary (itemsById, byThreadKey, tabMap, idSet), never tabIndex or zIndex.
const HOT_MEMBER = /^by[A-Z0-9]|By\w*(?:Id|Key|Path|Name)$|[a-z0-9](?:Map|Set|List|Entries|Records)$|^(?:entries|items|groups|records|list|map)$/u;
/** Calls that build a new collection from the state on every store change. */
const DERIVED_METHODS = new Set(["map", "filter", "flatMap", "slice", "concat", "sort", "toSorted", "toReversed", "toSpliced", "reverse", "keys", "values", "entries"]);
const DERIVED_STATICS = new Set(["Object.keys", "Object.values", "Object.entries", "Object.fromEntries", "Array.from", "Array.of"]);
const DERIVED_CONSTRUCTORS = new Set(["Map", "Set", "Array", "Object", "WeakMap"]);

/** Local names a file binds to `exported` by importing it from a module `from` matches (renamed imports included). */
function importedNames(source: ts.SourceFile, from: RegExp, exported: string): Set<string> {
  const names = new Set<string>();
  for (const statement of source.statements) {
    if (!ts.isImportDeclaration(statement) || !ts.isStringLiteral(statement.moduleSpecifier)) continue;
    if (!from.test(statement.moduleSpecifier.text)) continue;
    const bindings = statement.importClause?.namedBindings;
    if (!bindings || !ts.isNamedImports(bindings)) continue;
    for (const element of bindings.elements) {
      if ((element.propertyName ?? element.name).text === exported) names.add(element.name.text);
    }
  }
  return names;
}

/** useShallow imported from zustand, under any local name. */
const useShallowNames = (source: ts.SourceFile) => importedNames(source, /^zustand(?:\/|$)/u, "useShallow");

/** The IME helper module (apps/web/src/ui-state/ime.ts) by any specifier that names it. */
const IME_MODULE = /(?:^|\/)ui-state\/ime(?:\.[cm]?[jt]sx?)?$/u;

/** isImeComposingEvent imported from the IME helper module (under any local name), or its own name inside that module. */
const imeGuardNames = (source: ts.SourceFile) => {
  const names = importedNames(source, IME_MODULE, "isImeComposingEvent");
  if (/(?:^|\/)ui-state\/ime\.ts$/u.test(source.fileName)) names.add("isImeComposingEvent");
  // A module beside it in ui-state/ imports the guard as ./ime (ui-state/imeForm.ts).
  if (/(?:^|\/)ui-state\/[^/]+$/u.test(source.fileName)) {
    for (const name of importedNames(source, /^\.\/ime(?:\.[cm]?[jt]sx?)?$/u, "isImeComposingEvent")) names.add(name);
  }
  return names;
};

function returnedExpressions(fn: ts.ArrowFunction | ts.FunctionExpression): ts.Expression[] {
  if (!ts.isBlock(fn.body)) return [fn.body];
  const out: ts.Expression[] = [];
  const visit = (node: ts.Node): void => {
    if (ts.isFunctionLike(node)) return;
    if (ts.isReturnStatement(node) && node.expression) out.push(node.expression);
    ts.forEachChild(node, visit);
  };
  ts.forEachChild(fn.body, visit);
  return out;
}

function selectedProblem(expression: ts.Expression, param: string): string | null {
  const node = unwrap(expression);
  if (ts.isIdentifier(node)) return node.text === param ? "the identity selector returns the whole store" : null;
  if (ts.isConditionalExpression(node)) return selectedProblem(node.whenTrue, param) ?? selectedProblem(node.whenFalse, param);
  if (ts.isBinaryExpression(node) && [ts.SyntaxKind.QuestionQuestionToken, ts.SyntaxKind.BarBarToken].includes(node.operatorToken.kind)) {
    return selectedProblem(node.left, param) ?? selectedProblem(node.right, param);
  }
  if (ts.isObjectLiteralExpression(node) || ts.isArrayLiteralExpression(node)) return "returns a new object or array on every store change";
  if (ts.isNewExpression(node) && ts.isIdentifier(node.expression) && DERIVED_CONSTRUCTORS.has(node.expression.text)) {
    return `builds a new ${node.expression.text} on every store change`;
  }
  if (ts.isCallExpression(node)) {
    const callee = unwrap(node.expression);
    if (!ts.isPropertyAccessExpression(callee)) return null;
    const owner = ts.isIdentifier(callee.expression) ? callee.expression.text : "";
    if (DERIVED_STATICS.has(`${owner}.${callee.name.text}`) && node.arguments.some((arg) => rootName(arg) === param)) {
      return `derives a new collection with ${owner}.${callee.name.text}()`;
    }
    if (DERIVED_METHODS.has(callee.name.text) && rootName(callee.expression) === param) {
      return `derives a new collection with .${callee.name.text}()`;
    }
    return null;
  }
  if (ts.isPropertyAccessExpression(node) && HOT_MEMBER.test(node.name.text) && rootName(node.expression) === param) {
    return `selects the whole ${node.name.text} collection`;
  }
  return null;
}

/** Why a store hook call subscribes too wide, or null. A selector passed by name or with an equality function is not read. */
function storeSubscriptionProblem(node: ts.CallExpression, shallowNames: ReadonlySet<string>): string | null {
  const hook = unwrap(node.expression);
  if (!ts.isIdentifier(hook) || !STORE_HOOK.test(hook.text) || hook.text === "useSyncExternalStore") return null;
  const [selector, equality] = node.arguments;
  if (selector === undefined) return `${hook.text}() subscribes to the whole store`;
  if (equality !== undefined) return null;
  // useShallow(...) (by any local name) keeps the selection stable; any other wrapper is read through to its selector.
  if (ts.isCallExpression(selector) && shallowNames.has(calleeName(selector) ?? "")) return null;
  const inner = ts.isCallExpression(selector) ? selector.arguments[0] : selector;
  if (!inner || (!ts.isArrowFunction(inner) && !ts.isFunctionExpression(inner))) return null;
  const param = inner.parameters[0]?.name;
  if (!param || !ts.isIdentifier(param)) return null;
  for (const returned of returnedExpressions(inner)) {
    const problem = selectedProblem(returned, param.text);
    if (problem) return `${hook.text}: ${problem}`;
  }
  return null;
}

/** A reviewed false positive of hot-map-subscriptions: a file-local hook named like a store hook that only reads context. */
export interface HotMapContextReader {
  readonly hook: string;
  readonly count: number;
  readonly reason: string;
}

/**
 * Hooks named use*Store that read a store object from React context and subscribe to nothing (their callers subscribe to
 * the field they need). An entry exempts up to `count` calls of `hook` in its own file, and only while that file declares
 * `function <hook>()` as a context read: `return use(X)` / `return useContext(X)`, or exactly
 * `const v = use(X); if (!v) { throw ...; } return v;`. Calls past the count, other hooks and a declaration that does anything
 * else are findings. The list is exact: an entry whose file is gone, whose hook no longer reads context or that allows more
 * calls than the file has is a finding (`hotMapContextReaderStaleFindings`). Never list a hook whose context value changes.
 */
export const HOT_MAP_CONTEXT_READERS: Readonly<Record<string, readonly HotMapContextReader[]>> = {
  "apps/mobile/src/features/threads/existing-thread-settings-route.tsx": [{
    hook: "useExistingThreadSettingsRouteStore",
    count: 2,
    reason: "reads the route store object its provider creates once with useState; the session subscription is the useSyncExternalStore(store.subscribe, store.getSession) beside it, and the presentation hook reads only its stable actions",
  }],
};

/** React's use(X) / useContext(X) (by the names this file imports them under from "react") of a context this file creates. */
function isContextCall(node: ts.Expression | undefined, react: ReactContextNames): boolean {
  if (!node) return false;
  const call = unwrap(node);
  const argument = call && ts.isCallExpression(call) && call.arguments.length === 1 ? unwrap(call.arguments[0] as ts.Expression) : undefined;
  if (!argument || !ts.isIdentifier(argument) || !react.contexts.has(argument.text)) return false;
  const callee = unwrap((call as ts.CallExpression).expression);
  return ts.isIdentifier(callee) && react.hooks.has(callee.text);
}

interface ReactContextNames {
  /** Local names of React's use and useContext. */
  readonly hooks: ReadonlySet<string>;
  /** Top-level consts this file initializes with React's createContext(...). */
  readonly contexts: ReadonlySet<string>;
}

function reactContextNames(source: ts.SourceFile): ReactContextNames {
  const hooks = new Set([...importedNames(source, /^react$/u, "use"), ...importedNames(source, /^react$/u, "useContext")]);
  const create = importedNames(source, /^react$/u, "createContext");
  const contexts = new Set<string>();
  for (const statement of source.statements) {
    if (!ts.isVariableStatement(statement) || !(statement.declarationList.flags & ts.NodeFlags.Const)) continue;
    for (const declaration of statement.declarationList.declarations) {
      const init = declaration.initializer ? unwrap(declaration.initializer) : undefined;
      if (ts.isIdentifier(declaration.name) && init && ts.isCallExpression(init) && ts.isIdentifier(unwrap(init.expression)) && create.has((unwrap(init.expression) as ts.Identifier).text)) {
        contexts.add(declaration.name.text);
      }
    }
  }
  return { hooks, contexts };
}

/** Whether `statement` is if (!v) / if (v == null) / if (v === null) with a lone throw and no else. */
function isMissingContextGuard(statement: ts.Statement, binding: string): boolean {
  if (!ts.isIfStatement(statement) || statement.elseStatement) return false;
  const condition = unwrap(statement.expression);
  const checksBinding =
    (ts.isPrefixUnaryExpression(condition) && condition.operator === ts.SyntaxKind.ExclamationToken && ts.isIdentifier(unwrap(condition.operand)) && (unwrap(condition.operand) as ts.Identifier).text === binding) ||
    (ts.isBinaryExpression(condition) && [ts.SyntaxKind.EqualsEqualsToken, ts.SyntaxKind.EqualsEqualsEqualsToken].includes(condition.operatorToken.kind) &&
      ts.isIdentifier(unwrap(condition.left)) && (unwrap(condition.left) as ts.Identifier).text === binding && unwrap(condition.right).kind === ts.SyntaxKind.NullKeyword);
  const then = statement.thenStatement;
  const body = ts.isBlock(then) ? then.statements : [then];
  return checksBinding && body.length === 1 && ts.isThrowStatement(body[0] as ts.Statement);
}

/** Whether the file declares `function <hook>()` at its top level as a pure context read (see HOT_MAP_CONTEXT_READERS). */
function declaresContextReader(source: ts.SourceFile, hook: string): boolean {
  const declaration = source.statements.find((statement): statement is ts.FunctionDeclaration => ts.isFunctionDeclaration(statement) && statement.name?.text === hook);
  const statements = declaration?.body?.statements;
  if (!statements) return false;
  const react = reactContextNames(source);
  const [first, second, third] = statements;
  if (statements.length === 1) return !!first && ts.isReturnStatement(first) && isContextCall(first.expression, react);
  if (statements.length !== 3 || !first || !second || !third || !ts.isVariableStatement(first)) return false;
  if (!(first.declarationList.flags & ts.NodeFlags.Const) || first.declarationList.declarations.length !== 1) return false;
  const binding = first.declarationList.declarations[0];
  if (!binding || !ts.isIdentifier(binding.name) || !isContextCall(binding.initializer, react)) return false;
  const name = binding.name.text;
  return isMissingContextGuard(second, name) && ts.isReturnStatement(third) && !!third.expression && ts.isIdentifier(unwrap(third.expression)) &&
    (unwrap(third.expression) as ts.Identifier).text === name;
}

/** Calls of `hook` with no arguments (the whole-store shape a context reader is flagged for). */
function bareHookCalls(source: ts.SourceFile, hook: string): number {
  let count = 0;
  const visit = (node: ts.Node): void => {
    if (ts.isCallExpression(node) && node.arguments.length === 0 && ts.isIdentifier(unwrap(node.expression)) && (unwrap(node.expression) as ts.Identifier).text === hook) count++;
    ts.forEachChild(node, visit);
  };
  visit(source);
  return count;
}

/** HOT_MAP_CONTEXT_READERS entries whose file is gone, whose hook no longer reads context or that allow more calls than remain. */
export function hotMapContextReaderStaleFindings(
  readers: Readonly<Record<string, readonly HotMapContextReader[]>>,
  read: (file: string) => string | undefined,
): RatchetFinding[] {
  const findings: RatchetFinding[] = [];
  for (const [file, entries] of Object.entries(readers)) {
    const text = read(file);
    const source = text === undefined ? null : parse(file, text);
    for (const entry of entries) {
      const prefix = `HOT_MAP_CONTEXT_READERS lists ${entry.hook}`;
      if (!source) findings.push({ ratchet: "hot-map-subscriptions", file, line: 1, detail: `${prefix}, the file is gone: remove the entry` });
      else if (!declaresContextReader(source, entry.hook)) findings.push({ ratchet: "hot-map-subscriptions", file, line: 1, detail: `${prefix}, which no longer reads context: remove the entry` });
      else {
        const calls = bareHookCalls(source, entry.hook);
        if (calls < entry.count) findings.push({ ratchet: "hot-map-subscriptions", file, line: 1, detail: `${prefix} and allows ${entry.count} calls of ${entry.hook}, the file has ${calls}: lower or remove the entry` });
      }
    }
  }
  return findings;
}

// loop-string-concat ------------------------------------------------------------------------------------------------
/** Array methods whose callback runs once per element, like a loop body. */
const ITERATION_METHODS = new Set(["forEach", "map", "flatMap", "reduce", "reduceRight", "filter", "some", "every", "find", "findIndex", "findLast", "findLastIndex"]);
const STRING_METHODS = new Set(["join", "toString", "toLowerCase", "toUpperCase", "trim", "trimStart", "trimEnd", "repeat", "padStart", "padEnd", "replace", "replaceAll", "normalize"]);

function isStringExpression(expression: ts.Expression | undefined): boolean {
  if (!expression) return false;
  const node = unwrap(expression);
  if (ts.isStringLiteral(node) || ts.isNoSubstitutionTemplateLiteral(node) || ts.isTemplateExpression(node)) return true;
  if (ts.isBinaryExpression(node) && node.operatorToken.kind === ts.SyntaxKind.PlusToken) {
    return isStringExpression(node.left) || isStringExpression(node.right);
  }
  if (ts.isCallExpression(node)) {
    const name = calleeName(node);
    return (ts.isIdentifier(unwrap(node.expression)) && name === "String") || (ts.isPropertyAccessExpression(unwrap(node.expression)) && STRING_METHODS.has(name ?? ""));
  }
  return false;
}

function isStringDeclaration(type: ts.TypeNode | undefined, initializer: ts.Expression | undefined): boolean {
  if (type && (type.kind === ts.SyntaxKind.StringKeyword || (ts.isLiteralTypeNode(type) && ts.isStringLiteral(type.literal)))) return true;
  return isStringExpression(initializer);
}

function isLoop(node: ts.Node): boolean {
  return ts.isForStatement(node) || ts.isForInStatement(node) || ts.isForOfStatement(node) || ts.isWhileStatement(node) || ts.isDoStatement(node);
}

function isIterationCallback(node: ts.Node): boolean {
  const call = node.parent;
  if (!call || !ts.isCallExpression(call) || !call.arguments.includes(node as ts.Expression)) return false;
  const callee = unwrap(call.expression);
  return ts.isPropertyAccessExpression(callee) && ITERATION_METHODS.has(callee.name.text);
}

const opensScope = (node: ts.Node) =>
  ts.isSourceFile(node) || ts.isBlock(node) || ts.isFunctionLike(node) || ts.isForStatement(node) || ts.isForInStatement(node) ||
  ts.isForOfStatement(node) || ts.isCaseBlock(node) || ts.isCatchClause(node) || ts.isModuleBlock(node);

function loopStringConcatFindings(file: string, source: ts.SourceFile, lineOf: (node: ts.Node) => number): RatchetFinding[] {
  const findings: RatchetFinding[] = [];
  const scopes: Array<Map<string, boolean>> = [];
  const lookup = (name: string): boolean | undefined => {
    for (let index = scopes.length - 1; index >= 0; index--) {
      const known = scopes[index]?.get(name);
      if (known !== undefined) return known;
    }
    return undefined;
  };
  const declare = (name: ts.BindingName, isString: boolean): void => {
    if (ts.isIdentifier(name)) {
      scopes[scopes.length - 1]?.set(name.text, isString);
      return;
    }
    for (const element of name.elements) if (!ts.isOmittedExpression(element)) declare(element.name, false);
  };
  const report = (node: ts.Node, target: ts.Expression): void => {
    findings.push({ ratchet: "loop-string-concat", file, line: lineOf(node), detail: `${target.getText(source)} built by concatenation in a loop: collect parts and join once` });
  };
  const visit = (node: ts.Node, loopDepth: number): void => {
    const scoped = opensScope(node);
    if (scoped) scopes.push(new Map());
    if (ts.isVariableDeclaration(node) || ts.isParameter(node)) declare(node.name, isStringDeclaration(node.type, node.initializer));
    else if (loopDepth > 0 && ts.isBinaryExpression(node)) {
      const target = unwrap(node.left);
      const stringTarget = ts.isIdentifier(target) && lookup(target.text) === true;
      if (node.operatorToken.kind === ts.SyntaxKind.PlusEqualsToken && (stringTarget || isStringExpression(node.right))) report(node, target);
      else if (node.operatorToken.kind === ts.SyntaxKind.EqualsToken) {
        const right = unwrap(node.right);
        const text = target.getText(source);
        const appended =
          (ts.isBinaryExpression(right) && right.operatorToken.kind === ts.SyntaxKind.PlusToken && unwrap(right.left).getText(source) === text && (stringTarget || isStringExpression(right.right))) ||
          (ts.isCallExpression(right) && calleeName(right) === "concat" && ts.isPropertyAccessExpression(unwrap(right.expression)) && rootName(right.expression) !== null && (unwrap(right.expression) as ts.PropertyAccessExpression).expression.getText(source) === text && stringTarget);
        if (appended) report(node, target);
      }
    }
    const childDepth = isLoop(node) ? loopDepth + 1 : ts.isFunctionLike(node) ? (isIterationCallback(node) ? 1 : 0) : loopDepth;
    ts.forEachChild(node, (child) => visit(child, childDepth));
    if (scoped) scopes.pop();
  };
  visit(source, 0);
  return findings;
}

// ime-enter-guard-missing -------------------------------------------------------------------------------------------
const ENTER_KEYS = new Set(["Enter", "NumpadEnter"]);
const EQUALITY = new Set([ts.SyntaxKind.EqualsEqualsEqualsToken, ts.SyntaxKind.EqualsEqualsToken, ts.SyntaxKind.ExclamationEqualsEqualsToken, ts.SyntaxKind.ExclamationEqualsToken]);
/** The event a key read belongs to: the root of e.key / e.nativeEvent.code, or "*" for a bare key/code binding. */
const ANY_EVENT = "*";

function keyReadEvent(expression: ts.Expression, names: ReadonlySet<string>): string | null {
  const node = unwrap(expression);
  if (ts.isIdentifier(node)) return names.has(node.text) ? ANY_EVENT : null;
  if (ts.isPropertyAccessExpression(node) && names.has(node.name.text)) return rootName(node.expression) ?? ANY_EVENT;
  return null;
}

const KEY_NAMES = new Set(["key", "code"]);
const KEY_CODE_NAMES = new Set(["keyCode", "which"]);

function enterCheckEvent(node: ts.Node): string | null {
  if (ts.isBinaryExpression(node) && EQUALITY.has(node.operatorToken.kind)) {
    for (const [read, value] of [[node.left, node.right], [node.right, node.left]] as const) {
      const literal = unwrap(value);
      if (ts.isStringLiteralLike(literal) && ENTER_KEYS.has(literal.text)) {
        const event = keyReadEvent(read, KEY_NAMES);
        if (event) return event;
      }
      if (ts.isNumericLiteral(literal) && literal.text === "13") {
        const event = keyReadEvent(read, KEY_CODE_NAMES);
        if (event) return event;
      }
    }
  }
  if (ts.isCaseClause(node) && ts.isStringLiteralLike(node.expression) && ENTER_KEYS.has(node.expression.text)) {
    const switchStatement = node.parent.parent;
    if (ts.isSwitchStatement(switchStatement)) return keyReadEvent(switchStatement.expression, KEY_NAMES);
  }
  return null;
}

/** The event an IME composition guard checks, or null: isImeComposingEvent(e), e.isComposing, e.keyCode === 229. */
function imeGuardEvent(node: ts.Node, guardNames: ReadonlySet<string>): string | null {
  if (ts.isCallExpression(node) && ts.isIdentifier(unwrap(node.expression)) && guardNames.has(calleeName(node) ?? "")) {
    const arg = node.arguments[0];
    return arg ? (rootName(arg) ?? ANY_EVENT) : ANY_EVENT;
  }
  if (ts.isPropertyAccessExpression(node) && node.name.text === "isComposing") return rootName(node.expression) ?? ANY_EVENT;
  // ({ key, isComposing }) => ...: the event's own flag, destructured in the handler's parameter.
  if (ts.isBindingElement(node) && (node.propertyName ?? node.name).getText() === "isComposing" && ts.isParameter(node.parent.parent)) return ANY_EVENT;
  if (ts.isBinaryExpression(node) && EQUALITY.has(node.operatorToken.kind)) {
    for (const [read, value] of [[node.left, node.right], [node.right, node.left]] as const) {
      const literal = unwrap(value);
      if (ts.isNumericLiteral(literal) && literal.text === "229") {
        const event = keyReadEvent(read, KEY_CODE_NAMES);
        if (event) return event;
      }
    }
  }
  return null;
}

const isFunctionWithBody = (node: ts.Node): boolean =>
  ts.isFunctionDeclaration(node) || ts.isFunctionExpression(node) || ts.isArrowFunction(node) || ts.isMethodDeclaration(node) ||
  ts.isGetAccessorDeclaration(node) || ts.isSetAccessorDeclaration(node) || ts.isConstructorDeclaration(node);

function imeEnterFindings(file: string, source: ts.SourceFile, lineOf: (node: ts.Node) => number): RatchetFinding[] {
  interface Frame { readonly guards: Set<string>; readonly pending: Array<{ readonly event: string; readonly finding: RatchetFinding }> }
  const findings: RatchetFinding[] = [];
  const frames: Frame[] = [{ guards: new Set(), pending: [] }];
  const guardNames = imeGuardNames(source);
  const guarded = (guards: ReadonlySet<string>, event: string) =>
    guards.has(event) || guards.has(ANY_EVENT) || (event === ANY_EVENT && guards.size > 0);
  const settle = (frame: Frame) => {
    for (const { event, finding } of frame.pending) if (!guarded(frame.guards, event)) findings.push(finding);
  };
  const visit = (node: ts.Node): void => {
    const fn = isFunctionWithBody(node);
    if (fn) frames.push({ guards: new Set(), pending: [] });
    const frame = frames[frames.length - 1] as Frame;
    const guard = imeGuardEvent(node, guardNames);
    if (guard) frame.guards.add(guard);
    const event = enterCheckEvent(node);
    // A guard in an enclosing function counts only when it came first (an early return before the inner handler).
    if (event && !frames.slice(0, -1).some((outer) => guarded(outer.guards, event))) {
      frame.pending.push({ event, finding: { ratchet: "ime-enter-guard-missing", file, line: lineOf(node), detail: "Enter check without an IME composition guard (isImeComposingEvent)" } });
    }
    ts.forEachChild(node, visit);
    if (fn) settle(frames.pop() as Frame);
  };
  visit(source);
  settle(frames[0] as Frame);
  return findings.sort((a, b) => a.line - b.line);
}

// form-ime-submit-guard-missing ------------------------------------------------------------------------------------
const IME_FORM_MODULE = /(?:^|\/)ui-state\/imeForm(?:\.[cm]?[jt]sx?)?$/u;

/**
 * <form onSubmit> elements without the IME form props spread on them, or whose spread a later key, composition, blur or
 * pointer handler overrides. An onKeyDown that checks isImeComposingEvent is not enough: Chrome on macOS sends the
 * Korean commit Enter again as a plain keydown after compositionend (ui-state/imeForm.ts).
 */
function formImeFindings(file: string, source: ts.SourceFile, lineOf: (node: ts.Node) => number): RatchetFinding[] {
  const makers = importedNames(source, IME_FORM_MODULE, "useImeSafeFormProps");
  for (const name of importedNames(source, IME_FORM_MODULE, "createImeSafeFormProps")) makers.add(name);
  const isMaker = (node: ts.Expression) => {
    const call = unwrap(node);
    return ts.isCallExpression(call) && makers.has(calleeName(call) ?? "");
  };
  const holders = new Set<string>();
  const collect = (node: ts.Node): void => {
    if (ts.isVariableDeclaration(node) && ts.isIdentifier(node.name) && node.initializer && isMaker(node.initializer)) holders.add(node.name.text);
    ts.forEachChild(node, collect);
  };
  collect(source);
  const overrides = new Set(["onKeyDown", "onKeyUp", "onCompositionEnd", "onBlur", "onPointerDown"].flatMap((name) => [name, name + "Capture"]));
  const findings: RatchetFinding[] = [];
  const visit = (node: ts.Node): void => {
    if ((ts.isJsxOpeningElement(node) || ts.isJsxSelfClosingElement(node)) && ts.isIdentifier(node.tagName) && node.tagName.text === "form") {
      const attributes = node.attributes.properties;
      const named = (attribute: ts.JsxAttributeLike, name: string) => ts.isJsxAttribute(attribute) && attribute.name.getText(source) === name;
      const spreadAt = attributes.findLastIndex((attribute) => {
        if (!ts.isJsxSpreadAttribute(attribute)) return false;
        const spread = unwrap(attribute.expression);
        return isMaker(spread) || (ts.isIdentifier(spread) && holders.has(spread.text));
      });
      const guarded = spreadAt >= 0 && !attributes.slice(spreadAt + 1).some((attribute) => ts.isJsxAttribute(attribute) && overrides.has(attribute.name.getText(source)));
      if (attributes.some((attribute) => named(attribute, "onSubmit")) && !guarded) {
        findings.push({ ratchet: "form-ime-submit-guard-missing", file, line: lineOf(node), detail: "<form onSubmit> without useImeSafeFormProps: an IME Enter submits it" });
      }
    }
    ts.forEachChild(node, visit);
  };
  visit(source);
  return findings;
}

// mobile-unsafe-dynamic-imports -------------------------------------------------------------------------------------
const NATIVE_SPECIFIER = /^(?:react-native(?:$|[/-])|expo(?:$|[/-])|@expo(?:$|\/)|@react-native(?:$|[/-])|@goat\/mobile(?:$|[/-]))/u;
/** The one module that may load the bridges, and the bridges: each is one `export * from` an expo or app package. */
export const LAZY_NATIVE_LOADER = "apps/mobile/src/native/lazyNativeModules.ts";
export const LAZY_NATIVE_BRIDGES = "apps/mobile/src/native/lazy/";
/**
 * What a bridge may re-export: Expo and app packages, ESM builds with plain exports. Metro compiles `export *` into a
 * read of every export, so a CommonJS package with getters (react-native's PushNotificationIOS) would throw in Release.
 */
const BRIDGEABLE_SPECIFIER = /^(?:expo(?:$|[/-])|@expo\/|@goat\/mobile(?:$|[/-]))/u;

/** The native module an import() loads (a template literal's leading text for import(`expo-${x}`)), or null. */
function nativeImportSpecifier(node: ts.Node): string | null {
  if (!ts.isCallExpression(node) || node.expression.kind !== ts.SyntaxKind.ImportKeyword) return null;
  const arg = node.arguments[0];
  const text = !arg ? null : ts.isStringLiteralLike(arg) ? arg.text : ts.isTemplateExpression(arg) ? arg.head.text : null;
  return text !== null && NATIVE_SPECIFIER.test(text) ? text : null;
}

function nativeImports(source: ts.SourceFile): ts.CallExpression[] {
  const out: ts.CallExpression[] = [];
  const visit = (node: ts.Node): void => {
    if (nativeImportSpecifier(node) !== null) out.push(node as ts.CallExpression);
    ts.forEachChild(node, visit);
  };
  visit(source);
  return out;
}

/** The fixed leading text of a module specifier: a literal, a template's head or the left end of a + chain. */
function specifierHead(arg: ts.Expression | undefined): { readonly text: string; readonly computed: boolean } | null {
  if (!arg) return null;
  if (ts.isStringLiteralLike(arg)) return { text: arg.text, computed: false };
  if (ts.isTemplateExpression(arg)) return { text: arg.head.text, computed: true };
  if (ts.isParenthesizedExpression(arg)) return specifierHead(arg.expression);
  if (ts.isBinaryExpression(arg) && arg.operatorToken.kind === ts.SyntaxKind.PlusToken) {
    const left = specifierHead(arg.left);
    return left && { text: left.text, computed: true };
  }
  return null;
}

/** True when the specifier, relative to `file`, lands in the bridge folder or, being computed, could. */
function reachesLazyBridges(file: string, head: { readonly text: string; readonly computed: boolean }): boolean {
  if (!head.text.startsWith(".")) return false;
  const target = NodePath.posix.normalize(NodePath.posix.join(NodePath.posix.dirname(file), head.text));
  const dir = target.endsWith("/") ? target : `${target}/`;
  return dir.startsWith(LAZY_NATIVE_BRIDGES) || (head.computed && LAZY_NATIVE_BRIDGES.startsWith(target));
}

/** Value imports, re-exports, require() and import() in `file` that reach a bridge (each would load a native module). */
function lazyBridgeReaches(file: string, node: ts.Node): string | null {
  let head: ReturnType<typeof specifierHead> = null;
  if (ts.isCallExpression(node) && node.expression.kind === ts.SyntaxKind.ImportKeyword) head = specifierHead(node.arguments[0]);
  else if (ts.isCallExpression(node) && ts.isIdentifier(node.expression) && node.expression.text === "require") head = specifierHead(node.arguments[0]);
  else if (ts.isImportDeclaration(node) && !node.importClause?.isTypeOnly) head = specifierHead(node.moduleSpecifier);
  else if (ts.isExportDeclaration(node) && !node.isTypeOnly && node.moduleSpecifier) head = specifierHead(node.moduleSpecifier);
  return head !== null && reachesLazyBridges(file, head) ? head.text : null;
}

/** Statements of a bridge past its one `export * from "<expo or app package>"`. */
function bridgeStrayStatements(source: ts.SourceFile): ts.Statement[] {
  return source.statements.filter(
    (statement, index) =>
      index > 0 ||
      !(
        ts.isExportDeclaration(statement) &&
        !statement.isTypeOnly &&
        statement.exportClause === undefined &&
        statement.moduleSpecifier !== undefined &&
        ts.isStringLiteral(statement.moduleSpecifier) &&
        BRIDGEABLE_SPECIFIER.test(statement.moduleSpecifier.text)
      ),
  );
}

function parse(file: string, text: string): ts.SourceFile {
  return ts.createSourceFile(file, text, ts.ScriptTarget.Latest, true, scriptKindFor(file));
}

/** Allowlist entries that allow more lazy imports than their file still has (or whose file is gone). */
export function mobileLazyImportStaleFindings(
  entries: readonly MobileLazyImportEntry[],
  read: (file: string) => string | undefined,
): RatchetFinding[] {
  const findings: RatchetFinding[] = [];
  for (const entry of entries) {
    const text = read(entry.file);
    const found = text === undefined ? 0 : nativeImports(parse(entry.file, text)).filter((node) => nativeImportSpecifier(node) === entry.specifier).length;
    if (found < entry.count) {
      const now = text === undefined ? "the file is gone" : `the file has ${found}`;
      findings.push({ ratchet: "mobile-unsafe-dynamic-imports", file: entry.file, line: 1, detail: `${MOBILE_LAZY_IMPORT_ALLOWLIST_FILE} allows ${entry.count} import("${entry.specifier}"), ${now}: lower or remove the entry` });
    }
  }
  return findings;
}

// One parse per file, only when a cheap text test says a rule could apply.
export function perfSafetyFindings(
  filePath: string,
  text: string,
  lazyImports: readonly MobileLazyImportEntry[] = MOBILE_LAZY_IMPORTS,
  contextReaders: Readonly<Record<string, readonly HotMapContextReader[]>> = HOT_MAP_CONTEXT_READERS,
): RatchetFinding[] {
  const file = normalizeRepoPath(filePath);
  if (!isPerfSafetySource(file)) return [];
  const wantStores = /\buse[A-Z]\w*Store\s*\(/u.test(text);
  const wantConcat = text.includes("+=") || /\b([A-Za-z_$][\w$]*)\s*=\s*\1\s*(?:\+|\.concat\()/u.test(text);
  const wantEnter = !isMobile(file) && (/Enter["'`]/u.test(text) || /\b(?:keyCode|which)\b/u.test(text));
  const wantForms = !isMobile(file) && /<form\b/u.test(text);
  const isBridge = file.startsWith(LAZY_NATIVE_BRIDGES);
  const wantNative =
    isBridge || ((isMobile(file) || file.startsWith("packages/")) && (/\bimport\s*\(/u.test(text) || (isMobile(file) && text.includes("lazy"))));
  if (!wantStores && !wantConcat && !wantEnter && !wantForms && !wantNative) return [];
  const source = parse(file, text);
  const lineOf = (node: ts.Node) => source.getLineAndCharacterOfPosition(node.getStart(source)).line + 1;
  const findings: RatchetFinding[] = [];
  if (wantStores) {
    const shallowNames = useShallowNames(source);
    // Reviewed context readers (HOT_MAP_CONTEXT_READERS): calls left to exempt, per hook, only while the hook reads context.
    const exemptLeft = new Map((contextReaders[file] ?? []).filter((entry) => declaresContextReader(source, entry.hook)).map((entry) => [entry.hook, entry.count]));
    const visit = (node: ts.Node): void => {
      if (ts.isCallExpression(node)) {
        const problem = storeSubscriptionProblem(node, shallowNames);
        const hook = ts.isIdentifier(unwrap(node.expression)) ? (unwrap(node.expression) as ts.Identifier).text : "";
        const left = node.arguments.length === 0 ? (exemptLeft.get(hook) ?? 0) : 0;
        if (problem && left > 0) exemptLeft.set(hook, left - 1);
        else if (problem) findings.push({ ratchet: "hot-map-subscriptions", file, line: lineOf(node), detail: problem });
      }
      ts.forEachChild(node, visit);
    };
    visit(source);
  }
  if (wantConcat) findings.push(...loopStringConcatFindings(file, source, lineOf));
  if (wantEnter) findings.push(...imeEnterFindings(file, source, lineOf));
  if (wantForms) findings.push(...formImeFindings(file, source, lineOf));
  if (wantNative) {
    const remaining = new Map(lazyImports.filter((entry) => entry.file === file).map((entry) => [entry.specifier, entry.count]));
    for (const node of nativeImports(source)) {
      const specifier = nativeImportSpecifier(node) ?? "";
      const left = remaining.get(specifier) ?? 0;
      if (left > 0) {
        remaining.set(specifier, left - 1);
        continue;
      }
      findings.push({ ratchet: "mobile-unsafe-dynamic-imports", file, line: lineOf(node), detail: `import("${specifier}")` });
    }
    if (file !== LAZY_NATIVE_LOADER) {
      const visit = (node: ts.Node): void => {
        const bridge = lazyBridgeReaches(file, node);
        if (bridge !== null) findings.push({ ratchet: "mobile-unsafe-dynamic-imports", file, line: lineOf(node), detail: `"${bridge}" loads a native bridge outside ${LAZY_NATIVE_LOADER}` });
        ts.forEachChild(node, visit);
      };
      visit(source);
    }
    if (isBridge) {
      for (const statement of bridgeStrayStatements(source)) {
        findings.push({ ratchet: "mobile-unsafe-dynamic-imports", file, line: lineOf(statement), detail: "a native bridge holds one export * from an expo or @goat/mobile package" });
      }
    }
  }
  return findings;
}


/**
 * The lifted v1 package files sit outside the code budget (scripts/lifted-v1-package-files.json), not outside these
 * scanners: client-runtime runs on Hermes too. Every listed file not already scanned is read here.
 */
export function liftedPerfSafetyFindings(
  listed: Iterable<string>,
  scanned: ReadonlySet<string>,
  read: (file: string) => string | undefined,
): RatchetFinding[] {
  const findings: RatchetFinding[] = [];
  for (const file of listed) {
    if (scanned.has(file)) continue;
    const text = read(file);
    if (text !== undefined) findings.push(...perfSafetyFindings(file, text));
  }
  return findings;
}

export function measureLiftedPerfSafety(repoRoot: string, scanned: readonly string[]): RatchetFinding[] {
  return liftedPerfSafetyFindings(LIFTED_V1_PACKAGE_FILES, new Set(scanned), (file) => {
    const full = NodePath.join(repoRoot, file);
    return NodeFS.existsSync(full) ? NodeFS.readFileSync(full, "utf8") : undefined;
  });
}
