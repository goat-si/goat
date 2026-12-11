// Pre-execution fail-closed guard for browser evaluate() expressions (BD-216 / B3 / B4).
// Linear-time O(N) JS tokenizer + balanced-delimiter matcher (zero ReDoS) that prevents JS
// expressions from reading or modifying cookies, Web Storage, IndexedDB, Cache Storage,
// navigator.credentials, or performance resource entries, including comment-splitting,
// unicode/hex escapes, string concatenation, folded and dynamic template `${...}`
// interpolations, reflection, prototype lookup, and destructuring.

export type EvaluateGuardVerdict =
  | { readonly blocked: true; readonly reason: string }
  | { readonly blocked: false };

const COOKIE_BLOCK_REASON =
  "evaluate cannot read or modify browser cookies, storage, or credential APIs (document.cookie / cookieStore / localStorage / sessionStorage).";

type EvalTok =
  | { readonly kind: "ident"; readonly value: string }
  | { readonly kind: "str"; readonly value: string }
  | {
      readonly kind:
        | "dot"
        | "optDot"
        | "lBracket"
        | "rBracket"
        | "lParen"
        | "rParen"
        | "lBrace"
        | "rBrace"
        | "eq"
        | "plus"
        | "tmplStart"
        | "tmplExprStart"
        | "tmplExprEnd"
        | "tmplEnd"
        | "other";
    };

function decodeJsEscapes(raw: string): string {
  return raw
    .replace(/\\u\{([0-9A-Fa-f]{1,6})\}/g, (match, hex: string) => {
      const cp = parseInt(hex, 16);
      return cp <= 0x10ffff ? String.fromCodePoint(cp) : match;
    })
    .replace(/\\u([0-9A-Fa-f]{4})/g, (_match, hex: string) => String.fromCharCode(parseInt(hex, 16)))
    .replace(/\\x([0-9A-Fa-f]{2})/g, (_match, hex: string) => String.fromCharCode(parseInt(hex, 16)));
}

function isIdentStart(ch: string): boolean {
  const code = ch.charCodeAt(0);
  return (
    (code >= 65 && code <= 90) ||
    (code >= 97 && code <= 122) ||
    ch === "_" ||
    ch === "$"
  );
}

function isIdentPart(ch: string): boolean {
  const code = ch.charCodeAt(0);
  return isIdentStart(ch) || (code >= 48 && code <= 57);
}

function collapseStringConcat(input: EvalTok[]): { readonly tokens: EvalTok[]; readonly changed: boolean } {
  const out: EvalTok[] = [];
  let changed = false;
  let idx = 0;
  while (idx < input.length) {
    const cur = input[idx] as EvalTok;
    if (cur.kind === "str") {
      let combined = cur.value;
      idx += 1;
      while (idx + 1 < input.length && input[idx]?.kind === "plus") {
        const rhs = input[idx + 1];
        if (rhs?.kind === "str") {
          combined += rhs.value;
          idx += 2;
          changed = true;
        } else {
          break;
        }
      }
      out.push({ kind: "str", value: combined });
    } else {
      out.push(cur);
      idx += 1;
    }
  }
  return { tokens: out, changed };
}

