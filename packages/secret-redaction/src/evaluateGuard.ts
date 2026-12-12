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
  findExprEnd,
  findMatchingBracketEnd,
  findMatchingDelimEnd,
  findMatchingParenEnd,
  GET_PROTOTYPE_OF_METHODS,
  isDot,
  isIdent,
  isStr,
  matchMethodAfter,
  matchSimpleMemberName,
  skipOptDot,
  sliceMentionsSensitiveTarget,
  splitTopLevelArgs,
  walkHostChain,
  type HostKind,
} from "./evaluateGuardAliases.ts";
import { tokenizeJsForCookieGuard, type EvalTok } from "./evaluateGuardTokenizer.ts";

export type EvaluateGuardVerdict =
  | { readonly blocked: true; readonly reason: string }
  | { readonly blocked: false };

const COOKIE_BLOCK_REASON =
  "evaluate cannot read or modify browser cookies, storage, or credential APIs (document.cookie / cookieStore / localStorage / sessionStorage).";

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
]);
const REFLECT_METHODS: ReadonlySet<string> = new Set(["get", "set", "getOwnPropertyDescriptor"]);
const GET_OWN_PROP_DESC_METHODS: ReadonlySet<string> = new Set(["getOwnPropertyDescriptor"]);
const GET_OWN_PROP_DESCS_METHODS: ReadonlySet<string> = new Set(["getOwnPropertyDescriptors"]);
/** Code-running globals reached by name through a member or a constant key (`window['ev'+'al']`). */
const CODE_SINK_KEYS: ReadonlySet<string> = new Set(["eval", "Function", "setTimeout", "setInterval", "execScript"]);
/** String literals are read as code this many levels deep (`eval("eval('document.cookie')")`). */
const MAX_STRING_DEPTH = 2;
/** A string is read as code only when it holds one of these (a cheap filter before tokenizing). */
const STRING_CODE_HINTS: ReadonlyArray<string> = [
  "cookie",
  "Storage",
  "indexedDB",
  "caches",
  "credentials",
  "getEntries",
  "eval",
  "Function",
  "import",
  "setTimeout",
  "setInterval",
  "__lookup",
];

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
    return false;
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
  return isBlockedAtDepth(expression, 0) ? { blocked: true, reason: COOKIE_BLOCK_REASON } : { blocked: false };
}

/** The constant string a "[" at open indexes with (the tokenizer folds `'ev' + 'al'`), else null. */
function constBracketKey(tokens: ReadonlyArray<EvalTok>, open: number): string | null {
  const end = findMatchingBracketEnd(tokens, open);
  const inner = tokens[open + 1];
  return end === open + 3 && inner?.kind === "str" ? inner.value : null;
}

/**
 * Rules that need no alias analysis (P15-1 probe, 2026-12-12; mirrors cookie_guard.rs
 * `blocks_without_aliases`). In code: a member named `cookie` on any value (`this.cookie`,
 * `opener.document.cookie`, `arguments[0].cookie`, `o['d']['cookie']`), and code run from a value the
 * analysis cannot read (a bare `eval` value, `Function` as a value or through a member, a code-running
 * global by constant key, `import(...)`, `setTimeout` / `setInterval` given a string or a call's result).
 * Everywhere: `__lookupGetter__` / `__lookupSetter__` with a blocked name, and every string literal that
 * names a blocked API is read as code itself (MAX_STRING_DEPTH levels).
 */
function blocksWithoutAliases(tokens: ReadonlyArray<EvalTok>, depth: number): boolean {
  const inString = depth > 0;
  let lookup = false;
  let reflectName = false;
  for (let i = 0; i < tokens.length; i += 1) {
    const tok = tokens[i] as EvalTok;
    const precededByDot = i > 0 && isDot(tokens[i - 1]);
    if (tok.kind === "ident") {
      if (!inString && tok.value === "cookie" && precededByDot && endsValue(tokens, i - 1)) return true;
      if (!inString && tok.value === "eval" && tokens[i + 1]?.kind !== "colon") return true;
      if (
        !inString &&
        tok.value === "Function" &&
        tokens[i + 1]?.kind !== "colon" &&
        (precededByDot || (!isDot(tokens[i + 1]) && !isIdent(tokens[i - 1], "instanceof")))
      ) {
        return true;
      }
      if (!inString && tok.value === "import" && !precededByDot && tokens[i + 1]?.kind === "lParen") return true;
      if (
        (tok.value === "setTimeout" || tok.value === "setInterval" || tok.value === "execScript") &&
        tokens[i + 1]?.kind === "lParen"
      ) {
        const first = tokens[i + 2];
        const runsText =
          first?.kind === "str" ||
          first?.kind === "tmplStart" ||
          (first?.kind === "ident" &&
            first.value !== "function" &&
            first.value !== "async" &&
            tokens[i + 3]?.kind === "lParen");
        if (runsText) return true;
      }
      if (tok.value === "__lookupGetter__" || tok.value === "__lookupSetter__") lookup = true;
    } else if (tok.kind === "lBracket" && !inString) {
      const indexes = endsValue(tokens, i) || (tokens[i - 1]?.kind === "optDot" && endsValue(tokens, i - 1));
      const key = indexes ? constBracketKey(tokens, i) : null;
      if (key !== null && (key === "cookie" || CODE_SINK_KEYS.has(key))) return true;
    } else if (tok.kind === "str") {
      if (BLOCKED_REFLECT_PROPS.has(tok.value)) reflectName = true;
      if (
        depth < MAX_STRING_DEPTH &&
        STRING_CODE_HINTS.some((hint) => tok.value.includes(hint)) &&
        isBlockedAtDepth(tok.value, depth + 1)
      ) {
        return true;
      }
    }
  }
  return lookup && reflectName;
}

