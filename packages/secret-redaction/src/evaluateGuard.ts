// Pre-execution fail-closed guard for browser evaluate() expressions (BD-216 / B3 / B4).
// Linear-time O(N) JS tokenizer + balanced-delimiter matcher (zero ReDoS) that prevents JS
// expressions from reading or modifying cookies, Web Storage, IndexedDB, Cache Storage,
// navigator.credentials, or performance resource entries, including comment-splitting,
// unicode/hex escapes, string concatenation, folded and dynamic template `${...}`
// interpolations, reflection, prototype lookup, and destructuring.

import { tokenizeJsForCookieGuard, type EvalTok } from "./evaluateGuardTokenizer.ts";

export type EvaluateGuardVerdict =
  | { readonly blocked: true; readonly reason: string }
  | { readonly blocked: false };

const COOKIE_BLOCK_REASON =
  "evaluate cannot read or modify browser cookies, storage, or credential APIs (document.cookie / cookieStore / localStorage / sessionStorage).";

const GLOBAL_HOSTS: ReadonlySet<string> = new Set(["window", "self", "globalThis", "top", "parent", "frames"]);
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
const DOC_PROTOTYPE_TARGETS: ReadonlySet<string> = new Set(["document", "Document", "HTMLDocument"]);
const SENSITIVE_PROTO_TARGETS: ReadonlySet<string> = new Set([
  "document",
  "Document",
  "HTMLDocument",
  "Storage",
  "Navigator",
  "Performance",
]);
const GET_PROTOTYPE_OF_METHODS: ReadonlySet<string> = new Set(["getPrototypeOf"]);
const GET_OWN_PROP_DESC_METHODS: ReadonlySet<string> = new Set(["getOwnPropertyDescriptor"]);
const GET_OWN_PROP_DESCS_METHODS: ReadonlySet<string> = new Set(["getOwnPropertyDescriptors"]);

type HostKind = "doc" | "global" | "nav" | "perf";

interface SensitiveAliases {
  readonly doc: Set<string>;
  readonly global: Set<string>;
  readonly nav: Set<string>;
  readonly perf: Set<string>;
  readonly docProps: Set<string>;
  readonly globalProps: Set<string>;
  readonly navProps: Set<string>;
  readonly perfProps: Set<string>;
}

function isDot(tok: EvalTok | undefined): boolean {
  return tok?.kind === "dot" || tok?.kind === "optDot";
}

function skipOptDot(tokens: ReadonlyArray<EvalTok>, pos: number): number {
  return tokens[pos]?.kind === "optDot" ? pos + 1 : pos;
}

function isIdent(tok: EvalTok | undefined, name: string): boolean {
  return tok?.kind === "ident" && tok.value === name;
}

function isStr(tok: EvalTok | undefined, value: string): boolean {
  return tok?.kind === "str" && tok.value === value;
}

function findMatchingDelimEnd(
  tokens: ReadonlyArray<EvalTok>,
  openPos: number,
  openKind: "lParen" | "lBracket" | "lBrace",
  closeKind: "rParen" | "rBracket" | "rBrace",
): number {
  if (tokens[openPos]?.kind !== openKind) return -1;
  let depth = 0;
  for (let i = openPos; i < tokens.length; i += 1) {
    const kind = tokens[i]?.kind;
    if (kind === openKind) depth += 1;
    else if (kind === closeKind) {
      depth -= 1;
      if (depth === 0) return i + 1;
    }
  }
  return -1;
}

function findMatchingParenEnd(tokens: ReadonlyArray<EvalTok>, openParen: number): number {
  return findMatchingDelimEnd(tokens, openParen, "lParen", "rParen");
}

function findMatchingBracketEnd(tokens: ReadonlyArray<EvalTok>, openBracket: number): number {
  return findMatchingDelimEnd(tokens, openBracket, "lBracket", "rBracket");
}