/** Folds innermost constant-only template literals (e.g. `` `${'coo'}kie` `` -> `"cookie"`). */
function foldConstantTemplates(input: EvalTok[]): { readonly tokens: EvalTok[]; readonly changed: boolean } {
  const out: EvalTok[] = [];
  let changed = false;
  let i = 0;
  while (i < input.length) {
    if (input[i]?.kind === "tmplStart") {
      // Find matching tmplEnd only if no nested tmplStart lies inside.
      let j = i + 1;
      let hasNested = false;
      while (j < input.length && input[j]?.kind !== "tmplEnd") {
        if (input[j]?.kind === "tmplStart") {
          hasNested = true;
          break;
        }
        j += 1;
      }
      if (!hasNested && j < input.length && input[j]?.kind === "tmplEnd") {
        let constant = true;
        let combined = "";
        let k = i + 1;
        while (k < j) {
          const tok = input[k] as EvalTok;
          if (tok.kind === "str") {
            combined += tok.value;
            k += 1;
          } else if (tok.kind === "tmplExprStart") {
            k += 1;
            if (k < j && input[k]?.kind === "tmplExprEnd") {
              k += 1;
            } else if (
              k + 1 < j &&
              input[k]?.kind === "str" &&
              input[k + 1]?.kind === "tmplExprEnd"
            ) {
              combined += (input[k] as { readonly kind: "str"; readonly value: string }).value;
              k += 2;
            } else {
              constant = false;
              break;
            }
          } else {
            constant = false;
            break;
          }
        }
        if (constant) {
          out.push({ kind: "str", value: combined });
          changed = true;
          i = j + 1;
          continue;
        }
      }
    }
    out.push(input[i] as EvalTok);
    i += 1;
  }
  return { tokens: out, changed };
}

function tokenizeJsForCookieGuard(expression: string): EvalTok[] {
  const raw: EvalTok[] = [];
  const len = expression.length;
  const templateBraceStack: number[] = [];
  let braceDepth = 0;
  let i = 0;

  const scanTemplateChunk = (): void => {
    let buf = "";
    while (i < len) {
      const ch = expression[i] as string;
      if (ch === "\\" && i + 1 < len) {
        buf += ch + (expression[i + 1] as string);
        i += 2;
        continue;
      }
      if (ch === "$" && expression[i + 1] === "{") {
        raw.push({ kind: "str", value: decodeJsEscapes(buf) });
        raw.push({ kind: "tmplExprStart" });
        templateBraceStack.push(braceDepth);
        braceDepth += 1;
        i += 2;
        return;
      }
      i += 1;
      if (ch === "`") {
        raw.push({ kind: "str", value: decodeJsEscapes(buf) });
        raw.push({ kind: "tmplEnd" });
        return;
      }
      buf += ch;
    }
    raw.push({ kind: "str", value: decodeJsEscapes(buf) });
    raw.push({ kind: "tmplEnd" });
  };

  while (i < len) {
    const ch = expression[i] as string;
    const next = expression[i + 1];

    if (ch === " " || ch === "\t" || ch === "\n" || ch === "\r" || ch === "\f" || ch === "\v") {
      i += 1;
      continue;
    }
    if (ch === "/" && next === "/") {
      i += 2;
      while (i < len && expression[i] !== "\n" && expression[i] !== "\r") i += 1;
      continue;
    }
    if (ch === "/" && next === "*") {
      i += 2;
      while (i + 1 < len && !(expression[i] === "*" && expression[i + 1] === "/")) i += 1;
      i = Math.min(len, i + 2);
      continue;
    }
    if (ch === "'" || ch === '"') {
      const quote = ch;
      i += 1;
      let buf = "";
      while (i < len) {
        const c = expression[i] as string;
        if (c === "\\" && i + 1 < len) {
          buf += c + (expression[i + 1] as string);
          i += 2;
          continue;
        }
        i += 1;
        if (c === quote) break;
        buf += c;
      }
      raw.push({ kind: "str", value: decodeJsEscapes(buf) });
      continue;
    }
    if (ch === "`") {
      i += 1;
      raw.push({ kind: "tmplStart" });
      scanTemplateChunk();
      continue;
    }
    if (ch === "{") {
      braceDepth += 1;
      raw.push({ kind: "lBrace" });
      i += 1;
      continue;
    }
    if (ch === "}") {
      if (
        templateBraceStack.length > 0 &&
        braceDepth > 0 &&
        templateBraceStack[templateBraceStack.length - 1] === braceDepth - 1
      ) {
        templateBraceStack.pop();
        braceDepth -= 1;
        i += 1;
        raw.push({ kind: "tmplExprEnd" });
        scanTemplateChunk();
        continue;
      }
      if (braceDepth > 0) braceDepth -= 1;
      raw.push({ kind: "rBrace" });
      i += 1;
      continue;
    }
    if (isIdentStart(ch) || ch === "\\") {
      let buf = "";
      while (i < len) {
        const c = expression[i] as string;
        if (c === "\\" && i + 1 < len && (expression[i + 1] === "u" || expression[i + 1] === "x")) {
          buf += c + (expression[i + 1] as string);
          i += 2;
          if (i < len && expression[i] === "{") {
            while (i < len && expression[i] !== "}") {
              buf += expression[i] as string;
              i += 1;
            }
            if (i < len) {
              buf += "}";
              i += 1;
            }
          }
          continue;
        }
        if (isIdentPart(c)) {
          buf += c;
          i += 1;
        } else {
          break;
        }
      }
      if (buf.length > 0) {
        raw.push({ kind: "ident", value: decodeJsEscapes(buf) });
      } else {
        i += 1;
        raw.push({ kind: "other" });
      }
      continue;
    }
    if (ch === "?" && next === ".") {
      raw.push({ kind: "optDot" });
      i += 2;
      continue;
    }
    switch (ch) {
      case ".":
        raw.push({ kind: "dot" });
        break;
      case "[":
        raw.push({ kind: "lBracket" });
        break;
      case "]":
        raw.push({ kind: "rBracket" });
        break;
      case "(":
        raw.push({ kind: "lParen" });
        break;
      case ")":
        raw.push({ kind: "rParen" });
        break;
      case "=":
        raw.push({ kind: "eq" });
        break;
      case "+":
        raw.push({ kind: "plus" });
        break;
      default:
        raw.push({ kind: "other" });
        break;
    }
    i += 1;
  }

  let tokens = raw;
  for (let pass = 0; pass < 8; pass += 1) {
    const c1 = collapseStringConcat(tokens);
    const c2 = foldConstantTemplates(c1.tokens);
    tokens = c2.tokens;
    if (!c1.changed && !c2.changed) break;
  }
  return collapseStringConcat(tokens).tokens;
}

