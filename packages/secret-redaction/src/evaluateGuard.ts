// Pre-execution fail-closed guard for browser evaluate() expressions (BD-216 / B3).
// Linear-time O(N) JS tokenizer + balanced-delimiter matcher (zero ReDoS) that prevents JS
// expressions from reading or modifying cookies via document.cookie or cookieStore, including
// comment-splitting, unicode/hex escapes, adjacent string concatenation, template `${...}`
// interpolations, nested-call reflection, prototype lookup, and string-keyed destructuring.

export type EvaluateGuardVerdict =
  | { readonly blocked: true; readonly reason: string }
  | { readonly blocked: false };

const COOKIE_BLOCK_REASON =
  "evaluate cannot read or modify browser cookies (document.cookie / cookieStore).";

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

function tokenizeJsForCookieGuard(expression: string): EvalTok[] {
  const raw: EvalTok[] = [];
  const len = expression.length;
  const templateBraceStack: number[] = [];
  let braceDepth = 0;
  let i = 0;

  const scanTemplateChunk = (isHead: boolean): void => {
    let buf = "";
    while (i < len) {
      const ch = expression[i] as string;
      if (ch === "\\" && i + 1 < len) {
        buf += ch + (expression[i + 1] as string);
        i += 2;
        continue;
      }
      if (ch === "$" && expression[i + 1] === "{") {
        // Interpolation opens: emit non-string boundary so inner expression tokens stand cleanly.
        raw.push({ kind: "other" });
        templateBraceStack.push(braceDepth);
        braceDepth += 1;
        i += 2;
        return;
      }
      i += 1;
      if (ch === "`") {
        if (isHead) {
          raw.push({ kind: "str", value: decodeJsEscapes(buf) });
        } else {
          raw.push({ kind: "other" });
        }
        return;
      }
      buf += ch;
    }
    raw.push({ kind: "other" });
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
      scanTemplateChunk(true);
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
        scanTemplateChunk(false);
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

  // Collapse adjacent string concatenations (`'coo' + 'kie'` -> `'cookie'`).
  const tokens: EvalTok[] = [];
  let idx = 0;
  while (idx < raw.length) {
    const cur = raw[idx] as EvalTok;
    if (cur.kind === "str") {
      let combined = cur.value;
      idx += 1;
      while (idx + 1 < raw.length && raw[idx]?.kind === "plus") {
        const rhs = raw[idx + 1];
        if (rhs?.kind === "str") {
          combined += rhs.value;
          idx += 2;
        } else {
          break;
        }
      }
      tokens.push({ kind: "str", value: combined });
    } else {
      tokens.push(cur);
      idx += 1;
    }
  }
  return tokens;
}

const GLOBAL_HOSTS: ReadonlySet<string> = new Set(["window", "self", "globalThis", "top", "parent"]);
const REFLECT_COOKIE_METHODS: ReadonlySet<string> = new Set(["get", "set", "getOwnPropertyDescriptor"]);
const DOC_PROTOTYPE_TARGETS: ReadonlySet<string> = new Set(["document", "Document", "HTMLDocument"]);
const GET_PROTOTYPE_OF_METHODS: ReadonlySet<string> = new Set(["getPrototypeOf"]);
const GET_OWN_PROP_DESC_METHODS: ReadonlySet<string> = new Set(["getOwnPropertyDescriptor"]);
const GET_OWN_PROP_DESCS_METHODS: ReadonlySet<string> = new Set(["getOwnPropertyDescriptors"]);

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

/** Finds the index right AFTER the matching `)` for `tokens[openParen] === lParen`, or -1. */
function findMatchingParenEnd(tokens: ReadonlyArray<EvalTok>, openParen: number): number {
  if (tokens[openParen]?.kind !== "lParen") return -1;
  let depth = 0;
  for (let i = openParen; i < tokens.length; i += 1) {
    const kind = tokens[i]?.kind;
    if (kind === "lParen") depth += 1;
    else if (kind === "rParen") {
      depth -= 1;
      if (depth === 0) return i + 1;
    }
  }
  return -1;
}

function parenArgsContainStr(tokens: ReadonlyArray<EvalTok>, openParen: number, target: string): boolean {
  const end = findMatchingParenEnd(tokens, openParen);
  if (end === -1) return false;
  for (let i = openParen + 1; i < end - 1; i += 1) {
    if (isStr(tokens[i], target)) return true;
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

function matchesCookieMemberAccess(tokens: ReadonlyArray<EvalTok>, pos: number): boolean {
  if (isDot(tokens[pos]) && isIdent(tokens[pos + 1], "cookie")) return true;
  const p = skipOptDot(tokens, pos);
  return tokens[p]?.kind === "lBracket" && isStr(tokens[p + 1], "cookie") && tokens[p + 2]?.kind === "rBracket";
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

/**
 * Checks whether a JS expression passed to browser `evaluate()` attempts to access or modify
 * browser cookies (`document.cookie` / `cookieStore`). Runs fail-closed before execution.
 */
export function checkBlockedEvaluateExpression(expression: string): EvaluateGuardVerdict {
  if (typeof expression !== "string" || expression.length === 0) {
    return { blocked: false };
  }
  const tokens = tokenizeJsForCookieGuard(expression);
  for (let i = 0; i < tokens.length; i += 1) {
    const tok = tokens[i] as EvalTok;

    // 1. cookieStore / window['cookieStore']
    if (tok.kind === "ident" && tok.value === "cookieStore") {
      return { blocked: true, reason: COOKIE_BLOCK_REASON };
    }
    if (tok.kind === "ident" && GLOBAL_HOSTS.has(tok.value)) {
      const p = skipOptDot(tokens, i + 1);
      if (tokens[p]?.kind === "lBracket" && isStr(tokens[p + 1], "cookieStore") && tokens[p + 2]?.kind === "rBracket") {
        return { blocked: true, reason: COOKIE_BLOCK_REASON };
      }
    }

    // 2. document.cookie / document['cookie'] / document.__proto__.cookie
    if (tok.kind === "ident" && tok.value === "document") {
      if (matchesCookieMemberAccess(tokens, i + 1)) {
        return { blocked: true, reason: COOKIE_BLOCK_REASON };
      }
      if (isDot(tokens[i + 1]) && isIdent(tokens[i + 2], "__proto__") && matchesCookieMemberAccess(tokens, i + 3)) {
        return { blocked: true, reason: COOKIE_BLOCK_REASON };
      }
    }

    // 3. Document.prototype.cookie / HTMLDocument.prototype['cookie']
    if (tok.kind === "ident" && (tok.value === "Document" || tok.value === "HTMLDocument")) {
      if (isDot(tokens[i + 1]) && isIdent(tokens[i + 2], "prototype") && matchesCookieMemberAccess(tokens, i + 3)) {
        return { blocked: true, reason: COOKIE_BLOCK_REASON };
      }
    }

    // 4. ['document'].cookie / ['document']['cookie']
    if (tok.kind === "lBracket" && isStr(tokens[i + 1], "document") && tokens[i + 2]?.kind === "rBracket") {
      if (matchesCookieMemberAccess(tokens, i + 3)) {
        return { blocked: true, reason: COOKIE_BLOCK_REASON };
      }
    }

    // 5. Object.getPrototypeOf(document).cookie / Reflect.getPrototypeOf(document)['cookie']
    if (tok.kind === "ident" && (tok.value === "Object" || tok.value === "Reflect")) {
      const protoPos = matchMethodAfter(tokens, i + 1, GET_PROTOTYPE_OF_METHODS);
      if (protoPos !== -1 && parenArgsContainAnyIdent(tokens, protoPos, DOC_PROTOTYPE_TARGETS)) {
        const afterParen = findMatchingParenEnd(tokens, protoPos);
        if (afterParen !== -1 && matchesCookieMemberAccess(tokens, afterParen)) {
          return { blocked: true, reason: COOKIE_BLOCK_REASON };
        }
      }
    }

    // 6. Reflect.get / Reflect.set / Reflect.getOwnPropertyDescriptor(..., 'cookie')
    if (tok.kind === "ident" && tok.value === "Reflect") {
      const openParen = matchMethodAfter(tokens, i + 1, REFLECT_COOKIE_METHODS);
      if (openParen !== -1 && parenArgsContainStr(tokens, openParen, "cookie")) {
        return { blocked: true, reason: COOKIE_BLOCK_REASON };
      }
    }

    // 7. Object.getOwnPropertyDescriptor(..., 'cookie') & Object.getOwnPropertyDescriptors(...document...)
    if (tok.kind === "ident" && tok.value === "Object") {
      const descParen = matchMethodAfter(tokens, i + 1, GET_OWN_PROP_DESC_METHODS);
      if (descParen !== -1 && parenArgsContainStr(tokens, descParen, "cookie")) {
        return { blocked: true, reason: COOKIE_BLOCK_REASON };
      }
      const descsParen = matchMethodAfter(tokens, i + 1, GET_OWN_PROP_DESCS_METHODS);
      if (descsParen !== -1 && parenArgsContainAnyIdent(tokens, descsParen, DOC_PROTOTYPE_TARGETS)) {
        return { blocked: true, reason: COOKIE_BLOCK_REASON };
      }
    }

    // 8. __lookupGetter__('cookie') / __lookupSetter__('cookie')
    if (tok.kind === "ident" && (tok.value === "__lookupGetter__" || tok.value === "__lookupSetter__")) {
      if (parenArgsContainStr(tokens, i + 1, "cookie")) {
        return { blocked: true, reason: COOKIE_BLOCK_REASON };
      }
    }

    // 9. Destructuring: const { cookie } = document, const { ['cookie']: c } = document, const { 'cookie': c } = document
    if (tok.kind === "lBrace") {
      let depth = 1;
      let sawCookie = false;
      let j = i + 1;
      while (j < tokens.length && depth > 0) {
        const cur = tokens[j] as EvalTok;
        if (cur.kind === "lBrace") depth += 1;
        else if (cur.kind === "rBrace") {
          depth -= 1;
          if (depth === 0) break;
        } else if ((cur.kind === "ident" || cur.kind === "str") && cur.value === "cookie") {
          sawCookie = true;
        }
        j += 1;
      }
      if (sawCookie && tokens[j]?.kind === "rBrace" && tokens[j + 1]?.kind === "eq") {
        if (isDocumentLikeRhs(tokens, j + 2)) {
          return { blocked: true, reason: COOKIE_BLOCK_REASON };
        }
      }
    }
  }
  return { blocked: false };
}
