// Indirect ways to a guarded value or to unchecked code, for evaluateGuard.ts: enumerating a window's or document's
// properties, wrapping a host in a Proxy the alias analysis cannot follow, and running script text the page parses
// (a dynamic <script>, document.write, inline handlers). Mirrors
// crates/goat2-host-screen/src/screen/tabs/cookie_guard/sinks.rs rule for rule.
import {
  classifySpreadableHost,
  endsValue,
  findExprEnd,
  findMatchingDelimEnd,
  findMatchingParenEnd,
  findOpeningDelim,
  isDot,
  isIdent,
  isTypeTested,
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
  // `({}).constructor` is `Object`.
  constructor: new Set(["entries", "values", "getOwnPropertyNames"]),
  // Its replacer sees every key and value.
  JSON: new Set(["stringify"]),
};
/** Methods that call the function they are read from. */
const FUNCTION_CALLERS: ReadonlySet<string> = new Set(["call", "apply", "bind"]);
/** Document calls that parse their text as HTML and run the scripts in it. */
const HTML_WRITERS: ReadonlySet<string> = new Set(["write", "writeln", "parseHTMLUnsafe"]);
/** HTML setters: a <script> in them stays inert, an inline handler runs. */
const HTML_SETTERS: ReadonlySet<string> = new Set(["innerHTML", "outerHTML", "srcdoc"]);
const HTML_SETTER_CALLS: ReadonlySet<string> = new Set(["insertAdjacentHTML", "setHTMLUnsafe"]);
/** Calls that name an attribute, and which argument holds the name. */
const ATTRIBUTE_NAMERS: ReadonlyMap<string, number> = new Map([
  ["setAttribute", 0], ["setAttributeNS", 1], ["createAttribute", 0], ["createAttributeNS", 1],
]);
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

/** Whether lower-case HTML spells a javascript: URL as the parser reads it: character references decoded, tabs and line breaks dropped. */
function namesScriptUrl(lower: string): boolean {
  const decoded = lower.replace(/&(?:#x([0-9a-f]+)|#([0-9]+)|(tab|newline|colon));?/g, (_match, hex?: string, dec?: string, name?: string) => {
    if (name !== undefined) return name === "colon" ? ":" : "";
    const code = hex !== undefined ? parseInt(hex, 16) : parseInt(dec as string, 10);
    return code < 128 ? String.fromCharCode(code).toLowerCase() : " ";
  });
  return decoded.replace(/[\t\n\r]/g, "").includes("javascript:");
}

/** Whether the function ending before next is called: `f(...)`, `f?.(...)`, or through `call`, `apply` or `bind`. */
export function callsFunction(tokens: ReadonlyArray<EvalTok>, next: number): boolean {
  return callParenAt(tokens, next) !== -1 || FUNCTION_CALLERS.has(matchSimpleMemberName(tokens, next)?.name ?? "");
}

/** Whether `x.constructor` ending before next runs text as `Function` does; a computed key may name a caller. */
export function callsConstructor(tokens: ReadonlyArray<EvalTok>, next: number): boolean {
  return callsFunction(tokens, next) || (tokens[skipOptDot(tokens, next)]?.kind === "lBracket" && matchSimpleMemberName(tokens, next) === null);
}

const HANDLER_LEADS = " \t\n\f\r/\"'";

