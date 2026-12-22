// Indirect ways to a guarded value or to unchecked code, for evaluateGuard.ts: enumerating a window's or document's
// properties, wrapping a host in a Proxy the alias analysis cannot follow, and running script text the page parses
// (a dynamic <script>, document.write, inline handlers). Mirrors
// crates/goat2-host-screen/src/screen/tabs/cookie_guard/sinks.rs rule for rule.
import {
  classifyHostExpr,
  classifySpreadableHost,
  findMatchingDelimEnd,
  findMatchingParenEnd,
  findOpeningDelim,
  isDot,
  isIdent,
  matchSimpleMemberName,
  skipOptDot,
  splitTopLevel,
  splitTopLevelArgs,
  walkHostChain,
  type HostKind,
  type SensitiveAliases,
} from "./evaluateGuardAliases.ts";
import type { EvalTok } from "./evaluateGuardTokenizer.ts";

/** Methods that hand back a value's own property names or values, so a store is reached without being named. */
const ENUMERATORS: Readonly<Record<string, ReadonlySet<string>>> = {
  Object: new Set(["entries", "values", "getOwnPropertyNames", "assign"]),
  Reflect: new Set(["ownKeys"]),
};
const FUNCTION_CALLERS: ReadonlySet<string> = new Set(["call", "apply", "bind"]);
/** Document calls that parse their text as HTML and run the scripts in it. */
const HTML_WRITERS: ReadonlySet<string> = new Set(["write", "writeln", "parseHTMLUnsafe"]);
/** HTML setters: a <script> in them stays inert, an inline handler runs. */
const HTML_SETTERS: ReadonlySet<string> = new Set(["innerHTML", "outerHTML", "srcdoc"]);
const HTML_SETTER_CALLS: ReadonlySet<string> = new Set(["insertAdjacentHTML", "setHTMLUnsafe"]);
/** Decoders that can hide script text from the string checks. */
const TEXT_DECODERS: ReadonlySet<string> = new Set([
  "atob", "fromCharCode", "fromCodePoint", "decodeURIComponent", "decodeURI", "unescape", "TextDecoder",
]);

const isHost = (kind: HostKind | null): boolean => kind === "global" || kind === "doc";

/** The value of an identifier or string token, else null. */
function wordAt(tokens: ReadonlyArray<EvalTok>, pos: number): string | null {
  const tok = tokens[pos];
  return tok?.kind === "ident" || tok?.kind === "str" ? tok.value : null;
}

/** The "(" of a call whose callee ends just before pos (`f(` or `f?.(`), else -1. */
function callParenAt(tokens: ReadonlyArray<EvalTok>, pos: number): number {
  const p = skipOptDot(tokens, pos);
  return tokens[p]?.kind === "lParen" ? p : -1;
}

const HANDLER_LEADS = " \t\n\f\r/\"'";

/** Whether HTML text runs code once parsed: a script element, a nested document, a javascript: URL or an inline handler. */
export function hasActiveHtml(text: string): boolean {
  if (!text.includes("<")) return false;
  const lower = text.toLowerCase();
  if (lower.includes("<script") || lower.includes("srcdoc") || lower.includes("javascript:")) return true;
  for (let at = lower.indexOf("on", 1); at !== -1; at = lower.indexOf("on", at + 2)) {
    if (!HANDLER_LEADS.includes(lower[at - 1] as string)) continue;
    let p = at + 2;
    while (p < lower.length && lower.charCodeAt(p) >= 0x61 && lower.charCodeAt(p) <= 0x7a) p += 1;
    if (p === at + 2) continue;
    while (p < lower.length && " \t\n\f\r".includes(lower[p] as string)) p += 1;
    if (lower[p] === "=") return true;
  }
  return false;
}

/** Whether every argument of the call at paren is a constant string of inert HTML. */
function writesInertHtml(tokens: ReadonlyArray<EvalTok>, paren: number): boolean {
  const args = splitTopLevelArgs(tokens, paren);
  return (
    args !== null &&
    args.every((arg) => {
      const tok = tokens[arg.start];
      return arg.end === arg.start + 1 && tok?.kind === "str" && !hasActiveHtml(tok.value);
    })
  );
}

/**
 * Whether createElement / createElementNS ending before next is called with a constant tag other than script. A tag the
 * analysis cannot read, and the method taken as a value, count as a script.
 */
function createsInertElement(tokens: ReadonlyArray<EvalTok>, next: number, tagIndex: number): boolean {
  const paren = callParenAt(tokens, next);
  if (paren === -1) return false;
  const args = splitTopLevelArgs(tokens, paren);
  if (args === null) return false;
  const arg = args[tagIndex];
  if (arg === undefined) return true;
  const tok = tokens[arg.start];
  if (arg.end !== arg.start + 1 || tok?.kind !== "str") return false;
  const tag = tok.value.toLowerCase();
  return tag.slice(tag.lastIndexOf(":") + 1) !== "script";
}

