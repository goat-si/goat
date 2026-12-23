// Fixpoint sensitive-host alias & container flow analyzer shared by evaluateGuard.ts.
//
// Linear-time structure (Wave 19): every bracket, paren and brace is matched once in one stack pass
// (`delimIndex`), scans jump over nested groups instead of rescanning them, classification is
// memoized per alias version, and range checks use prefix counts. Mirrors
// crates/goat2-host-screen/src/screen/tabs/cookie_guard/aliases.rs rule for rule.

import type { EvalTok } from "./evaluateGuardTokenizer.ts";

/** Names that hold a window: `this` is the window in a page-level evaluate (anything else it can be is treated as one, failing closed); `opener` opened this one. */
export const GLOBAL_HOSTS: ReadonlySet<string> = new Set(["window", "self", "globalThis", "top", "parent", "frames", "this", "opener"]);
export const DOC_PROTOTYPE_TARGETS: ReadonlySet<string> = new Set(["document", "Document", "HTMLDocument"]);
export const SENSITIVE_PROTO_TARGETS: ReadonlySet<string> = new Set([
  "document",
  "Document",
  "HTMLDocument",
  "Storage",
  "Navigator",
  "Performance",
]);
export const GET_PROTOTYPE_OF_METHODS: ReadonlySet<string> = new Set(["getPrototypeOf"]);
/** `Object.create(proto)` reads through to proto, so what it returns is judged as proto. */
const CREATE_METHODS: ReadonlySet<string> = new Set(["create"]);
/**
 * Methods whose result may still hold (or be) an element of the container they were called on,
 * including callback results that can hand the element straight back (`map(x => x)`, `reduce((a, x) => x)`).
 */
const CONTAINER_KEEP_METHODS: ReadonlySet<string> = new Set([
  "at", "pop", "shift", "find", "findLast", "slice", "filter", "reverse", "toReversed", "sort", "toSorted",
  "concat", "flat", "splice", "values", "entries", "keys", "get", "with", "deref", "next", "map", "flatMap",
  "reduce", "reduceRight",
]);
/** Methods that hand each element of the container to a callback. */
const ITERATION_CALLBACK_METHODS: ReadonlySet<string> = new Set([
  "map", "forEach", "filter", "find", "findLast", "findIndex", "findLastIndex", "some", "every", "reduce",
  "reduceRight", "flatMap", "sort", "toSorted",
]);
const ARRAY_FACTORY_METHODS: ReadonlySet<string> = new Set(["from", "of"]);
const CONTAINER_CONSTRUCTORS: ReadonlySet<string> = new Set(["Array", "Set", "Map", "WeakSet", "WeakMap", "WeakRef", "Proxy"]);
/** What a frame element hands out. */
const FRAME_HOSTS: ReadonlyMap<string, HostKind> = new Map([["contentWindow", "global"], ["contentDocument", "doc"]]);
/** Keywords after which `[` or `(` starts a new expression rather than indexing or calling. */
const EXPRESSION_KEYWORDS: ReadonlySet<string> = new Set([
  "return", "typeof", "void", "delete", "in", "of", "case", "yield", "await", "new", "throw", "else", "do",
  "instanceof",
]);

/**
 * Nested classifications (array in array, group in group, getPrototypeOf of getPrototypeOf, ...) deeper
 * than this stop recursing and mark the expression `tooDeep`, which the guard refuses (fail closed).
 */
export const MAX_HOST_NESTING = 64;

export type HostKind = "doc" | "global" | "nav" | "perf";

export interface AliasRules {
  readonly wide: boolean;
  readonly names: boolean;
}

export interface SensitiveAliases {
  readonly doc: Set<string>;
  readonly global: Set<string>;
  readonly nav: Set<string>;
  readonly perf: Set<string>;
  readonly docProps: Set<string>;
  readonly globalProps: Set<string>;
  readonly navProps: Set<string>;
  readonly perfProps: Set<string>;
  readonly docFns: Set<string>;
  readonly globalFns: Set<string>;
  readonly navFns: Set<string>;
  readonly perfFns: Set<string>;
  /** Bumped on every new alias; memoized classifications from older versions are ignored. */
  version: number;
  readonly classifyMemo: Map<number, { readonly version: number; readonly kind: HostKind | null }>;
  /** Current classification nesting depth. */
  depth: number;
  /** Set once a classification nested deeper than MAX_HOST_NESTING; the guard then refuses. */
  tooDeep: boolean;
  /**
   * Which rules find aliases. `wide`: `Object.create`, `Proxy`, a callback after a spread, a statement ended by a line
   * break, and a frame's window or document read off a known host. `names`: `?.['name']` on a host is read by its name, else
   * it stays a host's. An alias one rule adds can hide one of another kind, so the guard judges the expression again
   * without the rules it used (`widened`, `named`).
   */
  readonly rules: AliasRules;
  widened: boolean;
  named: boolean;
}

interface DelimIndex {
  /** For an opener: the index just past its matching closer (same kind), else -1. */
  readonly end: Int32Array;
  /** For a closer: the index of its matching opener, else -1. */
  readonly open: Int32Array;
  /** The opener of the innermost group holding each token, else -1. */
  readonly parent: Int32Array;
  /** For "(": the innermost "(" reached by unwrapping groups that exactly wrap one another. */
  readonly unwrap: Int32Array;
  /** Prefix count of identifiers in DOC_PROTOTYPE_TARGETS. */
  readonly docProtoPrefix: Int32Array;
  /** For each index i: the first "return" identifier at or after i, else tokens.length. */
  readonly nextReturn: Int32Array;
}

const DELIM_CACHE = new WeakMap<ReadonlyArray<EvalTok>, DelimIndex>();

function closerOf(kind: string): string | null {
  return kind === "lParen" ? "rParen" : kind === "lBracket" ? "rBracket" : kind === "lBrace" ? "rBrace" : null;
}

