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
        | "semi"
        /** `==`, `!=`, `===`, `!==`, `<=` or `>=`. */
        | "cmp"
        /** The `#` of a private name. */
        | "hash"
        | "num"
        | "tmplStart"
        | "tmplExprStart"
        | "tmplExprEnd"
        | "tmplEnd"
        | "other";
    };

const SINGLE_ESCAPES: Readonly<Record<string, string>> = {
  b: "\b", f: "\f", n: "\n", r: "\r", t: "\t", v: "\v",
  // An escaped line break continues the string and adds nothing.
  "\n": "", "\r": "", "\r\n": "", "\u2028": "", "\u2029": "",
};
const JS_ESCAPE = /\\(?:u\{([0-9A-Fa-f]+)\}|u([0-9A-Fa-f]{4})|x([0-9A-Fa-f]{2})|([0-3][0-7]{0,2}|[4-7][0-7]?)|(\r\n|[\s\S]))/g;

/** The value of a string's source text, read once from left to right as V8 does: `\i` is `i` and `\143` is `c`. */
function decodeJsEscapes(raw: string): string {
  if (!raw.includes("\\")) return raw;
  return raw.replace(JS_ESCAPE, (match, braced?: string, four?: string, two?: string, octal?: string, single?: string) => {
    if (octal !== undefined) return String.fromCharCode(parseInt(octal, 8));
    if (single !== undefined) return SINGLE_ESCAPES[single] ?? single;
    const code = parseInt((braced ?? four ?? two) as string, 16);
    return code <= 0x10ffff ? String.fromCodePoint(code) : match;
  });
}

function isIdentStart(ch: string): boolean {
  const code = ch.charCodeAt(0);
  // Any non-ASCII character that is not white space (`é`, `℘`): V8 has no non-ASCII punctuators, so outside strings,
  // comments and regular expressions such a character is a name or a syntax error.
  return (code >= 65 && code <= 90) || (code >= 97 && code <= 122) || ch === "_" || ch === "$" || (code > 0x7f && !isJsSpace(ch));
}

function isIdentPart(ch: string): boolean {
  const code = ch.charCodeAt(0);
  return isIdentStart(ch) || (code >= 48 && code <= 57);
}

/** Regular expression flags and number parts: ASCII letters, digits, `_` and `$` (as cookie_guard/tokenizer.rs). */
function isAsciiWordPart(ch: string | undefined): boolean {
  return ch !== undefined && /^[A-Za-z0-9_$]$/.test(ch);
}

