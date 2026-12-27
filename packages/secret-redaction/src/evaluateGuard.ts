// Pre-execution fail-closed guard for browser evaluate() expressions (BD-216 / B3 / B4).
// Linear-time O(N) JS tokenizer + balanced-delimiter matcher (zero ReDoS) that prevents JS
// expressions from reading or modifying cookies, Web Storage, IndexedDB, Cache Storage,
// navigator.credentials, or performance resource entries, including comment-splitting,
// unicode/hex escapes, string concatenation, folded and dynamic template `${...}`
// interpolations, reflection, prototype lookup, and destructuring.

import {
  buildSensitiveTargetPrefix,
  classifyHostExpr,
  collectSensitiveAliases,
  endsValue,
  classifyExprAt,
  findMatchingBracketEnd,
  findMatchingDelimEnd,
  findMatchingParenEnd,
  GET_PROTOTYPE_OF_METHODS,
  isDot,
  isIdent,
  isSpread,
  isTypeTested,
  isStr,
  matchMethodAfter,
  matchSimpleMemberName,
  skipOptDot,
  sliceMentionsSensitiveTarget,
  splitTopLevelArgs,
  walkHostChain,
  type AliasRules,
  type HostKind,
  type SensitiveAliases,
} from "./evaluateGuardAliases.ts";
import { callsConstructor, callsFunction, definesEvalMethod, reachesGuardedSink, takesOnlyArithmetic } from "./evaluateGuardSinks.ts";
import { constBracketKey, readsHostWholesale, usesBlockedApi } from "./evaluateGuardHostAccess.ts";
import { tokenizeJsForCookieGuard, type EvalTok } from "./evaluateGuardTokenizer.ts";

export type EvaluateGuardVerdict =
  | { readonly blocked: true; readonly reason: string }
  | { readonly blocked: false };

const COOKIE_BLOCK_REASON =
  "evaluate cannot read or modify browser cookies, storage, or credential APIs (document.cookie / cookieStore / localStorage / sessionStorage).";

const SINK_BLOCK_REASON =
  "evaluate cannot open connections (fetch / XMLHttpRequest / WebSocket: use tab.fetch(url) to read one), start workers or peer connections, list a window's or document's properties (Object.entries / values / getOwnPropertyNames, Reflect.ownKeys, spread), use Proxy or Object.create with a prototype, create script elements or elements with a computed tag name, or set HTML that runs or decodes script.";

const BLOCKED_GLOBALS: ReadonlySet<string> = new Set([
  "cookieStore",
  "localStorage",
  "sessionStorage",
  "indexedDB",
  "caches",
]);
const BLOCKED_GLOBAL_PROPS: ReadonlySet<string> = new Set([
  "cookieStore",
  "localStorage",
  "sessionStorage",
  "indexedDB",
  "caches",
]);
const BLOCKED_PERF_METHODS: ReadonlySet<string> = new Set([
  "getEntries",
  "getEntriesByType",
  "getEntriesByName",
]);
const CREDENTIALS_SET: ReadonlySet<string> = new Set(["credentials"]);
const BLOCKED_REFLECT_PROPS: ReadonlySet<string> = new Set([
  "cookie",
  "cookieStore",
  "localStorage",
  "sessionStorage",
  "indexedDB",
  "caches",
  "credentials",
  "getEntries",
  "getEntriesByType",
  "getEntriesByName",
  "fetch",
  "XMLHttpRequest",
  "sendBeacon",
  "WebSocket",
  "EventSource",
  "Proxy",
  "Worker",
  "SharedWorker",
  "serviceWorker",
  "RTCPeerConnection",
  "webkitRTCPeerConnection",
  "WebTransport",
  "createElement",
  "createElementNS",
]);
const REFLECT_METHODS: ReadonlySet<string> = new Set(["get", "set", "getOwnPropertyDescriptor"]);
const GET_OWN_PROP_DESC_METHODS: ReadonlySet<string> = new Set(["getOwnPropertyDescriptor"]);
const GET_OWN_PROP_DESCS_METHODS: ReadonlySet<string> = new Set(["getOwnPropertyDescriptors"]);
/** Code-running globals reached by name through a member or a constant key (`window['ev'+'al']`). */
const CODE_SINK_KEYS: ReadonlySet<string> = new Set(["eval", "Function", "setTimeout", "setInterval", "execScript"]);
/** Globals that run text or hide a host, refused when a pattern takes them off a window (`const { eval: e } = window`). */
const HIDDEN_GLOBALS: ReadonlySet<string> = new Set(["eval", "Function", "Proxy"]);
/** String literals are read as code this many levels deep (`eval("eval('document.cookie')")`), every string whatever it holds. */
const MAX_STRING_DEPTH = 2;
/** How many levels of regular-expression bodies are read as code (a body's own regular expressions are the second); deeper is refused. */
const MAX_REGEX_DEPTH = 2;

/** Prefix counts of string tokens in targets, so range checks cost O(1) however deeply calls nest. */
function buildStrPrefix(tokens: ReadonlyArray<EvalTok>, targets: ReadonlySet<string>): Int32Array {
  const prefix = new Int32Array(tokens.length + 1);
  for (let i = 0; i < tokens.length; i += 1) {
    const tok = tokens[i];
    prefix[i + 1] = (prefix[i] as number) + (tok?.kind === "str" && targets.has(tok.value) ? 1 : 0);
  }
  return prefix;
}

function sliceContainsAnyStr(prefix: Int32Array, start: number, end: number): boolean {
  const hi = Math.min(end, prefix.length - 1);
  return hi > start && (prefix[hi] as number) - (prefix[start] as number) > 0;
}

function isSafeConstStringSlice(
  tokens: ReadonlyArray<EvalTok>,
  start: number,
  end: number,
  blocked: ReadonlySet<string>,
): boolean {
  if (end !== start + 1) return false;
  const tok = tokens[start];
  return tok?.kind === "str" && !blocked.has(tok.value);
}