function delimIndex(tokens: ReadonlyArray<EvalTok>): DelimIndex {
  const cached = DELIM_CACHE.get(tokens);
  if (cached) return cached;
  const n = tokens.length;
  const end = new Int32Array(n).fill(-1);
  const open = new Int32Array(n).fill(-1);
  const stacks: Record<string, number[]> = { lParen: [], lBracket: [], lBrace: [] };
  const opener: Record<string, string> = { rParen: "lParen", rBracket: "lBracket", rBrace: "lBrace" };
  for (let i = 0; i < n; i += 1) {
    const kind = (tokens[i] as EvalTok).kind;
    if (closerOf(kind) !== null) {
      (stacks[kind] as number[]).push(i);
    } else if (opener[kind] !== undefined) {
      const o = (stacks[opener[kind] as string] as number[]).pop();
      if (o !== undefined) {
        end[o] = i + 1;
        open[i] = o;
      }
    }
  }
  const parent = new Int32Array(n).fill(-1);
  for (let i = 1; i < n; i += 1) {
    // Inside the group just opened, after the group just closed, or beside the token before.
    const before = i - 1;
    if (isOpener(tokens[before])) parent[i] = before;
    else if (isCloser(tokens[before])) parent[i] = open[before] === -1 ? -1 : (parent[open[before] as number] as number);
    else parent[i] = parent[before] as number;
  }
  const unwrap = new Int32Array(n).fill(-1);
  for (let i = n - 1; i >= 0; i -= 1) {
    if (tokens[i]?.kind !== "lParen") continue;
    const e = end[i] as number;
    unwrap[i] = e !== -1 && tokens[i + 1]?.kind === "lParen" && end[i + 1] === e - 1 ? (unwrap[i + 1] as number) : i;
  }
  const docProtoPrefix = new Int32Array(n + 1);
  for (let i = 0; i < n; i += 1) {
    const tok = tokens[i];
    docProtoPrefix[i + 1] = (docProtoPrefix[i] as number) + (tok?.kind === "ident" && DOC_PROTOTYPE_TARGETS.has(tok.value) ? 1 : 0);
  }
  const nextReturn = new Int32Array(n + 1).fill(n);
  for (let i = n - 1; i >= 0; i -= 1) {
    nextReturn[i] = isIdent(tokens[i], "return") ? i : (nextReturn[i + 1] as number);
  }
  const index: DelimIndex = { end, open, parent, unwrap, docProtoPrefix, nextReturn };
  DELIM_CACHE.set(tokens, index);
  return index;
}

export function isDot(tok: EvalTok | undefined): boolean {
  return tok?.kind === "dot" || tok?.kind === "optDot";
}

export function skipOptDot(tokens: ReadonlyArray<EvalTok>, pos: number): number {
  return tokens[pos]?.kind === "optDot" ? pos + 1 : pos;
}

export function isIdent(tok: EvalTok | undefined, name: string): boolean {
  return tok?.kind === "ident" && tok.value === name;
}

/** Whether `...` stands before pos: its last dot reads no member. */
export function isSpread(tokens: ReadonlyArray<EvalTok>, pos: number): boolean {
  return pos >= 3 && tokens[pos - 1]?.kind === "dot" && tokens[pos - 2]?.kind === "dot" && tokens[pos - 3]?.kind === "dot";
}

/** Whether the word at pos is a member or a private name (`o.class`, `this.#class`), so never a keyword. */
export function isMemberName(tokens: ReadonlyArray<EvalTok>, pos: number): boolean {
  return isDot(tokens[pos - 1]) || tokens[pos - 1]?.kind === "hash";
}

/**
 * Whether the value at i, ending before next, is only what `typeof` or `instanceof` looks at. Called, indexed, read
 * further or used as a tag, it runs first.
 */
export function isTypeTested(tokens: ReadonlyArray<EvalTok>, i: number, next: number): boolean {
  const before = tokens[i - 1];
  if (!(isIdent(before, "typeof") || isIdent(before, "instanceof")) || isMemberName(tokens, i - 1)) return false;
  const after = tokens[next]?.kind;
  return after !== "lParen" && after !== "lBracket" && after !== "dot" && after !== "optDot" && after !== "str" && after !== "tmplStart";
}

export function isStr(tok: EvalTok | undefined, value: string): boolean {
  return tok?.kind === "str" && tok.value === value;
}

function isOpener(tok: EvalTok | undefined): boolean {
  return tok?.kind === "lParen" || tok?.kind === "lBracket" || tok?.kind === "lBrace";
}

function isCloser(tok: EvalTok | undefined): boolean {
  return tok?.kind === "rParen" || tok?.kind === "rBracket" || tok?.kind === "rBrace";
}

export function findMatchingDelimEnd(
  tokens: ReadonlyArray<EvalTok>,
  openPos: number,
  openKind: "lParen" | "lBracket" | "lBrace",
  _closeKind: "rParen" | "rBracket" | "rBrace",
): number {
  if (tokens[openPos]?.kind !== openKind) return -1;
  return delimIndex(tokens).end[openPos] as number;
}

export function findMatchingParenEnd(tokens: ReadonlyArray<EvalTok>, openParen: number): number {
  return findMatchingDelimEnd(tokens, openParen, "lParen", "rParen");
}

export function findMatchingBracketEnd(tokens: ReadonlyArray<EvalTok>, openBracket: number): number {
  return findMatchingDelimEnd(tokens, openBracket, "lBracket", "rBracket");
}

/** The opener the closer at pos matches, else -1. */
export const findOpenerOf = (tokens: ReadonlyArray<EvalTok>, pos: number): number => delimIndex(tokens).open[pos] ?? -1;

/** The opener of the innermost group holding pos, else -1. */
export function findOpeningDelim(tokens: ReadonlyArray<EvalTok>, pos: number): number {
  return delimIndex(tokens).parent[pos] ?? -1;
}

/**
 * Splits [start, end) at top-level commas, jumping over nested groups. An opener left open inside the
 * range keeps the rest of the range in the current segment.
 */