function splitTopLevelArgs(
  tokens: ReadonlyArray<EvalTok>,
  openParen: number,
): ReadonlyArray<{ readonly start: number; readonly end: number }> | null {
  const close = findMatchingParenEnd(tokens, openParen);
  if (close === -1) return null;
  const args: Array<{ readonly start: number; readonly end: number }> = [];
  let depth = 0;
  let segStart = openParen + 1;
  for (let i = openParen + 1; i < close - 1; i += 1) {
    const k = tokens[i]?.kind;
    if (k === "lParen" || k === "lBracket" || k === "lBrace") depth += 1;
    else if (k === "rParen" || k === "rBracket" || k === "rBrace") depth = Math.max(0, depth - 1);
    else if (k === "comma" && depth === 0) {
      args.push({ start: segStart, end: i });
      segStart = i + 1;
    }
  }
  if (segStart < close - 1) args.push({ start: segStart, end: close - 1 });
  return args;
}

function matchSimpleMemberName(tokens: ReadonlyArray<EvalTok>, pos: number): { readonly name: string; readonly next: number } | null {
  if (isDot(tokens[pos])) {
    const m = tokens[pos + 1];
    if (m?.kind === "ident") return { name: m.value, next: pos + 2 };
    return null;
  }
  const p = skipOptDot(tokens, pos);
  if (tokens[p]?.kind === "lBracket" && tokens[p + 1]?.kind === "str" && tokens[p + 2]?.kind === "rBracket") {
    return { name: (tokens[p + 1] as { readonly kind: "str"; readonly value: string }).value, next: p + 3 };
  }
  return null;
}

function classifyHostExpr(
  tokens: ReadonlyArray<EvalTok>,
  start: number,
  end: number,
  aliases: SensitiveAliases,
): HostKind | null {
  let pos = start;
  while (pos < end && tokens[pos]?.kind === "lParen") {
    const close = findMatchingParenEnd(tokens, pos);
    if (close !== -1 && close === end) {
      pos += 1;
      end -= 1;
      continue;
    }
    break;
  }
  if (pos >= end) return null;
  // Unwrap sequence expression `(0, document)` -> inspect last top-level comma segment
  let depth = 0;
  let lastComma = -1;
  for (let i = pos; i < end; i += 1) {
    const k = tokens[i]?.kind;
    if (k === "lParen" || k === "lBracket" || k === "lBrace") depth += 1;
    else if (k === "rParen" || k === "rBracket" || k === "rBrace") depth = Math.max(0, depth - 1);
    else if (k === "comma" && depth === 0) lastComma = i;
  }
  if (lastComma !== -1) return classifyHostExpr(tokens, lastComma + 1, end, aliases);

  const first = tokens[pos];
  let kind: HostKind | null = null;
  let cur = pos;
  if (first?.kind === "ident") {
    if (aliases.doc.has(first.value)) {
      kind = "doc";
      cur = pos + 1;
    } else if (aliases.global.has(first.value)) {
      kind = "global";
      cur = pos + 1;
    } else if (aliases.nav.has(first.value)) {
      kind = "nav";
      cur = pos + 1;
    } else if (aliases.perf.has(first.value)) {
      kind = "perf";
      cur = pos + 1;
    } else if (first.value === "Document" || first.value === "HTMLDocument") {
      const m = matchSimpleMemberName(tokens, pos + 1);
      if (m?.name === "prototype") {
        kind = "doc";
        cur = m.next;
      }
    } else if (first.value === "Navigator") {
      const m = matchSimpleMemberName(tokens, pos + 1);
      if (m?.name === "prototype") {
        kind = "nav";
        cur = m.next;
      }
    } else if (first.value === "Performance") {
      const m = matchSimpleMemberName(tokens, pos + 1);
      if (m?.name === "prototype") {
        kind = "perf";
        cur = m.next;
      }
    } else if (first.value === "Object" || first.value === "Reflect") {
      const protoParen = matchMethodAfter(tokens, pos + 1, GET_PROTOTYPE_OF_METHODS);
      if (protoParen !== -1) {
        const close = findMatchingParenEnd(tokens, protoParen);
        if (close !== -1 && close <= end) {
          const inner = classifyHostExpr(tokens, protoParen + 1, close - 1, aliases);
          if (inner !== null) {
            kind = inner;
            cur = close;
          } else if (sliceMentionsAnyIdent(tokens, protoParen + 1, close - 1, DOC_PROTOTYPE_TARGETS)) {
            kind = "doc";
            cur = close;
          }
        }
      }
    }
  }
  // Follow chained property accesses from `kind`, or tail `.ownerDocument` / `.contentWindow` on any chain.
  if (kind !== null) {
    while (cur < end) {
      const m = matchSimpleMemberName(tokens, cur);
      if (!m) return null;
      if (m.name === "__proto__") {
        cur = m.next;
      } else if (kind === "global" && m.name === "document") {
        kind = "doc";
        cur = m.next;
      } else if (kind === "global" && m.name === "navigator") {
        kind = "nav";
        cur = m.next;
      } else if (kind === "global" && m.name === "performance") {
        kind = "perf";
        cur = m.next;
      } else if (kind === "global" && GLOBAL_HOSTS.has(m.name)) {
        cur = m.next;
      } else if (aliases.docProps.has(m.name)) {
        kind = "doc";
        cur = m.next;
      } else if (aliases.globalProps.has(m.name)) {
        kind = "global";
        cur = m.next;
      } else if (aliases.navProps.has(m.name)) {
        kind = "nav";
        cur = m.next;
      } else if (aliases.perfProps.has(m.name)) {
        kind = "perf";
        cur = m.next;
      } else {
        return null;
      }
    }
    return kind;
  }
  // Check if expression ends with a known host-yielding property (e.g. `el.ownerDocument`, `iframe.contentWindow`).
  if (end >= pos + 2 && isDot(tokens[end - 2]) && tokens[end - 1]?.kind === "ident") {
    const tail = (tokens[end - 1] as { readonly kind: "ident"; readonly value: string }).value;
    if (aliases.docProps.has(tail)) return "doc";
    if (aliases.globalProps.has(tail)) return "global";
    if (aliases.navProps.has(tail)) return "nav";
    if (aliases.perfProps.has(tail)) return "perf";
  }
  return null;
}