const GLOBAL_HOSTS: ReadonlySet<string> = new Set(["window", "self", "globalThis", "top", "parent", "frames"]);
const BLOCKED_GLOBALS: ReadonlySet<string> = new Set([
  "cookieStore",
  "localStorage",
  "sessionStorage",
  "indexedDB",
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
const OBFUSCATED_KEY_IDENTS: ReadonlySet<string> = new Set(["fromCharCode", "fromCodePoint", "atob"]);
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
  openKind: "lParen" | "lBracket",
  closeKind: "rParen" | "rBracket",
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

function sliceHasDynamicKeyObfuscation(tokens: ReadonlyArray<EvalTok>, start: number, end: number): boolean {
  for (let i = start; i < end; i += 1) {
    const tok = tokens[i];
    if (tok?.kind === "tmplStart") return true;
    if (tok?.kind === "ident" && OBFUSCATED_KEY_IDENTS.has(tok.value)) return true;
  }
  return false;
}

function parenArgsContainAnyStr(
  tokens: ReadonlyArray<EvalTok>,
  openParen: number,
  targets: ReadonlySet<string>,
): boolean {
  const end = findMatchingParenEnd(tokens, openParen);
  if (end === -1) return false;
  for (let i = openParen + 1; i < end - 1; i += 1) {
    const tok = tokens[i];
    if (tok?.kind === "str" && targets.has(tok.value)) return true;
  }
  return false;
}

function parenArgsContainAnyIdent(
  tokens: ReadonlyArray<EvalTok>,
  openParen: number,
  targets: ReadonlySet<string>,
): boolean {
  const end = findMatchingParenEnd(tokens, openParen);
  if (end === -1) return false;
  for (let i = openParen + 1; i < end - 1; i += 1) {
    const tok = tokens[i];
    if (tok?.kind === "ident" && targets.has(tok.value)) return true;
  }
  return false;
}

function parenArgsHaveObfuscatedSensitiveLookup(tokens: ReadonlyArray<EvalTok>, openParen: number): boolean {
  const end = findMatchingParenEnd(tokens, openParen);
  if (end === -1) return false;
  return (
    (parenArgsContainAnyIdent(tokens, openParen, SENSITIVE_PROTO_TARGETS) ||
      parenArgsContainAnyIdent(tokens, openParen, GLOBAL_HOSTS)) &&
    sliceHasDynamicKeyObfuscation(tokens, openParen + 1, end - 1)
  );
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

function matchesMemberInSet(
  tokens: ReadonlyArray<EvalTok>,
  pos: number,
  names: ReadonlySet<string>,
  blockDynamicObfuscation: boolean,
): boolean {
  if (isDot(tokens[pos])) {
    const m = tokens[pos + 1];
    if (m?.kind === "ident" && names.has(m.value)) return true;
  }
  const p = skipOptDot(tokens, pos);
  if (tokens[p]?.kind !== "lBracket") return false;
  const end = findMatchingBracketEnd(tokens, p);
  if (end === -1) return blockDynamicObfuscation;
  if (end === p + 3 && tokens[p + 1]?.kind === "str") {
    return names.has((tokens[p + 1] as { readonly kind: "str"; readonly value: string }).value);
  }
  return blockDynamicObfuscation && sliceHasDynamicKeyObfuscation(tokens, p + 1, end - 1);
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

function isDocumentLikeRhs(tokens: ReadonlyArray<EvalTok>, rhs: number): boolean {
  const rhsTok = tokens[rhs];
  if (isIdent(rhsTok, "document")) return true;
  if (
    rhsTok?.kind === "ident" &&
    GLOBAL_HOSTS.has(rhsTok.value) &&
    isDot(tokens[rhs + 1]) &&
    isIdent(tokens[rhs + 2], "document")
  ) {
    return true;
  }
  if (
    (isIdent(rhsTok, "Document") || isIdent(rhsTok, "HTMLDocument")) &&
    isDot(tokens[rhs + 1]) &&
    isIdent(tokens[rhs + 2], "prototype")
  ) {
    return true;
  }
  if (isIdent(rhsTok, "Object") || isIdent(rhsTok, "Reflect")) {
    const protoParen = matchMethodAfter(tokens, rhs + 1, GET_PROTOTYPE_OF_METHODS);
    if (protoParen !== -1 && parenArgsContainAnyIdent(tokens, protoParen, DOC_PROTOTYPE_TARGETS)) {
      return true;
    }
  }
  return false;
}

function isGlobalLikeRhs(tokens: ReadonlyArray<EvalTok>, rhs: number): boolean {
  const tok = tokens[rhs];
  return tok?.kind === "ident" && GLOBAL_HOSTS.has(tok.value);
}

function isHostOrProtoRhs(tokens: ReadonlyArray<EvalTok>, rhs: number, instance: string, ctor: string): boolean {
  const tok = tokens[rhs];
  if (isIdent(tok, instance)) return true;
  if (
    tok?.kind === "ident" &&
    GLOBAL_HOSTS.has(tok.value) &&
    isDot(tokens[rhs + 1]) &&
    isIdent(tokens[rhs + 2], instance)
  ) {
    return true;
  }
  return isIdent(tok, ctor) && isDot(tokens[rhs + 1]) && isIdent(tokens[rhs + 2], "prototype");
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
  for (let i = 0; i < tokens.length; i += 1) {
    const tok = tokens[i] as EvalTok;

    // 1. Direct cookieStore / localStorage / sessionStorage / indexedDB / standalone caches
    if (tok.kind === "ident" && BLOCKED_GLOBALS.has(tok.value)) {
      return { blocked: true, reason: COOKIE_BLOCK_REASON };
    }
    if (tok.kind === "ident" && tok.value === "caches" && (i === 0 || !isDot(tokens[i - 1]))) {
      return { blocked: true, reason: COOKIE_BLOCK_REASON };
    }
    if (tok.kind === "ident" && GLOBAL_HOSTS.has(tok.value)) {
      if (matchesMemberInSet(tokens, i + 1, BLOCKED_GLOBAL_PROPS, true)) {
        return { blocked: true, reason: COOKIE_BLOCK_REASON };
      }
    }

    // 2. Storage.prototype
    if (tok.kind === "ident" && tok.value === "Storage") {
      if (
        (isDot(tokens[i + 1]) && isIdent(tokens[i + 2], "prototype")) ||
        (tokens[i + 1]?.kind === "lBracket" && isStr(tokens[i + 2], "prototype"))
      ) {
        return { blocked: true, reason: COOKIE_BLOCK_REASON };
      }
    }

    // 3. navigator.credentials / Navigator.prototype.credentials
    if (tok.kind === "ident" && tok.value === "navigator") {
      if (matchesMemberInSet(tokens, i + 1, new Set(["credentials"]), true)) {
        return { blocked: true, reason: COOKIE_BLOCK_REASON };
      }
    }
    if (tok.kind === "ident" && tok.value === "Navigator" && isDot(tokens[i + 1]) && isIdent(tokens[i + 2], "prototype")) {
      if (matchesMemberInSet(tokens, i + 3, new Set(["credentials"]), true)) {
        return { blocked: true, reason: COOKIE_BLOCK_REASON };
      }
    }

    // 4. performance.getEntries* / Performance.prototype.getEntries*
    if (tok.kind === "ident" && tok.value === "performance") {
      if (matchesMemberInSet(tokens, i + 1, BLOCKED_PERF_METHODS, true)) {
        return { blocked: true, reason: COOKIE_BLOCK_REASON };
      }
    }
    if (tok.kind === "ident" && tok.value === "Performance" && isDot(tokens[i + 1]) && isIdent(tokens[i + 2], "prototype")) {
      if (matchesMemberInSet(tokens, i + 3, BLOCKED_PERF_METHODS, true)) {
        return { blocked: true, reason: COOKIE_BLOCK_REASON };
      }
    }

    // 5. document.cookie / document['cookie'] / document[dynamic] / document.__proto__.cookie
    if (tok.kind === "ident" && tok.value === "document") {
      if (matchesDocumentSensitiveMemberAccess(tokens, i + 1)) {
        return { blocked: true, reason: COOKIE_BLOCK_REASON };
      }
      if (isDot(tokens[i + 1]) && isIdent(tokens[i + 2], "__proto__") && matchesDocumentSensitiveMemberAccess(tokens, i + 3)) {
        return { blocked: true, reason: COOKIE_BLOCK_REASON };
      }
    }

    // 6. Document.prototype.cookie / HTMLDocument.prototype[...]
    if (tok.kind === "ident" && (tok.value === "Document" || tok.value === "HTMLDocument")) {
      if (isDot(tokens[i + 1]) && isIdent(tokens[i + 2], "prototype") && matchesDocumentSensitiveMemberAccess(tokens, i + 3)) {
        return { blocked: true, reason: COOKIE_BLOCK_REASON };
      }
    }

    // 7. ['document'].cookie / ['document'][...]
    if (tok.kind === "lBracket" && isStr(tokens[i + 1], "document") && tokens[i + 2]?.kind === "rBracket") {
      if (matchesDocumentSensitiveMemberAccess(tokens, i + 3)) {
        return { blocked: true, reason: COOKIE_BLOCK_REASON };
      }
    }

    // 8. Object.getPrototypeOf(document)... / Reflect.getPrototypeOf(document)...
    if (tok.kind === "ident" && (tok.value === "Object" || tok.value === "Reflect")) {
      const protoPos = matchMethodAfter(tokens, i + 1, GET_PROTOTYPE_OF_METHODS);
      if (protoPos !== -1 && parenArgsContainAnyIdent(tokens, protoPos, DOC_PROTOTYPE_TARGETS)) {
        const afterParen = findMatchingParenEnd(tokens, protoPos);
        if (afterParen !== -1 && matchesDocumentSensitiveMemberAccess(tokens, afterParen)) {
          return { blocked: true, reason: COOKIE_BLOCK_REASON };
        }
      }
    }

    // 9. Reflect.get/set/getOwnPropertyDescriptor(..., 'cookie' | 'localStorage' | ...)
    if (tok.kind === "ident" && tok.value === "Reflect") {
      const parenPos = matchMethodAfter(tokens, i + 1, REFLECT_METHODS);
      if (
        parenPos !== -1 &&
        (parenArgsContainAnyStr(tokens, parenPos, BLOCKED_REFLECT_PROPS) ||
          parenArgsHaveObfuscatedSensitiveLookup(tokens, parenPos))
      ) {
        return { blocked: true, reason: COOKIE_BLOCK_REASON };
      }
    }

    // 10. Object.getOwnPropertyDescriptor(...) & Object.getOwnPropertyDescriptors(...)
    if (tok.kind === "ident" && tok.value === "Object") {
      const descPos = matchMethodAfter(tokens, i + 1, GET_OWN_PROP_DESC_METHODS);
      if (
        descPos !== -1 &&
        (parenArgsContainAnyStr(tokens, descPos, BLOCKED_REFLECT_PROPS) ||
          parenArgsHaveObfuscatedSensitiveLookup(tokens, descPos))
      ) {
        return { blocked: true, reason: COOKIE_BLOCK_REASON };
      }
      const descsPos = matchMethodAfter(tokens, i + 1, GET_OWN_PROP_DESCS_METHODS);
      if (descsPos !== -1 && parenArgsContainAnyIdent(tokens, descsPos, SENSITIVE_PROTO_TARGETS)) {
        return { blocked: true, reason: COOKIE_BLOCK_REASON };
      }
    }

    // 11. __lookupGetter__ / __lookupSetter__
    if (tok.kind === "ident" && (tok.value === "__lookupGetter__" || tok.value === "__lookupSetter__")) {
      if (
        parenArgsContainAnyStr(tokens, i + 1, BLOCKED_REFLECT_PROPS) ||
        (tokens[i + 1]?.kind === "lParen" &&
          (() => {
            const end = findMatchingParenEnd(tokens, i + 1);
            return end !== -1 && sliceHasDynamicKeyObfuscation(tokens, i + 2, end - 1);
          })())
      ) {
        return { blocked: true, reason: COOKIE_BLOCK_REASON };
      }
    }

    // 12. Object destructuring: const { cookie } = document, const { localStorage } = window, etc.
    if (tok.kind === "lBrace") {
      let depth = 1;
      let sawCookie = false;
      let sawGlobalBlocked = false;
      let sawCredentials = false;
      let sawPerf = false;
      let sawDynamicComputedKey = false;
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
            sawDynamicComputedKey = true;
          }
        } else if (cur.kind === "ident" || cur.kind === "str") {
          if (cur.value === "cookie") sawCookie = true;
          if (BLOCKED_GLOBAL_PROPS.has(cur.value)) sawGlobalBlocked = true;
          if (cur.value === "credentials") sawCredentials = true;
          if (BLOCKED_PERF_METHODS.has(cur.value)) sawPerf = true;
        }
        j += 1;
      }
      if (tokens[j]?.kind === "rBrace" && tokens[j + 1]?.kind === "eq") {
        const rhs = j + 2;
        if ((sawCookie || sawDynamicComputedKey) && isDocumentLikeRhs(tokens, rhs)) {
          return { blocked: true, reason: COOKIE_BLOCK_REASON };
        }
        if ((sawGlobalBlocked || sawDynamicComputedKey) && isGlobalLikeRhs(tokens, rhs)) {
          return { blocked: true, reason: COOKIE_BLOCK_REASON };
        }
        if ((sawCredentials || sawDynamicComputedKey) && isHostOrProtoRhs(tokens, rhs, "navigator", "Navigator")) {
          return { blocked: true, reason: COOKIE_BLOCK_REASON };
        }
        if ((sawPerf || sawDynamicComputedKey) && isHostOrProtoRhs(tokens, rhs, "performance", "Performance")) {
          return { blocked: true, reason: COOKIE_BLOCK_REASON };
        }
      }
    }
  }
  return { blocked: false };
}