export function splitTopLevel(
  tokens: ReadonlyArray<EvalTok>,
  start: number,
  end: number,
): Array<{ readonly start: number; readonly end: number }> {
  const ends = delimIndex(tokens).end;
  const segs: Array<{ readonly start: number; readonly end: number }> = [];
  let segStart = start;
  let i = start;
  while (i < end) {
    const tok = tokens[i];
    if (isOpener(tok)) {
      const e = ends[i] as number;
      if (e === -1 || e > end) break;
      i = e;
      continue;
    }
    if (tok?.kind === "comma") {
      segs.push({ start: segStart, end: i });
      segStart = i + 1;
    }
    i += 1;
  }
  segs.push({ start: segStart, end });
  return segs;
}

export function splitTopLevelArgs(
  tokens: ReadonlyArray<EvalTok>,
  openParen: number,
): ReadonlyArray<{ readonly start: number; readonly end: number }> | null {
  const close = findMatchingParenEnd(tokens, openParen);
  if (close === -1) return null;
  const segs = splitTopLevel(tokens, openParen + 1, close - 1);
  const last = segs[segs.length - 1] as { readonly start: number; readonly end: number };
  if (last.start >= last.end) segs.pop();
  return segs;
}

export function matchSimpleMemberName(
  tokens: ReadonlyArray<EvalTok>,
  pos: number,
): { readonly name: string; readonly next: number } | null {
  if (isDot(tokens[pos])) {
    const m = tokens[pos + 1];
    if (m?.kind === "ident") return { name: m.value, next: pos + 2 };
    if (tokens[pos]?.kind === "dot") return null;
  }
  const p = skipOptDot(tokens, pos);
  if (tokens[p]?.kind === "lBracket" && tokens[p + 1]?.kind === "str" && tokens[p + 2]?.kind === "rBracket") {
    return { name: (tokens[p + 1] as { readonly kind: "str"; readonly value: string }).value, next: p + 3 };
  }
  return null;
}

export function matchMethodAfter(tokens: ReadonlyArray<EvalTok>, pos: number, names: ReadonlySet<string>): number {
  const m = matchSimpleMemberName(tokens, pos);
  return m && names.has(m.name) ? m.next : -1;
}

function sliceMentionsDocProtoTarget(tokens: ReadonlyArray<EvalTok>, start: number, end: number): boolean {
  if (end <= start) return false;
  const prefix = delimIndex(tokens).docProtoPrefix;
  return (prefix[Math.min(end, tokens.length)] as number) - (prefix[start] as number) > 0;
}

function isSensitiveTargetIdent(value: string, aliases: SensitiveAliases): boolean {
  return (
    SENSITIVE_PROTO_TARGETS.has(value) ||
    aliases.doc.has(value) ||
    aliases.global.has(value) ||
    aliases.nav.has(value) ||
    aliases.perf.has(value) ||
    aliases.docProps.has(value) ||
    aliases.globalProps.has(value) ||
    aliases.navProps.has(value) ||
    aliases.perfProps.has(value) ||
    aliases.docFns.has(value) ||
    aliases.globalFns.has(value) ||
    aliases.navFns.has(value) ||
    aliases.perfFns.has(value)
  );
}

/** Prefix counts of identifiers naming a sensitive host or alias; built once the aliases are final. */
export function buildSensitiveTargetPrefix(tokens: ReadonlyArray<EvalTok>, aliases: SensitiveAliases): Int32Array {
  const prefix = new Int32Array(tokens.length + 1);
  for (let i = 0; i < tokens.length; i += 1) {
    const tok = tokens[i];
    prefix[i + 1] = (prefix[i] as number) + (tok?.kind === "ident" && isSensitiveTargetIdent(tok.value, aliases) ? 1 : 0);
  }
  return prefix;
}

export function sliceMentionsSensitiveTarget(prefix: Int32Array, start: number, end: number): boolean {
  if (end <= start) return false;
  const hi = Math.min(end, prefix.length - 1);
  return hi > start && (prefix[hi] as number) - (prefix[start] as number) > 0;
}

/**
 * Whether a new statement starts at pos: a value and then another one stand side by side only where a line break ends
 * the first (`const d = document`, then `d[k]` on the next line).
 */
function startsStatement(tokens: ReadonlyArray<EvalTok>, pos: number): boolean {
  const tok = tokens[pos];
  if (tok?.kind === "ident" ? tok.value === "in" || tok.value === "instanceof" || tok.value === "of" : tok?.kind !== "str" && tok?.kind !== "num" && tok?.kind !== "lBrace") return false;
  return endsValue(tokens, pos) || tokens[pos - 1]?.kind === "rBrace";
}

/** End of the expression starting at start: the first top-level , ; : = => or closer, jumping nested groups. */
export function findExprEnd(tokens: ReadonlyArray<EvalTok>, start: number): number {
  const ends = delimIndex(tokens).end;
  let i = start;
  while (i < tokens.length) {
    const tok = tokens[i];
    if (isOpener(tok)) {
      const e = ends[i] as number;
      if (e === -1) return tokens.length;
      i = e;
      continue;
    }
    if (isCloser(tok)) break;
    const k = tok?.kind;
    if (k === "comma" || k === "other" || k === "semi" || k === "cmp" || k === "hash" || k === "colon" || k === "eq" || k === "arrow") break;
    i += 1;
  }
  return i;
}

/**
 * What the expression at start holds. Values side by side may be one expression (a tag and its template,
 * `new function () {}`) or two statements, so the first statement alone counts only where the whole names no host.
 */
