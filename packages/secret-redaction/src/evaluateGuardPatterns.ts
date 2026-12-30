// Destructuring rules of the evaluate guard: a pattern reads a window, document, navigator or performance object as
// surely as a member does, so `(({[key]: value}) => value)(window)` is judged like `window[key]`. Mirrors
// crates/goat2-host-screen/src/screen/tabs/cookie_guard/patterns.rs rule for rule.
import {
  classifyExprAt,
  findMatchingBracketEnd,
  findMatchingDelimEnd,
  findMatchingParenEnd,
  findOpeningDelim,
  isDot,
  isSpread,
  walkHostChain,
  type SensitiveAliases,
} from "./evaluateGuardAliases.ts";
import { atKey, constBracketKey, identAt, operandEnd, standsAlone, type Counts, type Toks } from "./evaluateGuardHostAccess.ts";
import { isHostProp, WINDOW_KEYS } from "./evaluateGuardHostMembers.ts";

export const BLOCKED_GLOBAL_PROPS: ReadonlySet<string> = new Set(["cookieStore", "localStorage", "sessionStorage", "indexedDB", "caches"]);
export const BLOCKED_PERF_METHODS: ReadonlySet<string> = new Set(["getEntries", "getEntriesByType", "getEntriesByName"]);
/** Globals that run text or hide a host, refused when a pattern takes them off a window (`const { eval: e } = window`). */
const HIDDEN_GLOBALS: ReadonlySet<string> = new Set(["eval", "Function", "Proxy"]);
/** Keys whose value runs text as code, whatever object the pattern reads. */
const CODE_KEYS: ReadonlySet<string> = new Set(["eval", "Function", "setTimeout", "setInterval", "execScript", "constructor"]);
/** Keys that hold a host object on whatever has them. */
const HOST_KEYS: ReadonlySet<string> = new Set(["ownerDocument", "contentDocument", "contentWindow", "defaultView", "opener"]);

/**
 * Whether the pattern opening at open and followed by "=" takes a blocked name, a computed key or the rest off a value the
 * alias rules know. Only a pattern followed by "=" is scanned, so nested object literals are never rescanned.
 */
export function destructuresKnownHost(tokens: Toks, open: number, aliases: SensitiveAliases): boolean {
  const end = findMatchingDelimEnd(tokens, open, "lBrace", "rBrace");
  if (end === -1 || tokens[end]?.kind !== "eq") return false;
  const kind = classifyExprAt(tokens, end + 1, aliases);
  if (kind === null) return false;
  for (let p = open + 1; p < end - 1; p += 1) {
    const tok = tokens[p];
    if (tok?.kind === "lBracket") {
      if (constBracketKey(tokens, p) === null) return true;
    } else if (tok?.kind === "dot") {
      if (tokens[p + 1]?.kind === "dot" && tokens[p + 2]?.kind === "dot") return true;
    } else if (tok?.kind === "ident" || tok?.kind === "str") {
      const name = tok.value;
      if (kind === "doc" && name === "cookie") return true;
      if (kind === "global" && (BLOCKED_GLOBAL_PROPS.has(name) || HIDDEN_GLOBALS.has(name))) return true;
      if (kind === "nav" && name === "credentials") return true;
      if (kind === "perf" && BLOCKED_PERF_METHODS.has(name)) return true;
    }
  }
  return false;
}

/** The constant name of the pattern key at at and the position after it, else null: `name`, `'name'` or `['name']`. */
function constKey(tokens: Toks, at: number): { readonly name: string; readonly next: number } | null {
  const tok = tokens[at];
  if (tok?.kind === "ident" || tok?.kind === "str") return { name: tok.value, next: at + 1 };
  const name = tok?.kind === "lBracket" ? constBracketKey(tokens, at) : null;
  return name === null ? null : { name, next: at + 3 };
}

/** Whether the key at at is computed from anything but one string or number. */
function isComputedKey(tokens: Toks, at: number): boolean {
  if (tokens[at]?.kind !== "lBracket") return false;
  const end = findMatchingBracketEnd(tokens, at);
  if (end === -1 || tokens[end]?.kind !== "colon") return false;
  const inner = tokens[at + 1]?.kind;
  return end !== at + 3 || (inner !== "str" && inner !== "num");
}

/**
 * Whether the code hands a host object on: uses one as a value anywhere but to the right of `in` or as the whole value of a
 * `const` or `let` name that is only read from, which the alias rules follow.
 */