/** Matches `.cookie`, `['cookie']`, or any non-constant dynamic bracket indexing (`document[expr]`). */
function matchesDocumentSensitiveMemberAccess(tokens: ReadonlyArray<EvalTok>, pos: number): boolean {
  if (isDot(tokens[pos]) && isIdent(tokens[pos + 1], "cookie")) return true;
  const p = skipOptDot(tokens, pos);
  if (tokens[p]?.kind !== "lBracket") return false;
  const end = findMatchingBracketEnd(tokens, p);
  if (end === -1) return true;
  const inner = tokens[p + 1];
  // A single safe constant string literal (e.g. document['title']) is allowed; everything else fails closed.
  if (end === p + 3 && inner?.kind === "str" && inner.value !== "cookie") {
    return false;
  }
  return true;
}

/**
 * Matches `.name`, `['name']`, or (when `blockDynamic` is true) ANY non-constant dynamic bracket
 * access such as `window[k]` or `navigator[key]`. Numeric literal indices (`window[0]`) are allowed
 * only when `allowNumericIndex` is true.
 */
function matchesMemberInSet(
  tokens: ReadonlyArray<EvalTok>,
  pos: number,
  names: ReadonlySet<string>,
  blockDynamic: boolean,
  allowNumericIndex = false,
): boolean {
  if (isDot(tokens[pos])) {
    const m = tokens[pos + 1];
    if (m?.kind === "ident" && names.has(m.value)) return true;
    // `x?.[key]` is judged as `x[key]`.
    if (m?.kind !== "lBracket") return false;
  }
  const p = skipOptDot(tokens, pos);
  if (tokens[p]?.kind !== "lBracket") return false;
  const end = findMatchingBracketEnd(tokens, p);
  if (end === -1) return blockDynamic;
  const inner = tokens[p + 1];
  if (end === p + 3 && inner?.kind === "str") {
    return names.has(inner.value);
  }
  if (allowNumericIndex && end === p + 3 && inner?.kind === "num") {
    return false;
  }
  return blockDynamic;
}

function matchesGlobalSensitiveChain(tokens: ReadonlyArray<EvalTok>, pos: number): boolean {
  if (matchesMemberInSet(tokens, pos, BLOCKED_GLOBAL_PROPS, true, true)) return true;
  const m = matchSimpleMemberName(tokens, pos);
  if (!m) return false;
  if (m.name === "document" && matchesDocumentSensitiveMemberAccess(tokens, m.next)) return true;
  if (m.name === "navigator" && matchesMemberInSet(tokens, m.next, CREDENTIALS_SET, true)) return true;
  if (m.name === "performance" && matchesMemberInSet(tokens, m.next, BLOCKED_PERF_METHODS, true)) return true;
  return false;
}

function isSensitiveHostMemberBlocked(tokens: ReadonlyArray<EvalTok>, pos: number, kind: HostKind): boolean {
  if (kind === "doc") return matchesDocumentSensitiveMemberAccess(tokens, pos);
  if (kind === "global") return matchesGlobalSensitiveChain(tokens, pos);
  if (kind === "nav") return matchesMemberInSet(tokens, pos, CREDENTIALS_SET, true);
  return matchesMemberInSet(tokens, pos, BLOCKED_PERF_METHODS, true);
}

/**
 * Checks whether a JS expression passed to browser `evaluate()` attempts to access or modify
 * browser cookies, Web Storage, IndexedDB, Cache Storage, credentials, or performance entries.
 * Runs fail-closed before execution.
 */
export function checkBlockedEvaluateExpression(expression: string): EvaluateGuardVerdict {
  if (typeof expression !== "string") {
    return { blocked: false };
  }
  return verdictAtDepth(expression, 0, 0, true);
}

/** Stores read through a member or a constant key on any value the analysis cannot prove is a plain local object. */
const STORE_MEMBERS: ReadonlySet<string> = new Set([
  "cookie",
  "cookieStore",
  "localStorage",
  "sessionStorage",
  "indexedDB",
  "caches",
]);
/** Timers that run a string as code when they are given one. */
const TEXT_TIMERS: ReadonlySet<string> = new Set(["setTimeout", "setInterval", "execScript"]);

function identAt(tokens: ReadonlyArray<EvalTok>, pos: number): string | null {
  const tok = tokens[pos];
  return tok?.kind === "ident" ? tok.value : null;
}

/**
 * Whether the object literal opening at `open` holds data only: keys, strings, numbers, true, false, null, undefined
 * and nested arrays or objects of those (no spread, no value that could be a window). Mirrors cookie_guard.rs.
 */
function isDataLiteral(tokens: ReadonlyArray<EvalTok>, open: number): boolean {
  const end = findMatchingDelimEnd(tokens, open, "lBrace", "rBrace");
  if (end === -1) return false;
  for (let p = open + 1; p < end - 1; p += 1) {
    const tok = tokens[p] as EvalTok;
    if (tok.kind === "ident") {
      if (tokens[p + 1]?.kind !== "colon" && !["true", "false", "null", "undefined"].includes(tok.value)) return false;
    } else if (!["str", "num", "colon", "comma", "lBracket", "rBracket", "lBrace", "rBrace"].includes(tok.kind)) {
      return false;
    }
  }
  return true;
}

/**
 * Identifiers bound once by `const NAME = {...}` to a data-only literal and never re-bound, assigned, passed,
 * destructured or taken as a parameter: plain local objects, whose `cfg.localStorage` field reads nothing (R1 P2-1).
 * An expression that touches a prototype (`__proto__`, `setPrototypeOf`) has none. Mirrors cookie_guard.rs.
 */