export function classifyExprAt(tokens: ReadonlyArray<EvalTok>, start: number, aliases: SensitiveAliases): HostKind | null {
  const end = findExprEnd(tokens, start);
  const whole = classifyHostExpr(tokens, start, end, aliases);
  if (whole !== null || !aliases.rules.wide) return whole;
  const ends = delimIndex(tokens).end;
  let definition = false;
  let sawText = false;
  for (let i = start; i < end; i = isOpener(tokens[i]) && ends[i] !== -1 ? (ends[i] as number) : i + 1) {
    const tok = tokens[i];
    if (isIdent(tok, "function") || isIdent(tok, "class")) definition = true;
    if (i === start || !startsStatement(tokens, i) || (definition && tok?.kind === "lBrace")) continue;
    // A template after a value is a tag's, so the statement may go on.
    if (tok?.kind === "str" && sawText) continue;
    const kind = classifyHostExpr(tokens, start, i, aliases);
    if (kind !== null && widens(aliases)) return kind;
    if (tok?.kind !== "str") return null;
    sawText = true;
  }
  return null;
}

/** Whether a wider rule that matched may be used here; notes that it was. */
function widens(aliases: SensitiveAliases): boolean {
  if (aliases.rules.wide) aliases.widened = true;
  return aliases.rules.wide;
}

/** The member read at pos, for a host's chain; `?.['name']` counts only under the `names` rule. */
function readMember(tokens: ReadonlyArray<EvalTok>, pos: number, aliases: SensitiveAliases): { readonly name: string; readonly next: number } | null {
  const member = matchSimpleMemberName(tokens, pos);
  const optionalKey = tokens[pos]?.kind === "optDot" && tokens[pos + 1]?.kind === "lBracket";
  if (member === null || !optionalKey) return member;
  aliases.named = true;
  return aliases.rules.names ? member : null;
}

function readMethod(tokens: ReadonlyArray<EvalTok>, pos: number, names: ReadonlySet<string>, aliases: SensitiveAliases): number {
  const member = readMember(tokens, pos, aliases);
  return member !== null && names.has(member.name) ? member.next : -1;
}

function varKind(aliases: SensitiveAliases, name: string): HostKind | null {
  if (aliases.doc.has(name)) return "doc";
  if (aliases.global.has(name)) return "global";
  if (aliases.nav.has(name)) return "nav";
  if (aliases.perf.has(name)) return "perf";
  return null;
}

function fnKind(aliases: SensitiveAliases, name: string): HostKind | null {
  if (aliases.docFns.has(name)) return "doc";
  if (aliases.globalFns.has(name)) return "global";
  if (aliases.navFns.has(name)) return "nav";
  if (aliases.perfFns.has(name)) return "perf";
  return null;
}

/** True when the token before pos ends a value, so "[" / "(" at pos indexes or calls it. */
export function endsValue(tokens: ReadonlyArray<EvalTok>, pos: number): boolean {
  if (pos === 0) return false;
  const prev = tokens[pos - 1];
  if (prev?.kind === "ident") return !EXPRESSION_KEYWORDS.has(prev.value);
  return prev?.kind === "str" || prev?.kind === "num" || prev?.kind === "rParen" || prev?.kind === "rBracket" || prev?.kind === "tmplEnd";
}

export interface ChainWalk {
  readonly kind: HostKind | null;
  readonly cur: number;
}

export interface ChainHooks {
  /** Main pass: returns true when the member access at pos reads a sensitive property of kind. */
  readonly isBlockedAt?: (pos: number, kind: HostKind) => boolean;
  /** Alias pass: an iteration method with a callback was called on a container of kind. */
  readonly onIterate?: (openParen: number, kind: HostKind) => void;
}

/** Resolves the atom at pos (alias, host prototype, array literal, container factory, group). */
function resolveChainAtom(
  tokens: ReadonlyArray<EvalTok>,
  pos: number,
  end: number,
  aliases: SensitiveAliases,
): ChainWalk {
  const first = tokens[pos];
  const none: ChainWalk = { kind: null, cur: pos };
  if (first?.kind === "lBracket") {
    const close = findMatchingBracketEnd(tokens, pos);
    if (close === -1 || close > end) return none;
    return { kind: classifyArrayLiteralHost(tokens, pos, aliases), cur: close };
  }
  if (first?.kind === "lParen") {
    const close = findMatchingParenEnd(tokens, pos);
    if (close === -1 || close > end) return none;
    return { kind: classifyHostExpr(tokens, pos + 1, close - 1, aliases), cur: close };
  }
  if (first?.kind !== "ident") return none;
  const vk = varKind(aliases, first.value);
  if (vk !== null) return { kind: vk, cur: pos + 1 };
  if (tokens[pos + 1]?.kind === "lParen") {
    const fk = fnKind(aliases, first.value);
    if (fk !== null) {
      const close = findMatchingParenEnd(tokens, pos + 1);
      if (close !== -1 && close <= end) return { kind: fk, cur: close };
    }
    return none;
  }
  if (first.value === "Document" || first.value === "HTMLDocument") {
    const m = readMember(tokens, pos + 1, aliases);
    return m?.name === "prototype" ? { kind: "doc", cur: m.next } : none;
  }
  if (first.value === "Navigator") {
    const m = readMember(tokens, pos + 1, aliases);
    return m?.name === "prototype" ? { kind: "nav", cur: m.next } : none;
  }
  if (first.value === "Performance") {
    const m = readMember(tokens, pos + 1, aliases);
    return m?.name === "prototype" ? { kind: "perf", cur: m.next } : none;
  }
  if (first.value === "Object" || first.value === "Reflect") {
    const createParen = first.value === "Object" ? readMethod(tokens, pos + 1, CREATE_METHODS, aliases) : -1;
    if (createParen !== -1 && widens(aliases)) {
      const args = splitTopLevelArgs(tokens, createParen);
      const close = findMatchingParenEnd(tokens, createParen);
      const proto = args?.[0];
      if (proto === undefined || close > end) return none;
      return { kind: classifySpreadableHost(tokens, proto.start, proto.end, aliases), cur: close };
    }
    const protoParen = readMethod(tokens, pos + 1, GET_PROTOTYPE_OF_METHODS, aliases);
    if (protoParen === -1) return none;
    const close = findMatchingParenEnd(tokens, protoParen);
    if (close === -1 || close > end) return none;
    const inner = classifyHostExpr(tokens, protoParen + 1, close - 1, aliases);
    if (inner !== null) return { kind: inner, cur: close };
    if (sliceMentionsDocProtoTarget(tokens, protoParen + 1, close - 1)) return { kind: "doc", cur: close };
    return none;
  }
  if (first.value === "Array") {
    const factoryParen = readMethod(tokens, pos + 1, ARRAY_FACTORY_METHODS, aliases);
    if (factoryParen === -1 || tokens[factoryParen]?.kind !== "lParen") return none;
    return resolveArgsHost(tokens, factoryParen, end, aliases);
  }
  if (first.value === "new") {
    const ctor = tokens[pos + 1];
    if (ctor?.kind === "ident" && CONTAINER_CONSTRUCTORS.has(ctor.value) && tokens[pos + 2]?.kind === "lParen" && (ctor.value !== "Proxy" || widens(aliases))) {
      return resolveArgsHost(tokens, pos + 2, end, aliases);
    }
  }
  return none;
}