/** Whether an argument of the call at paren (from index first on) is a window or a document; a call left open counts. */
function takesHost(tokens: ReadonlyArray<EvalTok>, paren: number, first: number, aliases: SensitiveAliases): boolean {
  const args = splitTopLevelArgs(tokens, paren);
  if (args === null) return true;
  return args.slice(first).some((arg) => isHost(classifySpreadableHost(tokens, arg.start, arg.end, aliases)));
}

/** How the Object or Reflect at i is used: an enumeration of a host, an enumerator taken as a value, or neither. */
function enumeratorUse(tokens: ReadonlyArray<EvalTok>, i: number, owner: string, aliases: SensitiveAliases): "host" | "value" | null {
  const member = matchSimpleMemberName(tokens, i + 1);
  if (member === null) {
    // `const { entries } = Object`, `const O = Object`, `Object[name]`; `Object(x)` and `x instanceof Object` read nothing.
    if (tokens[i + 1]?.kind === "colon" || callParenAt(tokens, i + 1) !== -1 || isIdent(tokens[i - 1], "instanceof")) return null;
    return "value";
  }
  if (!ENUMERATORS[owner]?.has(member.name)) return null;
  const paren = callParenAt(tokens, member.next);
  // Object.assign(window, {...}) writes to the window; only its sources are read.
  if (paren !== -1) return takesHost(tokens, paren, member.name === "assign" ? 1 : 0, aliases) ? "host" : null;
  const caller = matchSimpleMemberName(tokens, member.next);
  const callerParen = caller !== null && FUNCTION_CALLERS.has(caller.name) ? callParenAt(tokens, caller.next) : -1;
  if (callerParen !== -1 && takesHost(tokens, callerParen, 0, aliases)) return "host";
  return "value";
}

/** Whether a window or document stands alone as an argument or an array element: `e(window)`, `[window]`. */
function handsOverHost(tokens: ReadonlyArray<EvalTok>, i: number, aliases: SensitiveAliases): boolean {
  const before = tokens[i - 1]?.kind;
  if (before !== "lParen" && before !== "lBracket" && before !== "comma") return false;
  const walk = walkHostChain(tokens, i, tokens.length, aliases);
  const after = tokens[walk.cur]?.kind;
  return isHost(walk.kind) && (after === "rParen" || after === "rBracket" || after === "comma");
}

/** Whether the object literal at open copies a window's own properties: `{ ...window }`. */
function spreadsWindow(tokens: ReadonlyArray<EvalTok>, open: number, aliases: SensitiveAliases): boolean {
  const end = findMatchingDelimEnd(tokens, open, "lBrace", "rBrace");
  if (end === -1) return false;
  return splitTopLevel(tokens, open + 1, end - 1).some(
    (seg) => tokens[seg.start]?.kind === "dot" && classifySpreadableHost(tokens, seg.start, seg.end, aliases) === "global",
  );
}

/** Whether the member name ending before next is assigned to (`=`, `+=`, `||=`) or set as an object key. */
function isAssigned(tokens: ReadonlyArray<EvalTok>, next: number): boolean {
  const kinds = [0, 1, 2].map((step) => tokens[next + step]?.kind);
  if (kinds[0] === "colon") return true;
  if (kinds[0] === "eq") return kinds[1] !== "eq";
  if (kinds[0] === "plus") return kinds[1] === "eq";
  return kinds[0] === "other" && kinds[1] === "other" && kinds[2] === "eq";
}

/** Whether the Proxy at i is anything but `new Proxy(...)` (which the alias analysis follows) or a type test. */
function hidesProxy(tokens: ReadonlyArray<EvalTok>, i: number, aliases: SensitiveAliases): boolean {
  const before = tokens[i - 1];
  if (isDot(before) || before?.kind === "lBracket") {
    const host = tokens[i - 2];
    return host?.kind === "ident" && (aliases.global.has(host.value) || aliases.globalProps.has(host.value));
  }
  if (tokens[i]?.kind !== "ident" || tokens[i + 1]?.kind === "colon") return false;
  if (isIdent(before, "typeof") || isIdent(before, "instanceof")) return false;
  return !(isIdent(before, "new") && tokens[i + 1]?.kind === "lParen");
}