function addAlias(aliases: SensitiveAliases, kind: HostKind, name: string, asProp: boolean): boolean {
  const target = asProp
    ? kind === "doc"
      ? aliases.docProps
      : kind === "global"
        ? aliases.globalProps
        : kind === "nav"
          ? aliases.navProps
          : aliases.perfProps
    : kind === "doc"
      ? aliases.doc
      : kind === "global"
        ? aliases.global
        : kind === "nav"
          ? aliases.nav
          : aliases.perf;
  if (target.has(name)) return false;
  target.add(name);
  return true;
}

function findExprEnd(tokens: ReadonlyArray<EvalTok>, start: number): number {
  let depth = 0;
  let i = start;
  while (i < tokens.length) {
    const k = tokens[i]?.kind;
    if (k === "lParen" || k === "lBracket" || k === "lBrace") depth += 1;
    else if (k === "rParen" || k === "rBracket" || k === "rBrace") {
      if (depth === 0) break;
      depth -= 1;
    } else if (depth === 0 && (k === "comma" || k === "other" || k === "colon" || k === "eq" || k === "arrow")) {
      break;
    }
    i += 1;
  }
  return i;
}

function collectParamIdents(tokens: ReadonlyArray<EvalTok>): ReadonlyArray<string> {
  const params: string[] = [];
  for (let i = 0; i < tokens.length; i += 1) {
    const tok = tokens[i];
    if (tok?.kind === "arrow") {
      if (i > 0 && tokens[i - 1]?.kind === "ident") {
        params.push((tokens[i - 1] as { readonly kind: "ident"; readonly value: string }).value);
      } else if (i > 0 && tokens[i - 1]?.kind === "rParen") {
        let depth = 1;
        let j = i - 2;
        while (j >= 0 && depth > 0) {
          if (tokens[j]?.kind === "rParen") depth += 1;
          else if (tokens[j]?.kind === "lParen") depth -= 1;
          else if (depth === 1 && tokens[j]?.kind === "ident") {
            params.push((tokens[j] as { readonly kind: "ident"; readonly value: string }).value);
          }
          j -= 1;
        }
      }
    } else if (isIdent(tok, "function")) {
      const pStart = tokens[i + 1]?.kind === "lParen" ? i + 1 : tokens[i + 2]?.kind === "lParen" ? i + 2 : -1;
      if (pStart !== -1) {
        const pEnd = findMatchingParenEnd(tokens, pStart);
        if (pEnd !== -1) {
          for (let j = pStart + 1; j < pEnd - 1; j += 1) {
            if (tokens[j]?.kind === "ident") {
              params.push((tokens[j] as { readonly kind: "ident"; readonly value: string }).value);
            }
          }
        }
      }
    }
  }
  return params;
}