function plainConstObjects(tokens: ReadonlyArray<EvalTok>): ReadonlySet<string> {
  const touchesPrototype = tokens.some(
    (tok) => (tok.kind === "ident" || tok.kind === "str") && (tok.value === "__proto__" || tok.value === "setPrototypeOf"),
  );
  if (touchesPrototype) return new Set();
  const declared = new Map<string, number>();
  const tainted = new Set<string>();
  for (let i = 0; i < tokens.length; i += 1) {
    const name = identAt(tokens, i);
    if (name === null) continue;
    const prev = tokens[i - 1];
    if (isDot(prev)) continue;
    const prevWord = identAt(tokens, i - 1);
    if (prevWord === "const" && tokens[i + 1]?.kind === "eq" && tokens[i + 2]?.kind === "lBrace" && isDataLiteral(tokens, i + 2)) {
      declared.set(name, (declared.get(name) ?? 0) + 1);
      continue;
    }
    const next = tokens[i + 1]?.kind;
    const rebinds =
      prev?.kind === "lParen" ||
      prev?.kind === "comma" ||
      prev?.kind === "lBracket" ||
      prev?.kind === "lBrace" ||
      (prevWord !== null && ["let", "var", "const", "function", "class", "catch", "of", "in"].includes(prevWord)) ||
      next === "eq" ||
      next === "arrow" ||
      next === "colon";
    if (rebinds) tainted.add(name);
  }
  return new Set([...declared].filter(([name, count]) => count === 1 && !tainted.has(name)).map(([name]) => name));
}

/** Whether a function literal starts at `s`: `function`, `async`, `x =>` or `(...) =>`. */
function isFunctionLiteralAt(tokens: ReadonlyArray<EvalTok>, s: number): boolean {
  const head = tokens[s];
  if (head?.kind === "ident") {
    return head.value === "function" || head.value === "async" || tokens[s + 1]?.kind === "arrow";
  }
  if (head?.kind === "lParen") {
    const after = findMatchingParenEnd(tokens, s);
    return after !== -1 && tokens[after]?.kind === "arrow";
  }
  return false;
}

/**
 * How often each name is bound: parameter lists (of arrows, `function`s and `catch`), single arrow parameters,
 * `function NAME`, `const` / `let` / `var` / `class` names and the names inside a declared pattern. Identifiers in a
 * default value count too, which only fails closed. Mirrors cookie_guard.rs.
 */
function bindingCounts(tokens: ReadonlyArray<EvalTok>): ReadonlyMap<string, number> {
  const counts = new Map<string, number>();
  const bind = (name: string): void => {
    counts.set(name, (counts.get(name) ?? 0) + 1);
  };
  for (let i = 0; i < tokens.length; i += 1) {
    const tok = tokens[i] as EvalTok;
    const prevWord = identAt(tokens, i - 1);
    const dotted = i > 0 && isDot(tokens[i - 1]);
    let groupEnd = -1;
    if (tok.kind === "ident") {
      if (
        !dotted &&
        (tokens[i + 1]?.kind === "arrow" ||
          (prevWord !== null && ["function", "const", "let", "var", "class"].includes(prevWord)))
      ) {
        bind(tok.value);
      }
    } else if (tok.kind === "lParen") {
      const end = findMatchingParenEnd(tokens, i);
      const namedFunction = i >= 2 && identAt(tokens, i - 1) !== null && identAt(tokens, i - 2) === "function";
      if (end !== -1 && (tokens[end]?.kind === "arrow" || prevWord === "function" || prevWord === "catch" || namedFunction)) {
        groupEnd = end;
      }
    } else if (tok.kind === "lBrace" && (prevWord === "const" || prevWord === "let" || prevWord === "var")) {
      groupEnd = findMatchingDelimEnd(tokens, i, "lBrace", "rBrace");
    } else if (tok.kind === "lBracket" && (prevWord === "const" || prevWord === "let" || prevWord === "var")) {
      groupEnd = findMatchingBracketEnd(tokens, i);
    }
    if (groupEnd !== -1) {
      for (let p = i + 1; p < groupEnd - 1; p += 1) {
        const name = identAt(tokens, p);
        if (name !== null && !isDot(tokens[p - 1]) && tokens[p + 1]?.kind !== "colon") bind(name);
      }
    }
  }
  return counts;
}

/**
 * Identifiers a timer may take as its callback: the parameters of a `new Promise(...)` executor, names declared by
 * `function NAME(`, and a `const NAME = <function literal>`, each bound exactly once in the expression (a parameter that
 * shadows one, as in `(function (f) { setTimeout(f) })(text)`, disqualifies it) and never assigned again.
 */
function timerCallbacks(tokens: ReadonlyArray<EvalTok>): ReadonlySet<string> {
  const names = new Set<string>();
  for (let i = 0; i < tokens.length; i += 1) {
    const constName = identAt(tokens, i + 1);
    if (identAt(tokens, i) === "const" && constName !== null && tokens[i + 2]?.kind === "eq" && isFunctionLiteralAt(tokens, i + 3)) {
      names.add(constName);
    }
    const declaredName = identAt(tokens, i + 1);
    if (identAt(tokens, i) === "function" && declaredName !== null && tokens[i + 2]?.kind === "lParen") {
      names.add(declaredName);
    }
    if (identAt(tokens, i) !== "new" || identAt(tokens, i + 1) !== "Promise" || tokens[i + 2]?.kind !== "lParen") continue;
    const start = i + 3;
    const first = identAt(tokens, start);
    let paramsOpen = -1;
    if (first !== null && tokens[start + 1]?.kind === "arrow") {
      names.add(first);
      continue;
    } else if (tokens[start]?.kind === "lParen") {
      paramsOpen = start;
    } else if ((first === "function" || first === "async") && tokens[start + 1]?.kind === "lParen") {
      paramsOpen = start + 1;
    } else {
      continue;
    }
    for (const arg of splitTopLevelArgs(tokens, paramsOpen) ?? []) {
      const param = identAt(tokens, arg.start);
      if (arg.end === arg.start + 1 && param !== null) names.add(param);
    }
  }
  const counts = bindingCounts(tokens);
  for (const name of [...names]) {
    if (counts.get(name) !== 1) names.delete(name);
  }
  for (let i = 0; i < tokens.length; i += 1) {
    const name = identAt(tokens, i);
    const prevWord = identAt(tokens, i - 1);
    if (name !== null && tokens[i + 1]?.kind === "eq" && !(prevWord === "const" || prevWord === "let" || prevWord === "var")) {
      names.delete(name);
    }
  }
  return names;
}

/**
 * Whether the `{...}` group opening at `open` names a blocked store (or `getEntries*`) as a key, shorthand or `key:` or
 * a constant computed key, at its own level (an object pattern or literal). Mirrors cookie_guard.rs.
 */