/** A call whose result holds its arguments (Array.from/of, new Set/Map/WeakRef): the first host argument. */
function resolveArgsHost(tokens: ReadonlyArray<EvalTok>, openParen: number, end: number, aliases: SensitiveAliases): ChainWalk {
  const close = findMatchingParenEnd(tokens, openParen);
  if (close === -1 || close > end) return { kind: null, cur: openParen };
  for (const seg of splitTopLevel(tokens, openParen + 1, close - 1)) {
    const kind = classifySpreadableHost(tokens, seg.start, seg.end, aliases);
    if (kind !== null) return { kind, cur: close };
  }
  return { kind: null, cur: close };
}

/**
 * Walks the postfix chain from the atom at pos (member names, container methods, index steps), keeping
 * the host kind a container of document/window/navigator/performance carries. Stops at the first step
 * that leaves the host (or at end); with isBlockedAt it also checks every step for a sensitive read.
 */
export function walkHostChain(
  tokens: ReadonlyArray<EvalTok>,
  pos: number,
  end: number,
  aliases: SensitiveAliases,
  hooks: ChainHooks = {},
): ChainWalk & { readonly blocked: boolean; readonly atomKind: HostKind | null } {
  const atom = resolveChainAtom(tokens, pos, end, aliases);
  const atomKind = atom.kind;
  const stop = (k: HostKind | null, at: number, blocked = false) => ({ kind: k, cur: at, blocked, atomKind });
  let kind = atom.kind;
  let cur = atom.cur;
  let afterNext = false;
  while (kind !== null && cur < end) {
    if (hooks.isBlockedAt?.(cur, kind)) return stop(kind, cur, true);
    const m = readMember(tokens, cur, aliases);
    if (m) {
      const name = m.name;
      const callParen = tokens[m.next]?.kind === "lParen" ? m.next : -1;
      if (name === "__proto__") { cur = m.next; afterNext = false; continue; }
      if (kind === "global" && name === "document") { kind = "doc"; cur = m.next; afterNext = false; continue; }
      if (kind === "global" && name === "navigator") { kind = "nav"; cur = m.next; afterNext = false; continue; }
      if (kind === "global" && name === "performance") { kind = "perf"; cur = m.next; afterNext = false; continue; }
      if (kind === "global" && GLOBAL_HOSTS.has(name)) { cur = m.next; afterNext = false; continue; }
      if (aliases.docProps.has(name)) { kind = "doc"; cur = m.next; afterNext = false; continue; }
      if (aliases.globalProps.has(name)) { kind = "global"; cur = m.next; afterNext = false; continue; }
      if (aliases.navProps.has(name)) { kind = "nav"; cur = m.next; afterNext = false; continue; }
      if (aliases.perfProps.has(name)) { kind = "perf"; cur = m.next; afterNext = false; continue; }
      if (name === "value" && afterNext) { cur = m.next; afterNext = false; continue; }
      if (callParen !== -1 && (CONTAINER_KEEP_METHODS.has(name) || ITERATION_CALLBACK_METHODS.has(name))) {
        const close = findMatchingParenEnd(tokens, callParen);
        if (close === -1 || close > end) return stop(null, cur);
        if (ITERATION_CALLBACK_METHODS.has(name)) hooks.onIterate?.(callParen, kind);
        if (!CONTAINER_KEEP_METHODS.has(name)) return stop(null, close);
        afterNext = name === "next";
        cur = close;
        continue;
      }
      return stop(null, cur);
    }
    const p = skipOptDot(tokens, cur);
    if (tokens[p]?.kind === "lBracket") {
      const close = findMatchingBracketEnd(tokens, p);
      if (close === -1 || close > end) return stop(null, cur);
      cur = close;
      afterNext = false;
      continue;
    }
    break;
  }
  return stop(kind, cur);
}

export function classifySpreadableHost(
  tokens: ReadonlyArray<EvalTok>,
  start: number,
  end: number,
  aliases: SensitiveAliases,
): HostKind | null {
  let s = start;
  if (tokens[s]?.kind === "dot" && tokens[s + 1]?.kind === "dot" && tokens[s + 2]?.kind === "dot") s += 3;
  return classifyHostExpr(tokens, s, end, aliases);
}

export function classifyHostExpr(
  tokens: ReadonlyArray<EvalTok>,
  start: number,
  end: number,
  aliases: SensitiveAliases,
): HostKind | null {
  const key = start * (tokens.length + 1) + end;
  const hit = aliases.classifyMemo.get(key);
  if (hit && hit.version === aliases.version) return hit.kind;
  if (aliases.depth >= MAX_HOST_NESTING) {
    aliases.tooDeep = true;
    return null;
  }
  const version = aliases.version;
  aliases.depth += 1;
  let kind: HostKind | null;
  try {
    kind = classifyHostExprUncached(tokens, start, end, aliases);
  } finally {
    aliases.depth -= 1;
  }
  aliases.classifyMemo.set(key, { version, kind });
  return kind;
}