function collectSensitiveAliases(tokens: ReadonlyArray<EvalTok>): SensitiveAliases {
  const aliases: SensitiveAliases = {
    doc: new Set(["document"]),
    global: new Set(GLOBAL_HOSTS),
    nav: new Set(["navigator"]),
    perf: new Set(["performance"]),
    docProps: new Set(["ownerDocument", "contentDocument"]),
    globalProps: new Set(["contentWindow", "defaultView", "opener"]),
    navProps: new Set(),
    perfProps: new Set(),
  };
  const fnParams = collectParamIdents(tokens);

  for (let pass = 0; pass < 6; pass += 1) {
    let changed = false;
    for (let i = 0; i < tokens.length; i += 1) {
      const tok = tokens[i] as EvalTok;
      // 1. Assignment: `x = <host>` or `.prop = <host>`
      if (tok.kind === "eq" && i > 0 && tokens[i - 1]?.kind === "ident") {
        const lhsName = (tokens[i - 1] as { readonly kind: "ident"; readonly value: string }).value;
        const asProp = i >= 2 && isDot(tokens[i - 2]);
        const rhsEnd = findExprEnd(tokens, i + 1);
        const kind = classifyHostExpr(tokens, i + 1, rhsEnd, aliases);
        if (kind !== null && addAlias(aliases, kind, lhsName, asProp)) changed = true;
      }
      // 2. Object literal property: `{ d: document }`
      if (tok.kind === "colon" && i > 0 && (tokens[i - 1]?.kind === "ident" || tokens[i - 1]?.kind === "str")) {
        const propName = (tokens[i - 1] as { readonly kind: "ident" | "str"; readonly value: string }).value;
        const rhsEnd = findExprEnd(tokens, i + 1);
        const kind = classifyHostExpr(tokens, i + 1, rhsEnd, aliases);
        if (kind !== null && addAlias(aliases, kind, propName, true)) changed = true;
      }
      // 3. Array destructuring: `[d] = [document]`
      if (tok.kind === "lBracket") {
        const bEnd = findMatchingBracketEnd(tokens, i);
        if (bEnd !== -1 && tokens[bEnd]?.kind === "eq" && tokens[bEnd + 1]?.kind === "lBracket") {
          const rhsEnd = findMatchingBracketEnd(tokens, bEnd + 1);
          if (rhsEnd !== -1) {
            const rhsKind = classifyHostExpr(tokens, bEnd + 2, rhsEnd - 1, aliases);
            if (rhsKind !== null) {
              for (let j = i + 1; j < bEnd - 1; j += 1) {
                if (tokens[j]?.kind === "ident") {
                  if (addAlias(aliases, rhsKind, (tokens[j] as { readonly kind: "ident"; readonly value: string }).value, false)) {
                    changed = true;
                  }
                }
              }
            }
          }
        }
      }
      // 4. Object destructuring aliasing: `const { document: d } = window`
      if (tok.kind === "lBrace") {
        const braceEnd = findMatchingDelimEnd(tokens, i, "lBrace", "rBrace");
        if (braceEnd !== -1 && tokens[braceEnd]?.kind === "eq") {
          const rhsEnd = findExprEnd(tokens, braceEnd + 1);
          const rhsKind = classifyHostExpr(tokens, braceEnd + 1, rhsEnd, aliases);
          if (rhsKind === "global") {
            for (let j = i + 1; j < braceEnd - 1; j += 1) {
              const keyTok = tokens[j];
              if (keyTok?.kind !== "ident" && keyTok?.kind !== "str") continue;
              const targetKind: HostKind | null =
                keyTok.value === "document"
                  ? "doc"
                  : keyTok.value === "navigator"
                    ? "nav"
                    : keyTok.value === "performance"
                      ? "perf"
                      : GLOBAL_HOSTS.has(keyTok.value)
                        ? "global"
                        : null;
              if (targetKind !== null && tokens[j + 1]?.kind === "colon" && tokens[j + 2]?.kind === "ident") {
                const aliasName = (tokens[j + 2] as { readonly kind: "ident"; readonly value: string }).value;
                if (addAlias(aliases, targetKind, aliasName, false)) changed = true;
              }
            }
          }
        }
      }
      // 5. Function/arrow call passing a sensitive host as argument: `((d) => d.cookie)(document)`
      if (tok.kind === "lParen" && fnParams.length > 0) {
        const args = splitTopLevelArgs(tokens, i);
        if (args) {
          for (const arg of args) {
            const kind = classifyHostExpr(tokens, arg.start, arg.end, aliases);
            if (kind !== null) {
              for (const p of fnParams) {
                if (addAlias(aliases, kind, p, false)) changed = true;
              }
            }
          }
        }
      }
    }
    if (!changed) break;
  }
  return aliases;
}