function namesStoreKey(tokens: ReadonlyArray<EvalTok>, open: number): boolean {
  const end = findMatchingDelimEnd(tokens, open, "lBrace", "rBrace");
  if (end === -1) return true;
  const blocked = (key: string): boolean => STORE_MEMBERS.has(key) || BLOCKED_PERF_METHODS.has(key);
  let depth = 0;
  for (let p = open + 1; p < end - 1; p += 1) {
    const tok = tokens[p] as EvalTok;
    if (tok.kind === "lBrace" || tok.kind === "lBracket" || tok.kind === "lParen" || tok.kind === "tmplStart") {
      if (depth === 0 && tok.kind === "lBracket") {
        const key = constBracketKey(tokens, p);
        const after = findMatchingBracketEnd(tokens, p);
        if (key !== null && blocked(key) && after !== -1 && tokens[after]?.kind === "colon") return true;
      }
      depth += 1;
    } else if (tok.kind === "rBrace" || tok.kind === "rBracket" || tok.kind === "rParen" || tok.kind === "tmplEnd") {
      if (depth > 0) depth -= 1;
    } else if ((tok.kind === "ident" || tok.kind === "str") && depth === 0 && blocked(tok.value)) {
      const next = tokens[p + 1]?.kind;
      const prev = tokens[p - 1]?.kind;
      const asKey = next === "colon";
      const shorthand = (prev === "lBrace" || prev === "comma") && (next === "comma" || next === "rBrace" || next === "eq");
      if (asKey || shorthand) return true;
    }
  }
  return false;
}

/**
 * Whether the `{` at `open` opens a block: after a `)` (a function, `if` or `catch` body), `=>`, `else`, `do`, `try` or
 * `finally`. A pattern or object literal never follows those, and each `{` inside the block is judged on its own, so
 * `if (x) { cookie = 'present' }` assigns a local. Mirrors cookie_guard.rs `opens_block`.
 */
function opensBlock(tokens: ReadonlyArray<EvalTok>, open: number): boolean {
  const before = tokens[open - 1];
  if (before === undefined) return false;
  if (before.kind === "rParen" || before.kind === "arrow") return true;
  if (before.kind !== "ident") return false;
  const dotted = tokens[open - 2]?.kind === "dot" || tokens[open - 2]?.kind === "optDot";
  return !dotted && (before.value === "else" || before.value === "do" || before.value === "try" || before.value === "finally");
}

/** Whether a string is a `javascript:` URL as a URL parser reads it: leading C0 controls and spaces dropped, tabs and line breaks removed. */
function isJavascriptUrl(text: string): boolean {
  let start = 0;
  while (start < text.length && text.charCodeAt(start) <= 0x20) start += 1;
  return text.slice(start).replace(/[\t\n\r]/g, "").slice(0, 11).toLowerCase() === "javascript:";
}

/**
 * Whether a timer named at `at` may run text: used as a value (`(0, setTimeout)`, `const t = setTimeout`), or called
 * with a first argument other than a function literal or a known callback.
 */
function timerRunsText(tokens: ReadonlyArray<EvalTok>, at: number, callbacks: ReadonlySet<string>, inString: boolean): boolean {
  if (tokens[at + 1]?.kind !== "lParen") {
    return !inString && tokens[at + 1]?.kind !== "colon" && !isTypeTested(tokens, at, at + 1);
  }
  const args = splitTopLevelArgs(tokens, at + 1);
  if (args === null) return true;
  const first = args[0];
  if (first === undefined) return false;
  const functionLiteral = isFunctionLiteralAt(tokens, first.start);
  const name = identAt(tokens, first.start);
  const knownCallback = first.end === first.start + 1 && name !== null && callbacks.has(name);
  return !(functionLiteral || knownCallback);
}

/**
 * Whether the `eval` at i is an object's own method: one being defined, or `obj.eval(...)` on a named receiver given only
 * numbers and arithmetic. The receiver may still be a window under a name the analysis cannot see (a named frame, a
 * prototype), and its result is not followed, so text that names anything (`o.eval('document')[k]`) stays refused. The alias
 * rules refuse `window.eval` whatever it is given.
 */
function isMethodNamedEval(tokens: ReadonlyArray<EvalTok>, i: number): boolean {
  if (!isDot(tokens[i - 1])) return definesEvalMethod(tokens, i);
  return identAt(tokens, i - 2) !== null && takesOnlyArithmetic(tokens, i + 1);
}

/**
 * Rules that need no alias analysis (P15-1 probe and review round 1, 2026-12-12; mirrors cookie_guard.rs
 * `blocks_without_aliases`). In code: a blocked store read through a member or a constant key on any value but a
 * plain local object, `.navigator.credentials` / `.performance.getEntries*` on any value (`this` and `opener` are
 * windows for the alias analysis), an `eval` that may be the global one, `Function` as a value or member, a
 * code-running global by constant key, `import(...)`, a `javascript:` URL, and timers used as values or given anything but a function. Everywhere:
 * `__lookupGetter__` / `__lookupSetter__` with a blocked name, a timer called with text, and every string literal that
 * names a blocked API is read as code itself (MAX_STRING_DEPTH levels).
 */