/** Whether `eval` at i names a method being defined in an object literal or a class body, so no code runs. */
export function definesEvalMethod(tokens: ReadonlyArray<EvalTok>, i: number): boolean {
  if (tokens[i + 1]?.kind !== "lParen") return false;
  const close = findMatchingParenEnd(tokens, i + 1);
  if (close === -1 || tokens[close]?.kind !== "lBrace") return false;
  const open = findOpeningDelim(tokens, i);
  if (tokens[open]?.kind !== "lBrace") return false;
  if (isIdent(tokens[open - 1], "class") || isIdent(tokens[open - 2], "class")) return true;
  // A block's `{ eval(x)` + line break + `{} }` reads the same; only a literal in value position is certain.
  const before = tokens[open - 1]?.kind;
  const separator = tokens[i - 1]?.kind;
  return (before === "eq" || before === "lParen" || before === "lBracket") && (separator === "lBrace" || separator === "comma");
}

/** The constant strings a member call `x.eval(...)` passes when every argument is a constant, else null. */
export function constantCallTexts(tokens: ReadonlyArray<EvalTok>, next: number): ReadonlyArray<string> | null {
  const paren = callParenAt(tokens, next);
  const args = paren === -1 ? null : splitTopLevelArgs(tokens, paren);
  if (args === null) return null;
  const texts: string[] = [];
  for (const arg of args) {
    const tok = tokens[arg.start];
    if (arg.end !== arg.start + 1) return null;
    if (tok?.kind === "str") texts.push(tok.value);
    else if (tok?.kind !== "num" && !(tok?.kind === "ident" && ["true", "false", "null"].includes(tok.value))) return null;
  }
  return texts;
}

/** Whether code reaches a guarded value by enumeration or an untracked Proxy, or has the page run script text. */
export function reachesGuardedSink(tokens: ReadonlyArray<EvalTok>, aliases: SensitiveAliases): boolean {
  let enumeratorValue = false;
  let hostHandedOver = false;
  let setsHtml = false;
  let hidesText = false;
  const htmlWriterAt = (pos: number, kind: HostKind): boolean => {
    const member = kind === "doc" ? matchSimpleMemberName(tokens, pos) : null;
    if (member === null || !HTML_WRITERS.has(member.name)) return false;
    const paren = callParenAt(tokens, member.next);
    return paren === -1 || !writesInertHtml(tokens, paren);
  };
  for (let i = 0; i < tokens.length; i += 1) {
    const kind = tokens[i]?.kind;
    const dotted = isDot(tokens[i - 1]);
    if (kind === "lBrace" && spreadsWindow(tokens, i, aliases)) return true;
    if (!dotted && (kind === "ident" || kind === "lBracket" || kind === "lParen")) {
      if (walkHostChain(tokens, i, tokens.length, aliases, { isBlockedAt: htmlWriterAt }).blocked) return true;
      if (!hostHandedOver) hostHandedOver = handsOverHost(tokens, i, aliases);
    }
    const word = wordAt(tokens, i);
    if (word === null) continue;
    // The position after the name: past the "]" of `x['name']`.
    const bracketed = kind === "str" && tokens[i - 1]?.kind === "lBracket" && tokens[i + 1]?.kind === "rBracket";
    const next = bracketed ? i + 2 : i + 1;
    if (kind === "str" && hasActiveHtml(word)) hidesText = true;
    if (TEXT_DECODERS.has(word)) hidesText = true;
    if (kind === "ident" && (word === "Object" || word === "Reflect")) {
      const use = enumeratorUse(tokens, i, word, aliases);
      if (use === "host") return true;
      if (use === "value") enumeratorValue = true;
    } else if (word === "Proxy") {
      if (hidesProxy(tokens, i, aliases)) return true;
    } else if (word === "createElement" || word === "createElementNS") {
      if (!createsInertElement(tokens, next, word === "createElement" ? 0 : 1)) return true;
    } else if (word === "createContextualFragment") {
      const paren = callParenAt(tokens, next);
      if (paren === -1 || !writesInertHtml(tokens, paren)) return true;
    } else if (HTML_SETTER_CALLS.has(word) || (HTML_WRITERS.has(word) && (dotted || bracketed))) {
      // A write on a value that is not known to be a document (`document.open().write(...)`) counts only with hidden text.
      setsHtml = true;
    } else if (HTML_SETTERS.has(word)) {
      if (isAssigned(tokens, next) || (kind === "str" && !bracketed)) setsHtml = true;
    } else if (word === "setAttribute" || word === "setAttributeNS") {
      const paren = callParenAt(tokens, next);
      const args = paren === -1 ? null : splitTopLevelArgs(tokens, paren);
      const nameArg = args?.[word === "setAttribute" ? 0 : 1];
      const name = nameArg !== undefined && nameArg.end === nameArg.start + 1 ? tokens[nameArg.start] : undefined;
      if (name?.kind !== "str") setsHtml = true;
      else if (/^(?:on|srcdoc$)/i.test(name.value)) return true;
    } else if (kind === "ident" && dotted && aliases.docProps.has(word) && htmlWriterAt(next, "doc")) {
      return true;
    }
  }
  return (enumeratorValue && hostHandedOver) || (setsHtml && hidesText);
}