function classifyHostExprUncached(
  tokens: ReadonlyArray<EvalTok>,
  start: number,
  end: number,
  aliases: SensitiveAliases,
): HostKind | null {
  const index = delimIndex(tokens);
  let pos = start;
  if (pos < end && tokens[pos]?.kind === "lParen" && index.end[pos] === end) {
    const inner = index.unwrap[pos] as number;
    pos = inner + 1;
    end = (index.end[inner] as number) - 1;
  }
  if (pos >= end) return null;
  const segs = splitTopLevel(tokens, pos, end);
  if (segs.length > 1) {
    const last = segs[segs.length - 1] as { readonly start: number; readonly end: number };
    return classifyHostExpr(tokens, last.start, end, aliases);
  }

  const walk = walkHostChain(tokens, pos, end, aliases);
  if (walk.atomKind !== null) {
    if (walk.kind !== null && walk.cur === end) return walk.kind;
    // `document.querySelector('iframe').contentWindow`.
    const tail = isDot(tokens[end - 2]) && tokens[end - 1]?.kind === "ident" ? (tokens[end - 1] as { readonly value: string }).value : "";
    const kind = FRAME_HOSTS.get(tail) ?? null;
    return kind !== null && widens(aliases) ? kind : null;
  }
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
    ? kind === "doc" ? aliases.docProps : kind === "global" ? aliases.globalProps : kind === "nav" ? aliases.navProps : aliases.perfProps
    : kind === "doc" ? aliases.doc : kind === "global" ? aliases.global : kind === "nav" ? aliases.nav : aliases.perf;
  if (target.has(name)) return false;
  target.add(name);
  aliases.version += 1;
  return true;
}

function addFnAlias(aliases: SensitiveAliases, kind: HostKind, name: string): boolean {
  const target = kind === "doc" ? aliases.docFns : kind === "global" ? aliases.globalFns : kind === "nav" ? aliases.navFns : aliases.perfFns;
  if (target.has(name)) return false;
  target.add(name);
  aliases.version += 1;
  return true;
}

/** Identifiers of a parameter list (open, close): nested parens (default-value calls) are skipped. */
function paramListIdents(tokens: ReadonlyArray<EvalTok>, openParen: number, closeEnd: number, out: string[]): void {
  const ends = delimIndex(tokens).end;
  let j = openParen + 1;
  while (j < closeEnd - 1) {
    const tok = tokens[j];
    if (tok?.kind === "lParen") {
      const e = ends[j] as number;
      if (e === -1 || e > closeEnd - 1) return;
      j = e;
      continue;
    }
    if (tok?.kind === "ident") out.push(tok.value);
    j += 1;
  }
}

function collectParamIdents(tokens: ReadonlyArray<EvalTok>): ReadonlyArray<string> {
  const index = delimIndex(tokens);
  const params: string[] = [];
  let coveredUntil = 0;
  for (let i = 0; i < tokens.length; i += 1) {
    const tok = tokens[i];
    if (tok?.kind === "arrow") {
      if (i > 0 && tokens[i - 1]?.kind === "ident") {
        params.push((tokens[i - 1] as { readonly kind: "ident"; readonly value: string }).value);
      } else if (i > 0 && tokens[i - 1]?.kind === "rParen") {
        const o = index.open[i - 1] as number;
        if (o !== -1) paramListIdents(tokens, o, i, params);
      }
    } else if (isIdent(tok, "function")) {
      const pStart = tokens[i + 1]?.kind === "lParen" ? i + 1 : tokens[i + 2]?.kind === "lParen" ? i + 2 : -1;
      if (pStart !== -1) {
        const pEnd = findMatchingParenEnd(tokens, pStart);
        if (pEnd !== -1) {
          // Every identifier of the list, at any depth; a nested function's list lies inside this one.
          for (let j = Math.max(pStart + 1, coveredUntil); j < pEnd - 1; j += 1) {
            if (tokens[j]?.kind === "ident") params.push((tokens[j] as { readonly kind: "ident"; readonly value: string }).value);
          }
          coveredUntil = Math.max(coveredUntil, pEnd - 1);
        }
      }
    }
  }
  return [...new Set(params)];
}

function classifyArrayLiteralHost(tokens: ReadonlyArray<EvalTok>, openBracket: number, aliases: SensitiveAliases): HostKind | null {
  const close = findMatchingBracketEnd(tokens, openBracket);
  if (close === -1) return null;
  for (const seg of splitTopLevel(tokens, openBracket + 1, close - 1)) {
    if (seg.start >= seg.end) continue;
    const kind = classifySpreadableHost(tokens, seg.start, seg.end, aliases);
    if (kind !== null) return kind;
  }
  return null;
}

/**
 * Returns of every function body: the first "return" in a body whose expression classifies as a host.
 * Kinds are cached per alias version and known-empty returns are skipped with compressed jumps, so
 * nested bodies never rescan the returns of the bodies inside them.
 */
class BodyReturns {
  private readonly tokens: ReadonlyArray<EvalTok>;
  private readonly kind: Array<HostKind | null>;
  private readonly stamp: Int32Array;
  private readonly jump: Int32Array;

  constructor(tokens: ReadonlyArray<EvalTok>) {
    this.tokens = tokens;
    const n = tokens.length;
    this.kind = new Array<HostKind | null>(n).fill(null);
    this.stamp = new Int32Array(n).fill(-1);
    this.jump = new Int32Array(n).fill(n);
  }