function blocksWithoutAliases(tokens: ReadonlyArray<EvalTok>, baseIsPlain: (access: number) => boolean, depth: number, regexDepth: number): boolean {
  const inString = depth > 0;
  const callbacks = timerCallbacks(tokens);
  const memberOf = (access: number, host: string): boolean =>
    access >= 2 && identAt(tokens, access - 1) === host && isDot(tokens[access - 2]);
  let lookup = false;
  let reflectName = false;
  for (let i = 0; i < tokens.length; i += 1) {
    const tok = tokens[i] as EvalTok;
    const precededByDot = i > 0 && isDot(tokens[i - 1]);
    if (tok.kind === "ident") {
      if (
        !inString &&
        precededByDot &&
        endsValue(tokens, i - 1) &&
        ((STORE_MEMBERS.has(tok.value) && !baseIsPlain(i - 1)) ||
          (tok.value === "credentials" && memberOf(i - 1, "navigator")) ||
          (BLOCKED_PERF_METHODS.has(tok.value) && memberOf(i - 1, "performance")))
      ) {
        return true;
      }
      if (!inString && tok.value === "eval" && tokens[i + 1]?.kind !== "colon" && !isMethodNamedEval(tokens, i)) return true;
      if (
        !inString &&
        tok.value === "Function" &&
        tokens[i + 1]?.kind !== "colon" &&
        (precededByDot || callsFunction(tokens, i + 1) || !((isDot(tokens[i + 1]) && matchSimpleMemberName(tokens, i + 1) !== null) || isTypeTested(tokens, i, i + 1)))
      ) {
        return true;
      }
      // `f.constructor.call(null, text)` is `Function(text)`.
      if (!inString && tok.value === "constructor" && precededByDot && callsConstructor(tokens, i + 1)) return true;
      if (!inString && tok.value === "import" && (!precededByDot || isSpread(tokens, i)) && tokens[i + 1]?.kind === "lParen") return true;
      // A PerformanceObserver hands back the entries performance.getEntries* is refused for.
      if (!inString && tok.value === "PerformanceObserver") return true;
      if (TEXT_TIMERS.has(tok.value) && timerRunsText(tokens, i, callbacks, inString)) return true;
      if (tok.value === "__lookupGetter__" || tok.value === "__lookupSetter__") lookup = true;
    } else if (tok.kind === "lBrace" && !inString) {
      // Destructuring reads a store as surely as a member; a data-only object literal holds no value to read from.
      if (!opensBlock(tokens, i) && namesStoreKey(tokens, i) && !isDataLiteral(tokens, i)) return true;
    } else if (tok.kind === "lBracket" && !inString) {
      const access = tokens[i - 1]?.kind === "optDot" ? i - 1 : i;
      if (!endsValue(tokens, access)) continue;
      const key = constBracketKey(tokens, i);
      if (
        key !== null &&
        (CODE_SINK_KEYS.has(key) ||
          (STORE_MEMBERS.has(key) && !baseIsPlain(access)) ||
          (key === "credentials" && memberOf(access, "navigator")) ||
          (BLOCKED_PERF_METHODS.has(key) && memberOf(access, "performance")))
      ) {
        return true;
      }
    } else if (tok.kind === "str") {
      if (BLOCKED_REFLECT_PROPS.has(tok.value)) reflectName = true;
      const isKey = tokens[i - 1]?.kind === "lBracket" && tokens[i + 1]?.kind === "rBracket";
      if (!inString && isKey && tok.value === "constructor" && callsConstructor(tokens, i + 2)) return true;
      if (!inString && isJavascriptUrl(tok.value)) return true;
      if (depth < MAX_STRING_DEPTH && isBlockedAtDepth(tok.value, depth + 1, regexDepth, false)) return true;
    }
  }
  return lookup && reflectName;
}

/**
 * The guard for code (depth 0) or a string literal's text read as code (depth 1 or more). In a string a bare
 * blocked global counts only when it is used as a value (`localStorage.getItem`), so prose such as
 * "No caches found" stays allowed.
 *
 * `hostAccess` applies the evaluateGuardHostAccess.ts and evaluateGuardSinks.ts rules: to code, and to the body of a
 * regular expression V8 might read as a division; never to a string or to a body that is certainly a pattern
 * (`match(/fetch/i)`).
 *
 * `regexDepth` counts the regular-expression bodies the text sits in: each body the tokenizer reads is judged as code
 * at the same depth too, because should V8 read a division where the tokenizer read a regular expression (a token it
 * misreads), that body runs (`x++ /(c = document.cookie)/ 1`).
 */
function verdictAtDepth(expression: string, depth: number, regexDepth: number, hostAccess: boolean, rawTags = false): EvaluateGuardVerdict {
  if (expression.length === 0) return { blocked: false };
  const tokenized = tokenizeJsForCookieGuard(expression, rawTags);
  // A `/` V8 may read as a regular expression that would hide text from this tokenizer.
  if (tokenized.ambiguousRegex) return { blocked: true, reason: COOKIE_BLOCK_REASON };
  for (const body of tokenized.regexBodies) {
    const mayRun = hostAccess && !(regexDepth === 0 && body.onlyOperand);
    if (regexDepth >= MAX_REGEX_DEPTH || isBlockedAtDepth(body.text, depth, regexDepth + 1, mayRun)) return { blocked: true, reason: COOKIE_BLOCK_REASON };
  }
  const verdict = checkTokens(tokenized.tokens, depth, regexDepth, hostAccess);
  return !verdict.blocked && tokenized.rawTagsDiffer && !rawTags ? verdictAtDepth(expression, depth, regexDepth, hostAccess, true) : verdict;
}

function isBlockedAtDepth(expression: string, depth: number, regexDepth: number, hostAccess: boolean): boolean {
  return verdictAtDepth(expression, depth, regexDepth, hostAccess).blocked;
}

/** Answers whether the member access starting at a token (a dot or a bracket) reads from a plain local object named directly. */
function plainBases(tokens: ReadonlyArray<EvalTok>): (access: number) => boolean {
  const plain = plainConstObjects(tokens);
  return (access) => {
    const name = identAt(tokens, access - 1);
    return name !== null && plain.has(name) && !isDot(tokens[access - 2]);
  };
}

function checkTokens(tokens: ReadonlyArray<EvalTok>, depth: number, regexDepth: number, hostAccess: boolean): EvaluateGuardVerdict {
  const baseIsPlain = plainBases(tokens);
  if (blocksWithoutAliases(tokens, baseIsPlain, depth, regexDepth)) return { blocked: true, reason: COOKIE_BLOCK_REASON };
  if (hostAccess && usesBlockedApi(tokens, baseIsPlain)) return { blocked: true, reason: SINK_BLOCK_REASON };
  const look = (rules: AliasRules) => {
    const aliases = collectSensitiveAliases(tokens, rules);
    return { aliases, verdict: checkAliases(tokens, depth, hostAccess, aliases) };
  };
  const { aliases, verdict } = look({ wide: true, names: true });
  if (verdict.blocked || !(aliases.widened || aliases.named)) return verdict;
  // The names alone: a wide rule may have hidden what a name gives, or that there is a name to read.
  if (aliases.widened) {
    const named = look({ wide: false, names: true }).verdict;
    if (named.blocked) return named;
  }
  return look({ wide: false, names: false }).verdict;
}

