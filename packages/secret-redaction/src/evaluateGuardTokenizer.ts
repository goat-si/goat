// Linear-time O(N) JS tokenizer with constant-template & string-concat folding for evaluateGuard.ts.

export type EvalTok =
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
        | "comma"
        | "colon"
        | "arrow"
        | "num"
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
  return (code >= 65 && code <= 90) || (code >= 97 && code <= 122) || ch === "_" || ch === "$";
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
            } else if (k + 1 < j && input[k]?.kind === "str" && input[k + 1]?.kind === "tmplExprEnd") {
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

/**
 * The tokens of an expression, and whether a `/` after `)` or `}` (division or a regular expression, depending on
 * the statement V8 parses) would, read as a regular expression, hide a quote, a backtick or a comment opener from this
 * tokenizer: such an expression is refused. Mirrors cookie_guard/tokenizer.rs.
 */
export interface Tokenized {
  readonly tokens: EvalTok[];
  readonly ambiguousRegex: boolean;
}

/** JS line terminators (ECMA-262 LineTerminator). */
const isLineTerminator = (ch: string | undefined): boolean =>
  ch === "\n" || ch === "\r" || ch === "\u2028" || ch === "\u2029";

/** JS white space and line terminators (every Unicode space and the BOM), plus U+0085 as Rust counts it. */
const isJsSpace = (ch: string): boolean => /[\s\u0085]/.test(ch);

/** Words after which a `/` starts a regular expression, not a division. */
const REGEX_AFTER_WORDS: ReadonlySet<string> = new Set([
  "return",
  "typeof",
  "void",
  "delete",
  "in",
  "of",
  "instanceof",
  "new",
  "case",
  "do",
  "else",
  "throw",
  "yield",
  "await",
]);

/** The end (past its flags) and body of a regular expression literal whose `/` is at `start`, or null when a line ends first. */
function scanRegex(expression: string, start: number): { readonly end: number; readonly body: string } | null {
  let j = start + 1;
  let inClass = false;
  let body = "";
  while (j < expression.length) {
    const c = expression[j] as string;
    if (isLineTerminator(c)) return null;
    if (c === "\\") {
      body += c;
      const next = expression[j + 1];
      if (next !== undefined) {
        if (isLineTerminator(next)) return null;
        body += next;
      }
      j += 2;
      continue;
    }
    if (c === "[") inClass = true;
    else if (c === "]") inClass = false;
    else if (c === "/" && !inClass) {
      j += 1;
      while (j < expression.length && isIdentPart(expression[j] as string)) j += 1;
      return { end: j, body };
    }
    body += c;
    j += 1;
  }
  return null;
}

export function tokenizeJsForCookieGuard(expression: string): Tokenized {
  const raw: EvalTok[] = [];
  const len = expression.length;
  const templateBraceStack: number[] = [];
  let braceDepth = 0;
  let i = 0;
  let ambiguousRegex = false;
  // Only white space and comments since the last line terminator (an HTML-like `-->` comment).
  let lineStart = true;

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

    if (isJsSpace(ch)) {
      if (isLineTerminator(ch)) lineStart = true;
      i += 1;
      continue;
    }
    // Single-line comments: `//`, the HTML-like `<!--` anywhere and `-->` at a line start (V8 reads both in a classic
    // script); each ends at any line terminator, U+2028 and U+2029 too.
    if ((ch === "/" && next === "/") || expression.startsWith("<!--", i) || (lineStart && expression.startsWith("-->", i))) {
      while (i < len && !isLineTerminator(expression[i])) i += 1;
      continue;
    }
    if (ch === "/" && next === "*") {
      i += 2;
      while (i + 1 < len && !(expression[i] === "*" && expression[i + 1] === "/")) {
        if (isLineTerminator(expression[i])) lineStart = true;
        i += 1;
      }
      i = Math.min(len, i + 2);
      continue;
    }
    lineStart = false;
    if (ch === "/") {
      const last = raw[raw.length - 1];
      const beforeLast = raw[raw.length - 2];
      const valueBefore =
        (last?.kind === "ident" &&
          (!REGEX_AFTER_WORDS.has(last.value) || beforeLast?.kind === "dot" || beforeLast?.kind === "optDot")) ||
        last?.kind === "num" ||
        last?.kind === "str" ||
        last?.kind === "rBracket" ||
        last?.kind === "tmplEnd";
      const ambiguous = last?.kind === "rParen" || last?.kind === "rBrace";
      if (!valueBefore) {
        const regex = scanRegex(expression, i);
        if (ambiguous) {
          // Read here as a division; a regular expression reading would hide text.
          if (regex !== null && (/['"`]/.test(regex.body) || regex.body.includes("/*") || regex.body.includes("//"))) {
            ambiguousRegex = true;
          }
        } else if (regex !== null) {
          raw.push({ kind: "other" });
          i = regex.end;
          continue;
        }
      }
      raw.push({ kind: "other" });
      i += 1;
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
    if (ch >= "0" && ch <= "9") {
      while (i < len) {
        const d = expression[i] ?? "";
        if ((d >= "0" && d <= "9") || d === "_") i += 1;
        else break;
      }
      raw.push({ kind: "num" });
      continue;
    }
    if (ch === "?" && next === ".") {
      raw.push({ kind: "optDot" });
      i += 2;
      continue;
    }
    if (ch === "=" && next === ">") {
      raw.push({ kind: "arrow" });
      i += 2;
      continue;
    }
    if ((ch === "=" || ch === "!" || ch === "<" || ch === ">") && next === "=") {
      i += expression[i + 2] === "=" ? 3 : 2;
      raw.push({ kind: "other" });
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
      case ",":
        raw.push({ kind: "comma" });
        break;
      case ":":
        raw.push({ kind: "colon" });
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
  return { tokens: collapseStringConcat(tokens).tokens, ambiguousRegex };
}