/** Whether HTML text runs code once parsed: a script element, a nested document, a javascript: URL or an inline handler. */
export function hasActiveHtml(text: string): boolean {
  if (!text.includes("<")) return false;
  const lower = text.toLowerCase();
  if (lower.includes("<script") || lower.includes("srcdoc") || namesScriptUrl(lower)) return true;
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

/** Whether any operand of start..end (`a ? b : c`, `x = y`, `a || b`) is a window or a document. */
function holdsHost(tokens: ReadonlyArray<EvalTok>, start: number, end: number, aliases: SensitiveAliases): boolean {
  for (let at = start; at < end; ) {
    const stop = Math.min(findExprEnd(tokens, at), end);
    if (isHost(classifySpreadableHost(tokens, at, stop, aliases))) return true;
    // `document.querySelector('iframe').contentWindow`: a window or document reached through an unknown value.
    const last = tokens[stop - 1];
    if (stop - at > 2 && last?.kind === "ident" && isDot(tokens[stop - 2]) && (aliases.globalProps.has(last.value) || aliases.docProps.has(last.value))) return true;
    at = stop + 1;
  }
  return false;
}

/** Whether an argument of the call at paren (from index first on) is a window or a document; a call left open counts. */
function takesHost(tokens: ReadonlyArray<EvalTok>, paren: number, first: number, aliases: SensitiveAliases): boolean {
  const args = splitTopLevelArgs(tokens, paren);
  if (args === null) return true;
  return args.slice(first).some((arg) => holdsHost(tokens, arg.start, arg.end, aliases));
}


/** Prefix counts of the places where a window or a document stands as a value that is not just compared. */
function countHosts(tokens: ReadonlyArray<EvalTok>, aliases: SensitiveAliases): Int32Array {
  const prefix = new Int32Array(tokens.length + 1);
  const readsOn = (pos: number): boolean => isDot(tokens[pos]) || tokens[pos]?.kind === "lBracket" || tokens[pos]?.kind === "lParen";
  for (let i = 0; i < tokens.length; i += 1) {
    const tok = tokens[i] as EvalTok;
    const before = tokens[i - 1]?.kind;
    let host = false;
    if (isDot(tokens[i - 1])) {
      host = tok.kind === "ident" && (aliases.docProps.has(tok.value) || aliases.globalProps.has(tok.value)) && !readsOn(i + 1) && tokens[i + 1]?.kind !== "cmp";
    } else if (tok.kind === "ident" && !(tokens[i + 1]?.kind === "colon" && (before === "lBrace" || before === "comma"))) {
      const walk = walkHostChain(tokens, i, tokens.length, aliases);
      host = isHost(walk.kind) && !readsOn(walk.cur) && tokens[walk.cur]?.kind !== "cmp" && before !== "cmp";
    }
    prefix[i + 1] = (prefix[i] as number) + (host ? 1 : 0);
  }
  return prefix;
}

/** Whether JSON.stringify at paren hands a window or a document to a replacer, which sees every key and value in it. */
function stringifiesHost(tokens: ReadonlyArray<EvalTok>, paren: number, hosts: () => Int32Array): boolean {
  const args = splitTopLevelArgs(tokens, paren);
  if (args === null) return true;
  const [value, replacer] = args;
  if (value === undefined) return false;
  const spread = args.some((arg) => tokens[arg.start]?.kind === "dot");
  const inert = replacer === undefined || (replacer.end === replacer.start + 1 && (isIdent(tokens[replacer.start], "null") || isIdent(tokens[replacer.start], "undefined")));
  if (inert && !spread) return false;
  const end = spread ? (args[args.length - 1] ?? value).end : value.end;
  return (hosts()[end] as number) > (hosts()[value.start] as number);
}

/** How the Object or Reflect at i, ending before next, is used: to enumerate a host, as a value, or neither. */
function enumeratorUse(tokens: ReadonlyArray<EvalTok>, i: number, next: number, owner: string, aliases: SensitiveAliases, hosts: () => Int32Array): "host" | "value" | null {
  const member = matchSimpleMemberName(tokens, next);
  if (member === null) {
    // `Object[name]`, whatever stands before it.
    if (tokens[skipOptDot(tokens, next)]?.kind === "lBracket") return "value";
    if (owner === "constructor") return null;
    // `const { entries } = Object`, `const O = Object`; a call, a type test and a comparison read nothing.
    const before = tokens[i - 1]?.kind;
    if (tokens[next]?.kind === "colon") return before === "lBrace" || before === "comma" ? null : "value";
    if (callParenAt(tokens, next) !== -1 || isTypeTested(tokens, i, next)) return null;
    return before === "cmp" ? null : "value";
  }
  if (!ENUMERATORS[owner]?.has(member.name)) return null;
  const paren = callParenAt(tokens, member.next);
  if (paren !== -1 && owner === "JSON") return stringifiesHost(tokens, paren, hosts) ? "host" : null;
  // Object.assign(window, {...}) writes to the window; only its sources are read.
  if (paren !== -1) return takesHost(tokens, paren, member.name === "assign" ? 1 : 0, aliases) ? "host" : null;
  const caller = matchSimpleMemberName(tokens, member.next);
  const callerParen = caller !== null && FUNCTION_CALLERS.has(caller.name) ? callParenAt(tokens, caller.next) : -1;
  if (callerParen !== -1 && takesHost(tokens, callerParen, 0, aliases)) return "host";
  return "value";
}

/** Whether a window or a document stands anywhere in an argument, a group or an array: `e(window)`, `e(c ? window : 0)`. */
function handsOverHost(tokens: ReadonlyArray<EvalTok>, counts: Int32Array): boolean {
  return tokens.some((_tok, i) => {
    const opener = tokens[findOpeningDelim(tokens, i)]?.kind;
    return (counts[i + 1] as number) > (counts[i] as number) && (opener === "lParen" || opener === "lBracket") && !isIdent(tokens[i - 1], "typeof");
  });
}

/** Whether the object literal at open copies a window's own properties: `{ ...window }`. */
function spreadsWindow(tokens: ReadonlyArray<EvalTok>, open: number, aliases: SensitiveAliases): boolean {
  const end = findMatchingDelimEnd(tokens, open, "lBrace", "rBrace");
  if (end === -1) return false;
  return splitTopLevel(tokens, open + 1, end - 1).some(
    (seg) => tokens[seg.start]?.kind === "dot" && classifySpreadableHost(tokens, seg.start, seg.end, aliases) === "global",
  );
}

/** Whether what ends before next is a loop's target: `for (x.y of list)`. */
const isLoopTarget = (tokens: ReadonlyArray<EvalTok>, next: number): boolean => isIdent(tokens[next], "of") || isIdent(tokens[next], "in");

/** Per token: whether it opens a group that is assigned to, `[a.b] = list` or `({ c: a.b } = o)`, or one nested in it. */
function findPatterns(tokens: ReadonlyArray<EvalTok>): ReadonlyArray<boolean> {
  const patterns = new Array<boolean>(tokens.length).fill(false);
  for (let i = 0; i < tokens.length; i += 1) {
    const kind = tokens[i]?.kind;
    if (kind === "lParen") {
      // `[(a.b)] = list`; after a value or `=` the parenthesis is a call or a default.
      const before = tokens[i - 1]?.kind;
      const target = before === "lBracket" || before === "comma" || before === "colon" || before === "dot" || before === "lParen";
      patterns[i] = target && patterns[findOpeningDelim(tokens, i)] === true;
      continue;
    }
    if (kind !== "lBracket" && kind !== "lBrace") continue;
    const end = findMatchingDelimEnd(tokens, i, kind, kind === "lBracket" ? "rBracket" : "rBrace");
    patterns[i] = (end !== -1 && (tokens[end]?.kind === "eq" || isLoopTarget(tokens, end))) || patterns[findOpeningDelim(tokens, i)] === true;
  }
  return patterns;
}

/** Whether the member name ending before nameEnd is assigned to (`=`, `+=`, `||=`). */
function isAssigned(tokens: ReadonlyArray<EvalTok>, nameEnd: number): boolean {
  let next = nameEnd;
  // `(a.b) = x`.
  while (tokens[next]?.kind === "rParen") next += 1;
  if (isLoopTarget(tokens, next)) return true;
  const kinds = [0, 1, 2].map((step) => tokens[next + step]?.kind);
  if (kinds[0] === "eq") return true;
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
  if (isTypeTested(tokens, i, i + 1)) return false;
  return !(isIdent(before, "new") && tokens[i + 1]?.kind === "lParen");
}

/** Whether `eval` at i names a method being defined in an object literal, so no code runs. A class body is not told from a block. */
export function definesEvalMethod(tokens: ReadonlyArray<EvalTok>, i: number): boolean {
  if (tokens[i + 1]?.kind !== "lParen") return false;
  const close = findMatchingParenEnd(tokens, i + 1);
  if (close === -1 || tokens[close]?.kind !== "lBrace") return false;
  const open = findOpeningDelim(tokens, i);
  if (tokens[open]?.kind !== "lBrace") return false;
  // A block's `{ eval(x)` + line break + `{} }` reads the same; only a literal in value position is certain.
  const before = tokens[open - 1]?.kind;
  const separator = tokens[i - 1]?.kind;
  return (before === "eq" || before === "lParen" || before === "lBracket") && (separator === "lBrace" || separator === "comma");
}

/** Whether the callee ending before next is called with nothing but numbers and strings of plain arithmetic. */
export function takesOnlyArithmetic(tokens: ReadonlyArray<EvalTok>, next: number): boolean {
  const paren = callParenAt(tokens, next);
  const args = paren === -1 ? null : splitTopLevelArgs(tokens, paren);
  return (
    args !== null &&
    args.every((arg) => {
      const tok = tokens[arg.start];
      return arg.end === arg.start + 1 && (tok?.kind === "num" || (tok?.kind === "str" && /^[0-9 .+\-*/%()]*$/.test(tok.value)));
    })
  );
}

/** Whether code reaches a guarded value by enumeration or an untracked Proxy, or has the page run script text. */
export function reachesGuardedSink(tokens: ReadonlyArray<EvalTok>, aliases: SensitiveAliases): boolean {
  let enumeratorValue = false;
  let setsHtml = false;
  let namesHtmlKey = false;
  let assignsKeys = false;
  let hidesText = false;
  const patterns = findPatterns(tokens);
  let hostCounts: Int32Array | null = null;
  const hosts = (): Int32Array => (hostCounts ??= countHosts(tokens, aliases));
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
    }
    const word = wordAt(tokens, i);
    if (word === null) continue;
    // The position after the name: past the "]" of `x['name']`.
    const bracketed = kind === "str" && tokens[i - 1]?.kind === "lBracket" && tokens[i + 1]?.kind === "rBracket";
    const next = bracketed ? i + 2 : i + 1;
    if (kind === "str" && hasActiveHtml(word)) hidesText = true;
    if (TEXT_DECODERS.has(word)) hidesText = true;
    if (word === "assign") assignsKeys = true;
    if ((kind === "ident" || bracketed) && (word === "Object" || word === "Reflect" || word === "JSON" || word === "constructor")) {
      const use = enumeratorUse(tokens, i, next, word, aliases, hosts);
      if (use === "host") return true;
      // `map(JSON.stringify)` is common beside a call that takes the document, so only a direct call counts.
      if (use === "value" && word !== "JSON") enumeratorValue = true;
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
      // `[a.innerHTML] = list` writes it, `const { innerHTML } = a` reads it.
      const isMember = dotted || (bracketed && endsValue(tokens, i - 1));
      if (isAssigned(tokens, next) || (isMember && patterns[findOpeningDelim(tokens, i)] === true) || (kind === "str" && !bracketed && tokens[next]?.kind !== "colon")) setsHtml = true;
      // `{ innerHTML: ... }` is usually output; Object.assign can write it to an element.
      if (tokens[next]?.kind === "colon") namesHtmlKey = true;
    } else if (word === "execCommand") {
      const paren = callParenAt(tokens, next);
      const command = paren === -1 ? undefined : tokens[paren + 1];
      if (command?.kind !== "str" || tokens[paren + 2]?.kind === "plus" || command.value.toLowerCase() === "inserthtml") setsHtml = true;
    } else if (ATTRIBUTE_NAMERS.has(word)) {
      const paren = callParenAt(tokens, next);
      const args = paren === -1 ? null : splitTopLevelArgs(tokens, paren);
      const nameArg = args?.[ATTRIBUTE_NAMERS.get(word) as number];
      const name = nameArg !== undefined && nameArg.end === nameArg.start + 1 ? tokens[nameArg.start] : undefined;
      if (nameArg !== undefined && tokens[nameArg.start]?.kind === "dot") return true;
      if (name?.kind !== "str") setsHtml = true;
      else if (/^(?:on|srcdoc$)/i.test(name.value)) return true;
    } else if (kind === "ident" && dotted && aliases.docProps.has(word) && htmlWriterAt(next, "doc")) {
      return true;
    }
  }
  return (enumeratorValue && handsOverHost(tokens, hosts())) || ((setsHtml || (namesHtmlKey && assignsKeys)) && hidesText);
}