function checkAliases(tokens: ReadonlyArray<EvalTok>, depth: number, hostAccess: boolean, aliases: SensitiveAliases): EvaluateGuardVerdict {
  const inString = depth > 0;
  const sensitive = buildSensitiveTargetPrefix(tokens, aliases);
  const reflectStrs = buildStrPrefix(tokens, BLOCKED_REFLECT_PROPS);
  const chainHooks = {
    isBlockedAt: (pos: number, kind: HostKind) => isSensitiveHostMemberBlocked(tokens, pos, kind),
  };

  const namesHost = (sensitive[tokens.length] ?? 0) > 0;
  if (hostAccess && (reachesGuardedSink(tokens, aliases) || readsHostWholesale(tokens, aliases, namesHost))) return { blocked: true, reason: SINK_BLOCK_REASON };

  for (let i = 0; i < tokens.length; i += 1) {
    const tok = tokens[i] as EvalTok;
    const precededByDot = i > 0 && isDot(tokens[i - 1]);
    const standsAlone = !precededByDot || isSpread(tokens, i);

    // 0. Container flow: walk the member/call/index chain from every expression start and check each step
    // (`[document].at(0).cookie`, `arr.slice(0, 1)[0].cookie`, `[window].pop().localStorage`).
    if (
      standsAlone &&
      (tok.kind === "ident" || ((tok.kind === "lBracket" || tok.kind === "lParen") && !endsValue(tokens, i))) &&
      walkHostChain(tokens, i, tokens.length, aliases, chainHooks).blocked
    ) {
      return { blocked: true, reason: COOKIE_BLOCK_REASON };
    }

    // 1. Standalone blocked globals (not local object properties like `cfg.localStorage` or `{ localStorage: false }`).
    if (
      tok.kind === "ident" &&
      BLOCKED_GLOBALS.has(tok.value) &&
      standsAlone &&
      tokens[i + 1]?.kind !== "colon" &&
      (!inString || ["dot", "optDot", "lBracket", "lParen"].includes(tokens[i + 1]?.kind ?? ""))
    ) {
      return { blocked: true, reason: COOKIE_BLOCK_REASON };
    }

    // 2. Dynamic code execution smuggling (`eval(...)`, `Function(...)`, `.constructor(...)`).
    if (tok.kind === "ident" && (tok.value === "eval" || tok.value === "Function") && standsAlone) {
      const definition = tok.value === "eval" && definesEvalMethod(tokens, i);
      if (tokens[i + 1]?.kind === "lParen" && !definition) return { blocked: true, reason: COOKIE_BLOCK_REASON };
    }
    if (tok.kind === "ident" && tok.value === "constructor" && precededByDot && tokens[i + 1]?.kind === "lParen") {
      return { blocked: true, reason: COOKIE_BLOCK_REASON };
    }

    // 3. `with (...)` statement referencing any sensitive host/alias.
    if (tok.kind === "ident" && tok.value === "with" && standsAlone && tokens[i + 1]?.kind === "lParen") {
      const wEnd = findMatchingParenEnd(tokens, i + 1);
      if (wEnd === -1 || sliceMentionsSensitiveTarget(sensitive, i + 2, wEnd - 1)) {
        return { blocked: true, reason: COOKIE_BLOCK_REASON };
      }
    }

    // 4. Global hosts, global aliases, and global-yielding properties (`.contentWindow`, `.defaultView`, etc.).
    if (
      tok.kind === "ident" &&
      ((standsAlone && aliases.global.has(tok.value)) || (precededByDot && aliases.globalProps.has(tok.value)))
    ) {
      if (matchesGlobalSensitiveChain(tokens, i + 1)) {
        return { blocked: true, reason: COOKIE_BLOCK_REASON };
      }
      if (
        isDot(tokens[i + 1]) &&
        isIdent(tokens[i + 2], "eval") &&
        tokens[i + 3]?.kind === "lParen"
      ) {
        return { blocked: true, reason: COOKIE_BLOCK_REASON };
      }
    }

    // 5. Storage.prototype / Storage[dynamic]
    if (tok.kind === "ident" && tok.value === "Storage" && standsAlone) {
      if (matchesMemberInSet(tokens, i + 1, new Set(["prototype"]), true)) {
        return { blocked: true, reason: COOKIE_BLOCK_REASON };
      }
    }

    // 6. navigator / Navigator.prototype / nav aliases / navProps
    if (
      tok.kind === "ident" &&
      ((standsAlone && aliases.nav.has(tok.value)) || (precededByDot && aliases.navProps.has(tok.value)))
    ) {
      if (matchesMemberInSet(tokens, i + 1, CREDENTIALS_SET, true)) {
        return { blocked: true, reason: COOKIE_BLOCK_REASON };
      }
    }
    if (tok.kind === "ident" && tok.value === "Navigator" && isDot(tokens[i + 1]) && isIdent(tokens[i + 2], "prototype")) {
      if (matchesMemberInSet(tokens, i + 3, CREDENTIALS_SET, true)) {
        return { blocked: true, reason: COOKIE_BLOCK_REASON };
      }
    }

    // 7. performance / Performance.prototype / perf aliases / perfProps
    if (
      tok.kind === "ident" &&
      ((standsAlone && aliases.perf.has(tok.value)) || (precededByDot && aliases.perfProps.has(tok.value)))
    ) {
      if (matchesMemberInSet(tokens, i + 1, BLOCKED_PERF_METHODS, true)) {
        return { blocked: true, reason: COOKIE_BLOCK_REASON };
      }
    }
    if (tok.kind === "ident" && tok.value === "Performance" && isDot(tokens[i + 1]) && isIdent(tokens[i + 2], "prototype")) {
      if (matchesMemberInSet(tokens, i + 3, BLOCKED_PERF_METHODS, true)) {
        return { blocked: true, reason: COOKIE_BLOCK_REASON };
      }
    }

    // 8. document / doc aliases / docProps / Document.prototype / HTMLDocument.prototype / ['document']
    if (
      tok.kind === "ident" &&
      ((standsAlone && aliases.doc.has(tok.value)) || (precededByDot && aliases.docProps.has(tok.value)))
    ) {
      if (matchesDocumentSensitiveMemberAccess(tokens, i + 1)) {
        return { blocked: true, reason: COOKIE_BLOCK_REASON };
      }
      if (isDot(tokens[i + 1]) && isIdent(tokens[i + 2], "__proto__") && matchesDocumentSensitiveMemberAccess(tokens, i + 3)) {
        return { blocked: true, reason: COOKIE_BLOCK_REASON };
      }
    }
    if (tok.kind === "ident" && (tok.value === "Document" || tok.value === "HTMLDocument")) {
      if (isDot(tokens[i + 1]) && isIdent(tokens[i + 2], "prototype") && matchesDocumentSensitiveMemberAccess(tokens, i + 3)) {
        return { blocked: true, reason: COOKIE_BLOCK_REASON };
      }
    }
    if (tok.kind === "lBracket" && isStr(tokens[i + 1], "document") && tokens[i + 2]?.kind === "rBracket") {
      if (matchesDocumentSensitiveMemberAccess(tokens, i + 3)) {
        return { blocked: true, reason: COOKIE_BLOCK_REASON };
      }
    }

    // 8b. Functions returning sensitive hosts (`getD().cookie`, `getW().localStorage`, `arr[0].cookie` / `map.get('d').cookie`).
    if (tok.kind === "ident" && standsAlone && tokens[i + 1]?.kind === "lParen") {
      const fnKind: HostKind | null = aliases.docFns.has(tok.value)
        ? "doc"
        : aliases.globalFns.has(tok.value)
          ? "global"
          : aliases.navFns.has(tok.value)
            ? "nav"
            : aliases.perfFns.has(tok.value)
              ? "perf"
              : null;
      if (fnKind !== null) {
        const close = findMatchingParenEnd(tokens, i + 1);
        if (close !== -1 && isSensitiveHostMemberBlocked(tokens, close, fnKind)) {
          return { blocked: true, reason: COOKIE_BLOCK_REASON };
        }
      }
    }
    if (
      tok.kind === "ident" &&
      standsAlone &&
      isDot(tokens[i + 1]) &&
      (isIdent(tokens[i + 2], "get") || isIdent(tokens[i + 2], "at") || isIdent(tokens[i + 2], "pop") || isIdent(tokens[i + 2], "shift")) &&
      tokens[i + 3]?.kind === "lParen"
    ) {
      const containerKind: HostKind | null = aliases.doc.has(tok.value)
        ? "doc"
        : aliases.global.has(tok.value)
          ? "global"
          : aliases.nav.has(tok.value)
            ? "nav"
            : aliases.perf.has(tok.value)
              ? "perf"
              : null;
      if (containerKind !== null) {
        const close = findMatchingParenEnd(tokens, i + 3);
        if (close !== -1 && isSensitiveHostMemberBlocked(tokens, close, containerKind)) {
          return { blocked: true, reason: COOKIE_BLOCK_REASON };
        }
      }
    }
    if (tok.kind === "ident" && standsAlone && tokens[i + 1]?.kind === "lBracket") {
      const containerKind: HostKind | null = aliases.global.has(tok.value)
        ? "global"
        : aliases.nav.has(tok.value)
          ? "nav"
          : aliases.perf.has(tok.value)
            ? "perf"
            : null;
      if (containerKind !== null) {
        const bEnd = findMatchingBracketEnd(tokens, i + 1);
        if (bEnd !== -1 && isSensitiveHostMemberBlocked(tokens, bEnd, containerKind)) {
          return { blocked: true, reason: COOKIE_BLOCK_REASON };
        }
      }
    }

    // 9. Parenthesized / array-wrapped / IIFE-returned sensitive host expressions:
    // `(0, document).cookie`, `[document][0].cookie`, `(() => document)().cookie`
    if (tok.kind === "lParen") {
      const close = findMatchingParenEnd(tokens, i);
      if (close !== -1) {
        const innerKind = classifyHostExpr(tokens, i + 1, close - 1, aliases);
        if (innerKind !== null && isSensitiveHostMemberBlocked(tokens, close, innerKind)) {
          return { blocked: true, reason: COOKIE_BLOCK_REASON };
        }
        // `(() => document)().cookie` or `(function(){ return document; })()[k]`
        if (tokens[close]?.kind === "lParen") {
          const callEnd = findMatchingParenEnd(tokens, close);
          if (callEnd !== -1 && sliceMentionsSensitiveTarget(sensitive, i + 1, close - 1)) {
            if (
              matchesDocumentSensitiveMemberAccess(tokens, callEnd) ||
              matchesMemberInSet(tokens, callEnd, BLOCKED_REFLECT_PROPS, true)
            ) {
              return { blocked: true, reason: COOKIE_BLOCK_REASON };
            }
          }
        }
      }
    }
    if (tok.kind === "lBracket") {
      const close = findMatchingBracketEnd(tokens, i);
      if (close !== -1 && tokens[close]?.kind === "lBracket") {
        const idxEnd = findMatchingBracketEnd(tokens, close);
        if (idxEnd !== -1) {
          const innerKind = classifyHostExpr(tokens, i + 1, close - 1, aliases);
          if (innerKind !== null && isSensitiveHostMemberBlocked(tokens, idxEnd, innerKind)) {
            return { blocked: true, reason: COOKIE_BLOCK_REASON };
          }
        }
      }
    }

    // 10. Object.getPrototypeOf(...) / Reflect.getPrototypeOf(...)
    if (tok.kind === "ident" && (tok.value === "Object" || tok.value === "Reflect")) {
      const protoPos = matchMethodAfter(tokens, i + 1, GET_PROTOTYPE_OF_METHODS);
      if (protoPos !== -1) {
        const afterParen = findMatchingParenEnd(tokens, protoPos);
        if (
          afterParen !== -1 &&
          sliceMentionsSensitiveTarget(sensitive, protoPos + 1, afterParen - 1) &&
          (matchesDocumentSensitiveMemberAccess(tokens, afterParen) ||
            matchesMemberInSet(tokens, afterParen, BLOCKED_REFLECT_PROPS, true))
        ) {
          return { blocked: true, reason: COOKIE_BLOCK_REASON };
        }
      }
    }

    // 11. Reflect.get/set/getOwnPropertyDescriptor & Object.getOwnPropertyDescriptor(s)
    if (tok.kind === "ident" && tok.value === "Reflect") {
      const parenPos = matchMethodAfter(tokens, i + 1, REFLECT_METHODS);
      if (parenPos !== -1) {
        const args = splitTopLevelArgs(tokens, parenPos);
        if (!args) return { blocked: true, reason: COOKIE_BLOCK_REASON };
        const targetArg = args[0];
        const keyArg = args[1];
        if (keyArg && sliceContainsAnyStr(reflectStrs, keyArg.start, keyArg.end)) {
          return { blocked: true, reason: COOKIE_BLOCK_REASON };
        }
        if (
          targetArg &&
          sliceMentionsSensitiveTarget(sensitive, targetArg.start, targetArg.end) &&
          (!keyArg || !isSafeConstStringSlice(tokens, keyArg.start, keyArg.end, BLOCKED_REFLECT_PROPS))
        ) {
          return { blocked: true, reason: COOKIE_BLOCK_REASON };
        }
      }
    }
    if (tok.kind === "ident" && tok.value === "Object") {
      const descPos = matchMethodAfter(tokens, i + 1, GET_OWN_PROP_DESC_METHODS);
      if (descPos !== -1) {
        const args = splitTopLevelArgs(tokens, descPos);
        if (!args) return { blocked: true, reason: COOKIE_BLOCK_REASON };
        const targetArg = args[0];
        const keyArg = args[1];
        if (keyArg && sliceContainsAnyStr(reflectStrs, keyArg.start, keyArg.end)) {
          return { blocked: true, reason: COOKIE_BLOCK_REASON };
        }
        if (
          targetArg &&
          sliceMentionsSensitiveTarget(sensitive, targetArg.start, targetArg.end) &&
          (!keyArg || !isSafeConstStringSlice(tokens, keyArg.start, keyArg.end, BLOCKED_REFLECT_PROPS))
        ) {
          return { blocked: true, reason: COOKIE_BLOCK_REASON };
        }
      }
      const descsPos = matchMethodAfter(tokens, i + 1, GET_OWN_PROP_DESCS_METHODS);
      if (descsPos !== -1) {
        const afterParen = findMatchingParenEnd(tokens, descsPos);
        if (afterParen === -1 || sliceMentionsSensitiveTarget(sensitive, descsPos + 1, afterParen - 1)) {
          return { blocked: true, reason: COOKIE_BLOCK_REASON };
        }
      }
    }

    // 12. __lookupGetter__ / __lookupSetter__
    if (tok.kind === "ident" && (tok.value === "__lookupGetter__" || tok.value === "__lookupSetter__")) {
      if (tokens[i + 1]?.kind === "lParen") {
        const args = splitTopLevelArgs(tokens, i + 1);
        const keyArg = args?.[0];
        if (!args || !keyArg || !isSafeConstStringSlice(tokens, keyArg.start, keyArg.end, BLOCKED_REFLECT_PROPS)) {
          return { blocked: true, reason: COOKIE_BLOCK_REASON };
        }
      }
    }

    // 13. Object destructuring: const { cookie } = document/alias, const { localStorage } = window/alias, etc.
    // Only a pattern followed by "=" is scanned, so nested object literals are never rescanned.
    const patternEnd = tok.kind === "lBrace" ? findMatchingDelimEnd(tokens, i, "lBrace", "rBrace") : -1;
    if (patternEnd !== -1 && tokens[patternEnd]?.kind === "eq") {
      let sawCookie = false;
      let sawGlobalBlocked = false;
      let sawCredentials = false;
      let sawPerf = false;
      let sawDynamicOrRest = false;
      const j = patternEnd - 1;
      for (let p = i + 1; p < j; p += 1) {
        const cur = tokens[p] as EvalTok;
        if (cur.kind === "lBracket") {
          const bEnd = findMatchingBracketEnd(tokens, p);
          if (bEnd === -1 || !(bEnd === p + 3 && tokens[p + 1]?.kind === "str")) {
            sawDynamicOrRest = true;
          }
        } else if (cur.kind === "dot" && tokens[p + 1]?.kind === "dot" && tokens[p + 2]?.kind === "dot") {
          sawDynamicOrRest = true;
        } else if (cur.kind === "ident" || cur.kind === "str") {
          if (cur.value === "cookie") sawCookie = true;
          if (BLOCKED_GLOBAL_PROPS.has(cur.value) || HIDDEN_GLOBALS.has(cur.value)) sawGlobalBlocked = true;
          if (cur.value === "credentials") sawCredentials = true;
          if (BLOCKED_PERF_METHODS.has(cur.value)) sawPerf = true;
        }
      }
      const rhsKind = classifyExprAt(tokens, j + 2, aliases);
      if (rhsKind === "doc" && (sawCookie || sawDynamicOrRest)) {
        return { blocked: true, reason: COOKIE_BLOCK_REASON };
      }
      if (rhsKind === "global" && (sawGlobalBlocked || sawDynamicOrRest)) {
        return { blocked: true, reason: COOKIE_BLOCK_REASON };
      }
      if (rhsKind === "nav" && (sawCredentials || sawDynamicOrRest)) {
        return { blocked: true, reason: COOKIE_BLOCK_REASON };
      }
      if (rhsKind === "perf" && (sawPerf || sawDynamicOrRest)) {
        return { blocked: true, reason: COOKIE_BLOCK_REASON };
      }
    }
  }
  // Nesting deeper than MAX_HOST_NESTING classified groups was not fully analyzed: refuse it.
  if (aliases.tooDeep) return { blocked: true, reason: COOKIE_BLOCK_REASON };
  return { blocked: false };
}