function handsOnHost(tokens: Toks, aliases: SensitiveAliases, hosts: Counts): boolean {
  if (!hosts.within(0, tokens.length)) return false;
  const passedOn = new Set<string>();
  for (let i = 0; i < tokens.length; i += 1) {
    const name = identAt(tokens, i);
    if (name !== null && standsAlone(tokens, i, i + 1)) passedOn.add(name);
  }
  for (let i = 0; i < tokens.length; i += 1) {
    if (!hosts.within(i, i + 1) || (identAt(tokens, i - 1) === "in" && !isDot(tokens[i - 2]))) continue;
    const name = tokens[i - 1]?.kind === "eq" ? identAt(tokens, i - 2) : null;
    const word = identAt(tokens, i - 3);
    const declared = name !== null && (word === "const" || word === "let") && !isDot(tokens[i - 4]) && !passedOn.has(name);
    if (!declared || walkHostChain(tokens, i, tokens.length, aliases).cur !== operandEnd(tokens, i)) return true;
  }
  return false;
}

const PATTERN = 1;
/** The pattern reads a host object whatever else the code does. */
const HOLDS_HOST = 2;
const PARAMETER = 4;

/** What the "{" or "[" at open is: no pattern (0), or the flags above. groups holds the answers for the groups around it. */
function patternFlags(tokens: Toks, open: number, groups: Uint8Array, aliases: SensitiveAliases, hosts: Counts, handsOn: () => boolean): number {
  const end = tokens[open]?.kind === "lBrace" ? findMatchingDelimEnd(tokens, open, "lBrace", "rBrace") : findMatchingBracketEnd(tokens, open);
  if (end === -1) return 0;
  const next = tokens[end]?.kind;
  let flags = 0;
  if (next === "eq" || identAt(tokens, end) === "of") {
    let stop = operandEnd(tokens, end + 1);
    // Text after a value may be a tag's template: the expression goes on.
    while (tokens[stop]?.kind === "str") stop = operandEnd(tokens, stop + 1);
    flags = hosts.within(end + 1, stop) ? PATTERN | HOLDS_HOST : PATTERN;
  }
  const parent = findOpeningDelim(tokens, open);
  if (parent === -1) return flags;
  const before = tokens[open - 1]?.kind;
  const around = groups[parent] as number;
  if (around !== 0) {
    if (before === "colon") {
      const keyAt = tokens[open - 2]?.kind === "rBracket" ? open - 4 : open - 2;
      const key = constKey(tokens, keyAt)?.name ?? "";
      return flags | around | (WINDOW_KEYS.has(key) || isHostProp(key, aliases) ? HOLDS_HOST : 0);
    }
    return before === "comma" || before === "lBracket" || before === "dot" ? flags | around : flags;
  }
  if (tokens[parent]?.kind !== "lParen" || (before !== "lParen" && before !== "comma" && before !== "dot")) return flags;
  if (next !== "comma" && next !== "rParen" && next !== "eq") return flags;
  const after = tokens[findMatchingParenEnd(tokens, parent)]?.kind;
  if (after !== "arrow" && after !== "lBrace") return flags;
  return flags | PATTERN | PARAMETER | (identAt(tokens, parent - 1) === "catch" && handsOn() ? HOLDS_HOST : 0);
}

/**
 * Whether a destructuring pattern anywhere (a parameter, a `for..of` head, `catch`, an assignment, or one nested in those) may
 * take an unnamed property off a host object, or takes a key that runs text. Where a host object is handed on, any pattern
 * may receive it: calls, promises, getters and `arguments` are not followed.
 */
export function bindsHostKey(tokens: Toks, aliases: SensitiveAliases, hosts: Counts): boolean {
  const groups = new Uint8Array(tokens.length);
  let handed: boolean | null = null;
  const handsOn = (): boolean => (handed ??= handsOnHost(tokens, aliases, hosts));
  let computed = false;
  let takesHost = false;
  for (let i = 0; i < tokens.length; i += 1) {
    const kind = tokens[i]?.kind;
    const parent = findOpeningDelim(tokens, i);
    const flags = parent !== -1 && tokens[parent]?.kind === "lBrace" && atKey(tokens, i) ? (groups[parent] as number) : 0;
    if (flags !== 0) {
      const holds = (flags & HOLDS_HOST) !== 0;
      const mayHold = (): boolean => holds || ((flags & PARAMETER) !== 0 && handsOn());
      if (isSpread(tokens, i + 3) && mayHold()) return true;
      if (isComputedKey(tokens, i)) {
        if (holds) return true;
        computed = true;
      }
      const key = constKey(tokens, i);
      const next = key === null ? undefined : tokens[key.next]?.kind;
      const binds = next === "colon" ? tokens[(key?.next ?? 0) + 1]?.kind !== "lBrace" : next === "comma" || next === "rBrace" || next === "eq";
      if (key !== null && binds) {
        if (CODE_KEYS.has(key.name)) return true;
        if (HOST_KEYS.has(key.name)) takesHost = true;
        if (key.name === "credentials" && mayHold()) return true;
      }
    }
    if (kind === "lBrace" || kind === "lBracket") groups[i] = patternFlags(tokens, i, groups, aliases, hosts, handsOn);
  }
  return computed && (takesHost || handsOn());
}