  firstHost(start: number, end: number, aliases: SensitiveAliases): HostKind | null {
    const tokens = this.tokens;
    const n = tokens.length;
    const nextReturn = delimIndex(tokens).nextReturn;
    let r = start < n ? (nextReturn[start] as number) : n;
    const path: number[] = [];
    while (r < end) {
      if (this.stamp[r] !== aliases.version) {
        const version = aliases.version;
        this.kind[r] = classifyExprAt(tokens, r + 1, aliases);
        this.stamp[r] = version;
        this.jump[r] = r + 1 < n ? (nextReturn[r + 1] as number) : n;
      }
      if (this.kind[r] !== null) break;
      path.push(r);
      r = this.jump[r] as number;
    }
    for (const p of path) if (this.stamp[p] === aliases.version) this.jump[p] = r;
    return r < end ? (this.kind[r] ?? null) : null;
  }
}

/** Marks a callback's parameters (arrow, parenthesized arrow, or function expression) with kind. */
function aliasCallbackParams(
  tokens: ReadonlyArray<EvalTok>,
  openParen: number,
  kind: HostKind,
  aliases: SensitiveAliases,
  taintAllParams: (kind: HostKind) => boolean,
): boolean {
  const args = splitTopLevelArgs(tokens, openParen);
  const first = args?.[0];
  if (!first) return false;
  let s = first.start;
  if (isIdent(tokens[s], "async")) s += 1;
  const names: string[] = [];
  const tok = tokens[s];
  if (tok?.kind === "ident" && tokens[s + 1]?.kind === "arrow") {
    names.push(tok.value);
  } else if (tok?.kind === "lParen") {
    const pEnd = findMatchingParenEnd(tokens, s);
    if (pEnd !== -1 && tokens[pEnd]?.kind === "arrow") paramListIdents(tokens, s, pEnd, names);
  } else if (isIdent(tok, "function")) {
    const pStart = tokens[s + 1]?.kind === "lParen" ? s + 1 : tokens[s + 2]?.kind === "lParen" ? s + 2 : -1;
    const pEnd = pStart !== -1 ? findMatchingParenEnd(tokens, pStart) : -1;
    if (pEnd !== -1) paramListIdents(tokens, pStart, pEnd, names);
  } else if (tok?.kind === "ident") {
    // A named callback (`arr.map(read)`): every function parameter may receive the element.
    return taintAllParams(kind);
  }
  let changed = false;
  for (const name of names) if (addAlias(aliases, kind, name, false)) changed = true;
  return changed;
}