function collapseStringConcat(input: EvalTok[]): { readonly tokens: EvalTok[]; readonly changed: boolean } {
  const out: EvalTok[] = [];
  let changed = false;
  let idx = 0;
  while (idx < input.length) {
    const cur = input[idx] as EvalTok;
    if (cur.kind === "str") {
      const combined = [cur.value];
      idx += 1;
      while (idx + 1 < input.length && input[idx]?.kind === "plus") {
        const rhs = input[idx + 1];
        if (rhs?.kind === "str") {
          combined.push(rhs.value);
          idx += 2;
          changed = true;
        } else {
          break;
        }
      }
      out.push({ kind: "str", value: combined.join("") });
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
        const combined: string[] = [];
        let k = i + 1;
        while (k < j) {
          const tok = input[k] as EvalTok;
          if (tok.kind === "str") {
            combined.push(tok.value);
            k += 1;
          } else if (tok.kind === "tmplExprStart") {
            k += 1;
            if (k < j && input[k]?.kind === "tmplExprEnd") {
              k += 1;
            } else if (k + 1 < j && input[k]?.kind === "str" && input[k + 1]?.kind === "tmplExprEnd") {
              combined.push((input[k] as { readonly kind: "str"; readonly value: string }).value);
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
          out.push({ kind: "str", value: combined.join("") });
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

export interface RegexBody {
  readonly text: string;
  /**
   * Whether the literal opens where V8 can only read an operand (after an operator, an opening bracket, `return` or at the
   * start), so its body is a pattern and never runs.
   */
  readonly onlyOperand: boolean;
}

/**
 * The tokens of an expression, and whether a `/` V8 may read as division or as a regular expression (after `}`, an `if`
 * head's `)`, a postfix `++`, `of`, ...) would, read as a regular expression, hide a quote, a backtick, a brace or a
 * comment opener from this tokenizer, or the regular-expression scans ran out of budget: such an expression is refused.
 * `regexBodies` are the bodies of the regular expressions read in operand position: should V8 read a division there
 * (a token this tokenizer misreads), the body is code, so the guard judges it as code too. Mirrors
 * cookie_guard/tokenizer.rs.
 */
export interface Tokenized {
  readonly tokens: EvalTok[];
  readonly ambiguousRegex: boolean;
  readonly regexBodies: RegexBody[];
  /** Whether a tagged template holds an escape: its tag can use the raw text or the decoded one, so both are judged. */
  readonly rawTagsDiffer: boolean;
}

/** Whether a template after this token may have a tag; a keyword before it counts too, which only costs a second look. */
const mayBeTag = (tok: EvalTok | undefined): boolean =>
  tok?.kind === "ident" || tok?.kind === "rParen" || tok?.kind === "rBracket" || tok?.kind === "rBrace" || tok?.kind === "str" || tok?.kind === "tmplEnd";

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
  "instanceof",
  "new",
  "case",
  "do",
  "else",
  "throw",
  "extends",
]);
/** Words that are keywords or plain names depending on context (`var of = 1; of / 2`): a `/` after one is ambiguous. */
const AMBIGUOUS_WORDS: ReadonlySet<string> = new Set(["of", "await", "yield"]);
/** Words whose `(...)` head may be followed by a regular expression statement (`if (x) /re/`). */
const CONTROL_HEAD_WORDS: ReadonlySet<string> = new Set(["if", "while", "for", "with"]);
/**
 * ASCII characters lexed as operators (the `other` tokens after which a `/` starts an operand). Any other character left
 * over (`#`, `@`, a lone backslash, a control character) makes a `/` after it ambiguous.
 */
const OPERATOR_CHARS = ";!&|?*%^~<>-";

/** What a regular-expression read from a `/` found: a literal (the index past its flags, and its body), not one (a line ended first), or the scan budget ran out. */
type RegexScan =
  | { readonly kind: "literal"; readonly end: number; readonly body: string }
  | { readonly kind: "notRegex" }
  | { readonly kind: "exhausted" };

/** Reads a regular expression literal whose `/` is at `start`, spending `budget` per character so the scans of one expression stay linear. */
function scanRegex(expression: string, start: number, budget: { left: number }): RegexScan {
  let j = start + 1;
  let inClass = false;
  while (j < expression.length) {
    if (budget.left === 0) return { kind: "exhausted" };
    budget.left -= 1;
    const c = expression[j] as string;
    if (isLineTerminator(c)) return { kind: "notRegex" };
    if (c === "\\") {
      if (isLineTerminator(expression[j + 1])) return { kind: "notRegex" };
      j += 2;
      continue;
    }
    if (c === "[") inClass = true;
    else if (c === "]") inClass = false;
    else if (c === "/" && !inClass) {
      const body = expression.slice(start + 1, j);
      j += 1;
      while (j < expression.length && isAsciiWordPart(expression[j])) j += 1;
      return { kind: "literal", end: j, body };
    }
    j += 1;
  }
  return { kind: "notRegex" };
}

/** With rawTags, a tagged template reads as its raw text, as `String.raw` gives it. */
export function tokenizeJsForCookieGuard(expression: string, rawTags = false): Tokenized {
  const raw: EvalTok[] = [];
  const len = expression.length;
  const templateBraceStack: number[] = [];
  // Per template open in a substitution: whether it may have a tag.
  const templateTags: boolean[] = [];
  let rawTagsDiffer = false;
  let braceDepth = 0;
  let i = 0;
  let ambiguousRegex = false;
  const regexBodies: RegexBody[] = [];
  const budget = { left: len * 4 + 4096 };
  // The raw token index of the last regular expression literal (a `/` after one is a division).
  let lastRegex: number | null = null;
  // The raw token index of the last `++` / `--` (postfix: division; prefix before `/`: invalid).
  let lastIncdec: number | null = null;
  // The raw token index of the last character this tokenizer does not know (`#`, `@`, ...).
  let lastUnknown: number | null = null;
  // Per open `(`: whether it opens an `if` / `while` / `for` / `with` head; and for the last `)`.
  const parenHeads: boolean[] = [];
  let lastRparenHead = false;
  // Only white space and comments since the last line terminator (an HTML-like `-->` comment).
  let lineStart = true;

  // A template chunk is the source text up to its substitution start or closing backtick (escape pairs kept as written).
  const scanTemplateChunk = (tagged: boolean): void => {
    const start = i;
    const pushText = (end: number): void => {
      const text = expression.slice(start, end);
      if (tagged && text.includes("\\")) rawTagsDiffer = true;
      raw.push({ kind: "str", value: tagged && rawTags ? text : decodeJsEscapes(text) });
    };
    while (i < len) {
      const ch = expression[i] as string;
      if (ch === "\\" && i + 1 < len) {
        i += 2;
        continue;
      }
      if (ch === "$" && expression[i + 1] === "{") {
        pushText(i);
        raw.push({ kind: "tmplExprStart" });
        templateBraceStack.push(braceDepth);
        templateTags.push(tagged);
        braceDepth += 1;
        i += 2;
        return;
      }
      i += 1;
      if (ch === "`") {
        pushText(i - 1);
        raw.push({ kind: "tmplEnd" });
        return;
      }
    }
    pushText(i);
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
      const lastIndex = raw.length - 1;
      const last = raw[lastIndex];
      const beforeLast = raw[lastIndex - 1];
      const dotted = beforeLast?.kind === "dot" || beforeLast?.kind === "optDot";
      // Division, regular expression, or either (V8 decides by a grammar this tokenizer lacks).
      let operand = false;
      let ambiguous = false;
      if (lastRegex === lastIndex) {
        // A division after a regular expression literal.
      } else if (lastIncdec === lastIndex || lastUnknown === lastIndex) {
        ambiguous = true;
      } else if (last?.kind === "ident" && !dotted) {
        if (AMBIGUOUS_WORDS.has(last.value)) ambiguous = true;
        else operand = REGEX_AFTER_WORDS.has(last.value);
      } else if (last?.kind === "rParen") {
        ambiguous = lastRparenHead;
      } else if (last?.kind === "rBrace") {
        ambiguous = true;
      } else if (
        last?.kind !== "ident" &&
        last?.kind !== "num" &&
        last?.kind !== "str" &&
        last?.kind !== "rBracket" &&
        last?.kind !== "tmplEnd"
      ) {
        operand = true;
      }
      if (operand || ambiguous) {
        const scan = scanRegex(expression, i, budget);
        if (scan.kind === "exhausted") {
          ambiguousRegex = true;
        } else if (scan.kind === "literal" && operand) {
          // `1./x/1` divides, and a keyword the list above misjudges might.
          const onlyOperand = last?.kind === "ident" ? last.value === "return" : last?.kind !== "dot" && last?.kind !== "optDot";
          raw.push({ kind: "other" });
          lastRegex = raw.length - 1;
          regexBodies.push({ text: scan.body, onlyOperand });
          i = scan.end;
          continue;
        } else if (
          scan.kind === "literal" &&
          (/['"`{}]/.test(scan.body) || scan.body.includes("/*") || scan.body.includes("//") || scan.body.includes("<!--"))
        ) {
          // Read here as a division; a regular expression reading would hide text.
          ambiguousRegex = true;
        }
        // An operand `/` with no closing `/` on its line: V8 refuses it, unless the `/` is in fact a division, so the
        // rest is read as code.
      }
      raw.push({ kind: "other" });
      i += 1;
      continue;
    }
    if (ch === "(") {
      // A keyword read as a word (not a member such as `a.if`); `for await (` is a head too.
      const wordAt = (back: number): string | null => {
        const at = raw.length - back;
        const tok = raw[at];
        const dotted = raw[at - 1]?.kind === "dot" || raw[at - 1]?.kind === "optDot";
        return tok?.kind === "ident" && !dotted ? tok.value : null;
      };
      const word = wordAt(1);
      parenHeads.push((word !== null && CONTROL_HEAD_WORDS.has(word)) || (word === "await" && wordAt(2) === "for"));
      raw.push({ kind: "lParen" });
      i += 1;
      continue;
    }
    if (ch === ")") {
      // An unbalanced `)` may close anything: ambiguous.
      lastRparenHead = parenHeads.pop() ?? true;
      raw.push({ kind: "rParen" });
      i += 1;
      continue;
    }
    if (ch === "'" || ch === '"') {
      const quote = ch;
      i += 1;
      // The literal's source text up to its closing quote (escape pairs kept as written), or to the end when unclosed.
      const start = i;
      let end = -1;
      while (i < len) {
        const c = expression[i] as string;
        if (c === "\\" && i + 1 < len) {
          i += 2;
          continue;
        }
        i += 1;
        if (c === quote) {
          end = i - 1;
          break;
        }
      }
      raw.push({ kind: "str", value: decodeJsEscapes(expression.slice(start, end === -1 ? i : end)) });
      continue;
    }
    if (ch === "`") {
      i += 1;
      const tagged = mayBeTag(raw[raw.length - 1]);
      raw.push({ kind: "tmplStart" });
      scanTemplateChunk(tagged);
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
        scanTemplateChunk(templateTags.pop() ?? true);
        continue;
      }
      if (braceDepth > 0) braceDepth -= 1;
      raw.push({ kind: "rBrace" });
      i += 1;
      continue;
    }
    if (isIdentStart(ch) || ch === "\\") {
      // The identifier's source text, \u and \x escapes (with their braces) kept as written: one slice.
      const start = i;
      while (i < len) {
        const c = expression[i] as string;
        if (c === "\\" && i + 1 < len && (expression[i + 1] === "u" || expression[i + 1] === "x")) {
          i += 2;
          if (i < len && expression[i] === "{") {
            while (i < len && expression[i] !== "}") i += 1;
            if (i < len) i += 1;
          }
          continue;
        }
        if (isIdentPart(c)) {
          i += 1;
        } else {
          break;
        }
      }
      if (i > start) {
        raw.push({ kind: "ident", value: decodeJsEscapes(expression.slice(start, i)) });
      } else {
        i += 1;
        raw.push({ kind: "other" });
        lastUnknown = raw.length - 1;
      }
      continue;
    }
    if (ch >= "0" && ch <= "9") {
      // One number: digits, hex, exponents, a BigInt `n`, and one fraction dot (`1.` too).
      while (i < len && isAsciiWordPart(expression[i]) && expression[i] !== "$") i += 1;
      if (expression[i] === "." && expression[i + 1] !== ".") {
        i += 1;
        while (i < len && isAsciiWordPart(expression[i]) && expression[i] !== "$") i += 1;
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
    // `++` / `--` as one token, so a postfix one is known even with a comment before a `/`.
    if ((ch === "+" || ch === "-") && next === ch) {
      raw.push({ kind: "other" });
      lastIncdec = raw.length - 1;
      i += 2;
      continue;
    }
    if ((ch === "=" || ch === "!" || ch === "<" || ch === ">") && next === "=") {
      i += expression[i + 2] === "=" ? 3 : 2;
      raw.push({ kind: "cmp" });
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
      case ";":
        raw.push({ kind: "semi" });
        break;
      case "#":
        lastUnknown = raw.length;
        raw.push({ kind: "hash" });
        break;
      default:
        if (!OPERATOR_CHARS.includes(ch)) lastUnknown = raw.length;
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
  return { tokens: collapseStringConcat(tokens).tokens, ambiguousRegex, regexBodies, rawTagsDiffer };
}