/**
 * The guard for code (depth 0) or a string literal's text read as code (depth 1 or more). In a string a bare
 * blocked global counts only when it is used as a value (`localStorage.getItem`), so prose such as
 * "No caches found" stays allowed.
 */
function isBlockedAtDepth(expression: string, depth: number): boolean {
  if (expression.length === 0) return false;
  const verdict = checkTokens(tokenizeJsForCookieGuard(expression), depth);
  return verdict.blocked;
}

function checkTokens(tokens: ReadonlyArray<EvalTok>, depth: number): EvaluateGuardVerdict {
  if (blocksWithoutAliases(tokens, depth)) return { blocked: true, reason: COOKIE_BLOCK_REASON };
  const inString = depth > 0;
  const aliases = collectSensitiveAliases(tokens);
  const sensitive = buildSensitiveTargetPrefix(tokens, aliases);
  const reflectStrs = buildStrPrefix(tokens, BLOCKED_REFLECT_PROPS);
  const chainHooks = {
    isBlockedAt: (pos: number, kind: HostKind) => isSensitiveHostMemberBlocked(tokens, pos, kind),
  };

  for (let i = 0; i < tokens.length; i += 1) {
    const tok = tokens[i] as EvalTok;
    const precededByDot = i > 0 && isDot(tokens[i - 1]);

    // 0. Container flow: walk the member/call/index chain from every expression start and check each step
    // (`[document].at(0).cookie`, `arr.slice(0, 1)[0].cookie`, `[window].pop().localStorage`).
    if (
      !precededByDot &&
      (tok.kind === "ident" || ((tok.kind === "lBracket" || tok.kind === "lParen") && !endsValue(tokens, i))) &&
      walkHostChain(tokens, i, tokens.length, aliases, chainHooks).blocked
    ) {
      return { blocked: true, reason: COOKIE_BLOCK_REASON };
    }

    // 1. Standalone blocked globals (not local object properties like `cfg.localStorage` or `{ localStorage: false }`).
    if (
      tok.kind === "ident" &&
      BLOCKED_GLOBALS.has(tok.value) &&
      !precededByDot &&
      tokens[i + 1]?.kind !== "colon" &&
      (!inString || ["dot", "optDot", "lBracket", "lParen"].includes(tokens[i + 1]?.kind ?? ""))
    ) {
      return { blocked: true, reason: COOKIE_BLOCK_REASON };
    }

    // 2. Dynamic code execution smuggling (`eval(...)`, `Function(...)`, `.constructor(...)`).
    if (tok.kind === "ident" && (tok.value === "eval" || tok.value === "Function") && !precededByDot) {
      if (tokens[i + 1]?.kind === "lParen") return { blocked: true, reason: COOKIE_BLOCK_REASON };
    }
    if (tok.kind === "ident" && tok.value === "constructor" && precededByDot && tokens[i + 1]?.kind === "lParen") {
      return { blocked: true, reason: COOKIE_BLOCK_REASON };
    }

    // 3. `with (...)` statement referencing any sensitive host/alias.
    if (tok.kind === "ident" && tok.value === "with" && !precededByDot && tokens[i + 1]?.kind === "lParen") {
      const wEnd = findMatchingParenEnd(tokens, i + 1);
      if (wEnd === -1 || sliceMentionsSensitiveTarget(sensitive, i + 2, wEnd - 1)) {
        return { blocked: true, reason: COOKIE_BLOCK_REASON };
      }
    }

    // 4. Global hosts, global aliases, and global-yielding properties (`.contentWindow`, `.defaultView`, etc.).
    if (
      tok.kind === "ident" &&
      ((!precededByDot && aliases.global.has(tok.value)) || (precededByDot && aliases.globalProps.has(tok.value)))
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
    if (tok.kind === "ident" && tok.value === "Storage" && !precededByDot) {
      if (matchesMemberInSet(tokens, i + 1, new Set(["prototype"]), true)) {
        return { blocked: true, reason: COOKIE_BLOCK_REASON };
      }
    }

    // 6. navigator / Navigator.prototype / nav aliases / navProps
    if (
      tok.kind === "ident" &&
      ((!precededByDot && aliases.nav.has(tok.value)) || (precededByDot && aliases.navProps.has(tok.value)))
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
      ((!precededByDot && aliases.perf.has(tok.value)) || (precededByDot && aliases.perfProps.has(tok.value)))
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
      ((!precededByDot && aliases.doc.has(tok.value)) || (precededByDot && aliases.docProps.has(tok.value)))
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
    if (tok.kind === "ident" && !precededByDot && tokens[i + 1]?.kind === "lParen") {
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
      !precededByDot &&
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
    if (tok.kind === "ident" && !precededByDot && tokens[i + 1]?.kind === "lBracket") {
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
          if (BLOCKED_GLOBAL_PROPS.has(cur.value)) sawGlobalBlocked = true;
          if (cur.value === "credentials") sawCredentials = true;
          if (BLOCKED_PERF_METHODS.has(cur.value)) sawPerf = true;
        }
      }
      const rhsEnd = findExprEnd(tokens, j + 2);
      const rhsKind = classifyHostExpr(tokens, j + 2, rhsEnd, aliases);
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