export function collectSensitiveAliases(tokens: ReadonlyArray<EvalTok>, rules: AliasRules): SensitiveAliases {
  const aliases: SensitiveAliases = {
    doc: new Set(["document"]),
    global: new Set(GLOBAL_HOSTS),
    nav: new Set(["navigator"]),
    perf: new Set(["performance"]),
    docProps: new Set(["ownerDocument", "contentDocument"]),
    globalProps: new Set(["contentWindow", "defaultView", "opener"]),
    navProps: new Set(),
    perfProps: new Set(),
    docFns: new Set(),
    globalFns: new Set(),
    navFns: new Set(),
    perfFns: new Set(),
    version: 0,
    classifyMemo: new Map(),
    depth: 0,
    tooDeep: false,
    rules,
    widened: false,
    named: false,
  };
  const index = delimIndex(tokens);
  const fnParams = collectParamIdents(tokens);
  const paramsTainted = new Set<HostKind>();
  const taintAllParams = (kind: HostKind): boolean => {
    if (paramsTainted.has(kind)) return false;
    paramsTainted.add(kind);
    let changed = false;
    for (const p of fnParams) if (addAlias(aliases, kind, p, false)) changed = true;
    return changed;
  };
  const bodies = new BodyReturns(tokens);
  const maxPasses = Math.min(Math.max(tokens.length, 6), 128);

  for (let pass = 0; pass < maxPasses; pass += 1) {
    const startVersion = aliases.version;
    for (let i = 0; i < tokens.length; i += 1) {
      const tok = tokens[i] as EvalTok;
      const precededByDot = i > 0 && isDot(tokens[i - 1]);
      if (tok.kind === "eq" && i > 0 && tokens[i - 1]?.kind === "ident") {
        const lhsName = (tokens[i - 1] as { readonly kind: "ident"; readonly value: string }).value;
        const asProp = i >= 2 && isDot(tokens[i - 2]);
        const kind =
          classifyExprAt(tokens, i + 1, aliases) ??
          (tokens[i + 1]?.kind === "lBracket" ? classifyArrayLiteralHost(tokens, i + 1, aliases) : null);
        if (kind !== null) addAlias(aliases, kind, lhsName, asProp);
        if (!asProp) {
          let arrowPos = -1;
          if (tokens[i + 1]?.kind === "ident" && tokens[i + 2]?.kind === "arrow") arrowPos = i + 2;
          else if (tokens[i + 1]?.kind === "lParen") {
            const pEnd = findMatchingParenEnd(tokens, i + 1);
            if (pEnd !== -1 && tokens[pEnd]?.kind === "arrow") arrowPos = pEnd;
          }
          if (arrowPos !== -1) {
            let retKind: HostKind | null = null;
            if (tokens[arrowPos + 1]?.kind === "lBrace") {
              const bEnd = findMatchingDelimEnd(tokens, arrowPos + 1, "lBrace", "rBrace");
              if (bEnd !== -1) retKind = bodies.firstHost(arrowPos + 2, bEnd - 1, aliases);
            } else {
              retKind = classifyExprAt(tokens, arrowPos + 1, aliases);
            }
            if (retKind !== null) addFnAlias(aliases, retKind, lhsName);
          } else if (isIdent(tokens[i + 1], "function")) {
            const pStart = tokens[i + 2]?.kind === "lParen" ? i + 2 : tokens[i + 3]?.kind === "lParen" ? i + 3 : -1;
            const pEnd = pStart !== -1 ? findMatchingParenEnd(tokens, pStart) : -1;
            if (pEnd !== -1 && tokens[pEnd]?.kind === "lBrace") {
              const bEnd = findMatchingDelimEnd(tokens, pEnd, "lBrace", "rBrace");
              if (bEnd !== -1) {
                const retKind = bodies.firstHost(pEnd + 1, bEnd - 1, aliases);
                if (retKind !== null) addFnAlias(aliases, retKind, lhsName);
              }
            }
          }
        }
      }
      if (isIdent(tok, "function") && tokens[i + 1]?.kind === "ident" && tokens[i + 2]?.kind === "lParen") {
        const fnName = (tokens[i + 1] as { readonly kind: "ident"; readonly value: string }).value;
        const pEnd = findMatchingParenEnd(tokens, i + 2);
        if (pEnd !== -1 && tokens[pEnd]?.kind === "lBrace") {
          const bEnd = findMatchingDelimEnd(tokens, pEnd, "lBrace", "rBrace");
          if (bEnd !== -1) {
            const retKind = bodies.firstHost(pEnd + 1, bEnd - 1, aliases);
            if (retKind !== null) addFnAlias(aliases, retKind, fnName);
          }
        }
      }
      if (
        tok.kind === "ident" &&
        tok.value !== "Reflect" &&
        tok.value !== "Object" &&
        isDot(tokens[i + 1]) &&
        (isIdent(tokens[i + 2], "push") || isIdent(tokens[i + 2], "set") || isIdent(tokens[i + 2], "unshift")) &&
        tokens[i + 3]?.kind === "lParen"
      ) {
        const args = splitTopLevelArgs(tokens, i + 3);
        if (args) {
          for (const arg of args) {
            const kind = classifySpreadableHost(tokens, arg.start, arg.end, aliases);
            if (kind !== null) addAlias(aliases, kind, tok.value, false);
          }
        }
      }
      if (tok.kind === "colon" && i > 0 && (tokens[i - 1]?.kind === "ident" || tokens[i - 1]?.kind === "str")) {
        const propName = (tokens[i - 1] as { readonly kind: "ident" | "str"; readonly value: string }).value;
        const kind = classifyExprAt(tokens, i + 1, aliases);
        if (kind !== null) addAlias(aliases, kind, propName, true);
      }
      // Array destructuring from any container expression: const [x] = arr / [document] / arr.slice(0).
      if (tok.kind === "lBracket") {
        const bEnd = findMatchingBracketEnd(tokens, i);
        if (bEnd !== -1 && tokens[bEnd]?.kind === "eq") {
          const rhsKind = classifyExprAt(tokens, bEnd + 1, aliases);
          if (rhsKind !== null) {
            for (let j = i + 1; j < bEnd - 1; j += 1) {
              if (tokens[j]?.kind === "ident") addAlias(aliases, rhsKind, (tokens[j] as { readonly kind: "ident"; readonly value: string }).value, false);
            }
          }
        }
      }
      if (tok.kind === "lBrace") {
        const braceEnd = findMatchingDelimEnd(tokens, i, "lBrace", "rBrace");
        if (braceEnd !== -1 && tokens[braceEnd]?.kind === "eq") {
          const rhsKind = classifyExprAt(tokens, braceEnd + 1, aliases);
          if (rhsKind !== null) {
            for (let j = i + 1; j < braceEnd - 1; j += 1) {
              const keyTok = tokens[j];
              if (tokens[j + 1]?.kind !== "colon" || tokens[j + 2]?.kind !== "ident") continue;
              const aliasName = (tokens[j + 2] as { readonly kind: "ident"; readonly value: string }).value;
              // Numeric keys read container elements: const { 0: d } = [document].
              if (keyTok?.kind === "num") {
                addAlias(aliases, rhsKind, aliasName, false);
                continue;
              }
              if (rhsKind !== "global" || (keyTok?.kind !== "ident" && keyTok?.kind !== "str")) continue;
              const targetKind: HostKind | null =
                keyTok.value === "document" ? "doc" : keyTok.value === "navigator" ? "nav" : keyTok.value === "performance" ? "perf" : GLOBAL_HOSTS.has(keyTok.value) ? "global" : null;
              if (targetKind !== null) addAlias(aliases, targetKind, aliasName, false);
            }
          }
        }
      }
      // for (const x of <container>) / for (const [x] of <container>)
      if (isIdent(tok, "of") && !precededByDot && i > 0) {
        const names: string[] = [];
        const prev = tokens[i - 1];
        if (prev?.kind === "ident") names.push(prev.value);
        else if (prev?.kind === "rBracket" || prev?.kind === "rBrace") {
          const o = index.open[i - 1] as number;
          for (let j = o + 1; o !== -1 && j < i - 1; j += 1) {
            const t = tokens[j];
            if (t?.kind === "ident") names.push(t.value);
          }
        }
        if (names.length > 0) {
          const rhsKind = classifyExprAt(tokens, i + 1, aliases);
          if (rhsKind !== null) for (const name of names) addAlias(aliases, rhsKind, name, false);
        }
      }
      // Iteration callbacks on containers: [document].map((d) => ...), arr.forEach(function (d) {...}).
      if (
        (!precededByDot || (isSpread(tokens, i) && widens(aliases))) &&
        (tok.kind === "ident" || ((tok.kind === "lBracket" || tok.kind === "lParen") && !endsValue(tokens, i)))
      ) {
        const callbacks: Array<readonly [number, HostKind]> = [];
        walkHostChain(tokens, i, tokens.length, aliases, {
          onIterate: (openParen, kind) => callbacks.push([openParen, kind]),
        });
        for (const [openParen, kind] of callbacks) aliasCallbackParams(tokens, openParen, kind, aliases, taintAllParams);
      }
      if (tok.kind === "lParen" && fnParams.length > 0) {
        const args = splitTopLevelArgs(tokens, i);
        if (args) {
          for (const arg of args) {
            const kind = classifyHostExpr(tokens, arg.start, arg.end, aliases);
            if (kind !== null) taintAllParams(kind);
          }
        }
      }
    }
    if (aliases.version === startVersion) break;
  }
  return aliases;
}