function sliceMentionsAnyIdent(
  tokens: ReadonlyArray<EvalTok>,
  start: number,
  end: number,
  targets: ReadonlySet<string>,
): boolean {
  for (let i = start; i < end; i += 1) {
    const tok = tokens[i];
    if (tok?.kind === "ident" && targets.has(tok.value)) return true;
  }
  return false;
}

function sliceMentionsSensitiveTarget(
  tokens: ReadonlyArray<EvalTok>,
  start: number,
  end: number,
  aliases: SensitiveAliases,
): boolean {
  for (let i = start; i < end; i += 1) {
    const tok = tokens[i];
    if (tok?.kind !== "ident") continue;
    if (
      SENSITIVE_PROTO_TARGETS.has(tok.value) ||
      aliases.doc.has(tok.value) ||
      aliases.global.has(tok.value) ||
      aliases.nav.has(tok.value) ||
      aliases.perf.has(tok.value) ||
      aliases.docProps.has(tok.value) ||
      aliases.globalProps.has(tok.value) ||
      aliases.navProps.has(tok.value) ||
      aliases.perfProps.has(tok.value)
    ) {
      return true;
    }
  }
  return false;
}

function sliceContainsAnyStr(
  tokens: ReadonlyArray<EvalTok>,
  start: number,
  end: number,
  targets: ReadonlySet<string>,
): boolean {
  for (let i = start; i < end; i += 1) {
    const tok = tokens[i];
    if (tok?.kind === "str" && targets.has(tok.value)) return true;
  }
  return false;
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

function matchMethodAfter(
  tokens: ReadonlyArray<EvalTok>,
  pos: number,
  names: ReadonlySet<string>,
): number {
  if (isDot(tokens[pos])) {
    const m = tokens[pos + 1];
    if (m?.kind === "ident" && names.has(m.value)) return pos + 2;
  }
  const p = skipOptDot(tokens, pos);
  if (tokens[p]?.kind === "lBracket") {
    const m = tokens[p + 1];
    if (m?.kind === "str" && names.has(m.value) && tokens[p + 2]?.kind === "rBracket") return p + 3;
  }
  return -1;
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
  if (typeof expression !== "string" || expression.length === 0) {
    return { blocked: false };
  }
  const tokens = tokenizeJsForCookieGuard(expression);
  const aliases = collectSensitiveAliases(tokens);

  for (let i = 0; i < tokens.length; i += 1) {
    const tok = tokens[i] as EvalTok;
    const precededByDot = i > 0 && isDot(tokens[i - 1]);

    // 1. Standalone blocked globals (not local object properties like `cfg.localStorage` or `{ localStorage: false }`).
    if (
      tok.kind === "ident" &&
      BLOCKED_GLOBALS.has(tok.value) &&
      !precededByDot &&
      tokens[i + 1]?.kind !== "colon"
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
      if (wEnd === -1 || sliceMentionsSensitiveTarget(tokens, i + 2, wEnd - 1, aliases)) {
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
          if (callEnd !== -1 && sliceMentionsSensitiveTarget(tokens, i + 1, close - 1, aliases)) {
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
          sliceMentionsSensitiveTarget(tokens, protoPos + 1, afterParen - 1, aliases) &&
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
        if (keyArg && sliceContainsAnyStr(tokens, keyArg.start, keyArg.end, BLOCKED_REFLECT_PROPS)) {
          return { blocked: true, reason: COOKIE_BLOCK_REASON };
        }
        if (
          targetArg &&
          sliceMentionsSensitiveTarget(tokens, targetArg.start, targetArg.end, aliases) &&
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
        if (keyArg && sliceContainsAnyStr(tokens, keyArg.start, keyArg.end, BLOCKED_REFLECT_PROPS)) {
          return { blocked: true, reason: COOKIE_BLOCK_REASON };
        }
        if (
          targetArg &&
          sliceMentionsSensitiveTarget(tokens, targetArg.start, targetArg.end, aliases) &&
          (!keyArg || !isSafeConstStringSlice(tokens, keyArg.start, keyArg.end, BLOCKED_REFLECT_PROPS))
        ) {
          return { blocked: true, reason: COOKIE_BLOCK_REASON };
        }
      }
      const descsPos = matchMethodAfter(tokens, i + 1, GET_OWN_PROP_DESCS_METHODS);
      if (descsPos !== -1) {
        const afterParen = findMatchingParenEnd(tokens, descsPos);
        if (afterParen === -1 || sliceMentionsSensitiveTarget(tokens, descsPos + 1, afterParen - 1, aliases)) {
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
    if (tok.kind === "lBrace") {
      let depth = 1;
      let sawCookie = false;
      let sawGlobalBlocked = false;
      let sawCredentials = false;
      let sawPerf = false;
      let sawDynamicOrRest = false;
      let j = i + 1;
      while (j < tokens.length && depth > 0) {
        const cur = tokens[j] as EvalTok;
        if (cur.kind === "lBrace") depth += 1;
        else if (cur.kind === "rBrace") {
          depth -= 1;
          if (depth === 0) break;
        } else if (cur.kind === "lBracket") {
          const bEnd = findMatchingBracketEnd(tokens, j);
          if (bEnd === -1 || !(bEnd === j + 3 && tokens[j + 1]?.kind === "str")) {
            sawDynamicOrRest = true;
          }
        } else if (cur.kind === "dot" && tokens[j + 1]?.kind === "dot" && tokens[j + 2]?.kind === "dot") {
          sawDynamicOrRest = true;
        } else if (cur.kind === "ident" || cur.kind === "str") {
          if (cur.value === "cookie") sawCookie = true;
          if (BLOCKED_GLOBAL_PROPS.has(cur.value)) sawGlobalBlocked = true;
          if (cur.value === "credentials") sawCredentials = true;
          if (BLOCKED_PERF_METHODS.has(cur.value)) sawPerf = true;
        }
        j += 1;
      }
      if (tokens[j]?.kind === "rBrace" && tokens[j + 1]?.kind === "eq") {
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
  }
  return { blocked: false };
}
