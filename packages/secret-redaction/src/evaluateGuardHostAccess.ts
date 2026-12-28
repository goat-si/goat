// Evaluate guard rules for code that leaves the page or reads a host object wholesale: network APIs, `Proxy`, script
// elements, objects made from a host prototype and the enumeration of a window, document, navigator or performance
// object. They judge code only: text that mentions `fetch` stays readable. Mirrors
// crates/goat2-host-screen/src/screen/tabs/cookie_guard/host_access.rs rule for rule.
import {
  endsValue,
  findMatchingBracketEnd,
  findMatchingDelimEnd,
  findMatchingParenEnd,
  findOpenerOf,
  isDot,
  matchMethodAfter,
  matchSimpleMemberName,
  skipOptDot,
  splitTopLevelArgs,
  walkHostChain,
  type SensitiveAliases,
} from "./evaluateGuardAliases.ts";
import type { EvalTok } from "./evaluateGuardTokenizer.ts";

type Toks = ReadonlyArray<EvalTok>;

/**
 * APIs that open a connection or run code outside the guarded page (no rule here reads a worker's text), and `Proxy`,
 * whose traps hand out whatever they wrap under another name.
 */
const NETWORK_APIS: ReadonlySet<string> = new Set([
  "fetch", "XMLHttpRequest", "sendBeacon", "WebSocket", "EventSource", "Proxy",
  "Worker", "SharedWorker", "serviceWorker", "RTCPeerConnection", "webkitRTCPeerConnection", "WebTransport",
]);
const ELEMENT_FACTORIES: ReadonlySet<string> = new Set(["createElement", "createElementNS"]);
/** Methods that copy, list or inherit the properties of the object they are given. */
const HOST_READERS: ReadonlySet<string> = new Set([
  "entries", "values", "getOwnPropertyNames", "getOwnPropertySymbols", "ownKeys", "assign", "create", "setPrototypeOf",
]);
/** Window names that are everyday local names too (`const { top, left } = el.getBoundingClientRect()`). */
const EVERYDAY_NAMES: ReadonlySet<string> = new Set(["top", "parent", "self", "frames", "opener"]);
const CONSTANT_WORDS: ReadonlySet<string> = new Set(["true", "false", "null", "undefined"]);
const DECLARATORS: ReadonlySet<string> = new Set(["const", "let", "var"]);
const PREFIX_WORDS: ReadonlySet<string> = new Set(["new", "await", "typeof", "void"]);

const isApi = (name: string): boolean => NETWORK_APIS.has(name) || ELEMENT_FACTORIES.has(name);

function identAt(tokens: Toks, pos: number): string | null {
  const tok = tokens[pos];
  return tok?.kind === "ident" ? tok.value : null;
}

/** The end of the brace group at open, else -1. */
const braceEnd = (tokens: Toks, open: number): number => findMatchingDelimEnd(tokens, open, "lBrace", "rBrace");

/** The constant string a "[" at open indexes with (the tokenizer folds `'ev' + 'al'`), else null. */
export function constBracketKey(tokens: Toks, open: number): string | null {
  const end = findMatchingBracketEnd(tokens, open);
  const inner = tokens[open + 1];
  return end === open + 3 && inner?.kind === "str" ? inner.value : null;
}

/**
 * Whether the token at pos starts something a pattern key can bind to or an object can carry on: not a plain string,
 * number, `true`, `false`, `null` or `undefined`.
 */
function bindsOrCarries(tokens: Toks, pos: number): boolean {
  const tok = tokens[pos];
  if (tok?.kind === "str" || tok?.kind === "num") return false;
  return tok?.kind !== "ident" || !CONSTANT_WORDS.has(tok.value);
}

/** Whether the token before pos puts it at the start of an object key. */
const atKey = (tokens: Toks, pos: number): boolean => tokens[pos - 1]?.kind === "lBrace" || tokens[pos - 1]?.kind === "comma";

/**
 * Whether the `createElement` / `createElementNS` whose name ends before after may make a script: called with a constant
 * other tag it may not; a computed tag, or the method used as a value, may.
 */
function mayCreateScript(tokens: Toks, name: string, after: number): boolean {
  const open = skipOptDot(tokens, after);
  if (tokens[open]?.kind !== "lParen") return true;
  const args = splitTopLevelArgs(tokens, open);
  if (args === null) return true;
  const arg = args[name === "createElementNS" ? 1 : 0];
  if (arg === undefined) return args.some(({ start }) => isDot(tokens[start]));
  const tok = tokens[arg.start];
  if (tok?.kind !== "str" || arg.end !== arg.start + 1) return true;
  return tok.value.slice(tok.value.lastIndexOf(":") + 1).trim().toLowerCase() === "script";
}

/** Whether the bracket or `?.` at access follows a value, so it reads a member rather than opening an array. */
const readsMember = (tokens: Toks, access: number): boolean => endsValue(tokens, access) || tokens[access - 1]?.kind === "rBrace";

/**
 * The rules that need no alias analysis. baseIsPlain answers whether the member access starting at a token reads from a
 * plain local object, whose `cfg.fetch` field is only data.
 */
export function usesBlockedApi(tokens: Toks, baseIsPlain: (access: number) => boolean): boolean {
  for (let i = 0; i < tokens.length; i += 1) {
    const tok = tokens[i] as EvalTok;
    const dotted = isDot(tokens[i - 1]);
    if (tok.kind === "ident" && isApi(tok.value)) {
      if (dotted && baseIsPlain(i - 1)) continue;
      if (!dotted && atKey(tokens, i) && tokens[i + 1]?.kind === "colon") {
        if (bindsOrCarries(tokens, i + 2)) return true;
        continue;
      }
      if (NETWORK_APIS.has(tok.value) || mayCreateScript(tokens, tok.value, i + 1)) return true;
    } else if (tok.kind === "str" && isApi(tok.value)) {
      // `{'fetch': f}`
      if (atKey(tokens, i) && tokens[i + 1]?.kind === "colon" && bindsOrCarries(tokens, i + 2)) return true;
    } else if (tok.kind === "lBracket") {
      const name = constBracketKey(tokens, i);
      if (name === null || !isApi(name)) continue;
      const access = tokens[i - 1]?.kind === "optDot" ? i - 1 : i;
      if (atKey(tokens, i) && tokens[i + 3]?.kind === "colon") {
        // `{['fetch']: f}`
        if (bindsOrCarries(tokens, i + 4)) return true;
      } else if (readsMember(tokens, access) && !baseIsPlain(access) && (NETWORK_APIS.has(name) || mayCreateScript(tokens, name, i + 3))) {
        return true;
      }
    } else if (tok.kind === "ident" && tok.value === "Object") {
      // `Object.create(null)` is a plain dictionary; any other prototype may be a host object.
      const method = matchSimpleMemberName(tokens, i + 1);
      if (method?.name !== "create") continue;
      const open = method.next;
      const after = tokens[open + 2]?.kind;
      const fromNull = tokens[open]?.kind === "lParen" && identAt(tokens, open + 1) === "null" && (after === "rParen" || after === "comma");
      if (!fromNull) return true;
    }
  }
  return false;
}

interface Range {
  readonly start: number;
  readonly end: number;
}

/** One of EVERYDAY_NAMES the code declares, and where in the code (from, to) that declaration holds. */
interface Local {
  readonly name: string;
  readonly from: number;
  readonly to: number;
  /** The expression it takes its value from. A parameter has none: its value is the caller's. */
  readonly source: Range | null;
  readonly param: boolean;
}

/** A declared name, pattern or parameter list in [from, end), holding up to to. */
interface Declaration extends Omit<Local, "name"> {
  readonly end: number;
}

const MAX_LOCALS = 256;

/** The declarations that start at token i: a `const` / `let` / `var` entry at declareAt, or a parameter list. */
function declarationsAt(tokens: Toks, i: number, declareAt: number, scope: number): Declaration[] {
  const lists: Declaration[] = [];
  const at = tokens[declareAt];
  if (declareAt !== -1 && at !== undefined) {
    const end = at.kind === "lBrace" ? braceEnd(tokens, declareAt) : at.kind === "lBracket" ? findMatchingBracketEnd(tokens, declareAt) : at.kind === "ident" ? declareAt + 1 : -1;
    if (end !== -1) {
      const word = identAt(tokens, end);
      const takes = tokens[end]?.kind === "eq" || word === "of" || word === "in";
      lists.push({ from: declareAt, end, to: scope, source: takes ? { start: end + 1, end: operandEnd(tokens, end + 1) } : null, param: false });
    }
  }
  if (tokens[i]?.kind === "arrow" && i > 0) {
    const open = tokens[i - 1]?.kind === "rParen" ? findOpenerOf(tokens, i - 1) : i - 1;
    if (open !== -1) {
      const body = tokens[i + 1]?.kind === "lBrace" ? braceEnd(tokens, i + 1) : operandEnd(tokens, i + 1);
      lists.push({ from: open, end: i, to: body === -1 ? tokens.length : body, source: null, param: true });
    }
  }
  if (identAt(tokens, i) === "function") {
    const open = tokens[i + 1]?.kind === "lParen" ? i + 1 : tokens[i + 2]?.kind === "lParen" ? i + 2 : -1;
    const close = open === -1 ? -1 : findMatchingParenEnd(tokens, open);
    const body = close === -1 ? -1 : braceEnd(tokens, close);
    if (body !== -1) lists.push({ from: open, end: close, to: body, source: null, param: true });
  }
  return lists;
}

/** Whether the name at p in a declaration from from is bound: a key that renames (`{ top: t }`) or a default (`a = top`) is not. */
function bindsName(tokens: Toks, p: number, from: number): boolean {
  if (tokens[p + 1]?.kind === "colon") return false;
  return !(p > from && ((isDot(tokens[p - 1]) && !isSpreadEnd(tokens, p - 1)) || tokens[p - 1]?.kind === "eq"));
}

/**
 * The everyday names declared by `const`, `let`, `var` and parameter lists. Past a fixed amount of work it answers none,
 * which only refuses more.
 */
function collectLocals(tokens: Toks): Local[] {
  const locals: Local[] = [];
  let budget = tokens.length * 4;
  // The end of each open brace, and per open group whether a declaration list runs in it.
  const scopes: number[] = [];
  const declaring: boolean[] = [false];
  for (let i = 0; i < tokens.length; i += 1) {
    const tok = tokens[i] as EvalTok;
    let declareAt = -1;
    const top = declaring.length - 1;
    if (tok.kind === "lBrace") {
      const end = braceEnd(tokens, i);
      scopes.push(end === -1 ? tokens.length : end);
      declaring.push(false);
    } else if (tok.kind === "lParen" || tok.kind === "lBracket") declaring.push(false);
    else if (tok.kind === "rBrace") {
      scopes.pop();
      declaring.pop();
    } else if (tok.kind === "rParen" || tok.kind === "rBracket") declaring.pop();
    else if (tok.kind === "semi") {
      if (top >= 0) declaring[top] = false;
    } else if (tok.kind === "comma") {
      if (declaring[top] === true) declareAt = i + 1;
    } else if (tok.kind === "ident" && DECLARATORS.has(tok.value) && !isDot(tokens[i - 1])) {
      if (top >= 0) declaring[top] = true;
      declareAt = i + 1;
    }
    for (const list of declarationsAt(tokens, i, declareAt, scopes[scopes.length - 1] ?? tokens.length)) {
      const work = list.end - list.from + (list.source === null ? 0 : list.source.end - list.source.start);
      if (work > budget) return [];
      budget -= work;
      for (let p = list.from; p < list.end; p += 1) {
        const name = identAt(tokens, p);
        if (name === null || !EVERYDAY_NAMES.has(name) || !bindsName(tokens, p, list.from)) continue;
        if (locals.length === MAX_LOCALS) return [];
        locals.push({ name, from: list.from, to: list.to, source: list.source, param: list.param });
      }
    }
  }
  return locals;
}

/** Prefix counts over the tokens. */
class Counts {
  private readonly prefix: Int32Array;

  constructor(hits: ReadonlyArray<boolean>) {
    this.prefix = new Int32Array(hits.length + 1);
    hits.forEach((hit, i) => {
      this.prefix[i + 1] = (this.prefix[i] as number) + (hit ? 1 : 0);
    });
  }

  within(start: number, end: number): boolean {
    const last = Math.min(end, this.prefix.length - 1);
    return start < last && (this.prefix[last] as number) > (this.prefix[start] as number);
  }

  /** within, without the arguments of calls: what a call answers is not what it was given. */
  carried(tokens: Toks, start: number, end: number): boolean {
    let i = start;
    while (i < end) {
      const kind = tokens[i]?.kind;
      const close = kind === "lParen" ? findMatchingParenEnd(tokens, i) : kind === "lBracket" ? findMatchingBracketEnd(tokens, i) : kind === "lBrace" ? braceEnd(tokens, i) : i + 1;
      if (kind === "lParen" && close !== -1 && endsValue(tokens, i)) {
        i = close;
        continue;
      }
      // A group left open runs to the end of the range.
      const after = close === -1 ? end : close;
      if (this.within(i, after)) return true;
      i = after;
    }
    return false;
  }
}

/**
 * Rounds of following names assigned from an expression that holds a host value (`const w = window ?? self`), which the
 * alias analysis reads only when it is the whole expression.
 */
const NAME_ROUNDS = 8;

/**
 * Where the code uses a host object as a value of its own. A member read from one (`window.__STATE__`,
 * `document.querySelectorAll('a')`) is not such a use, and neither is `typeof`, a comparison, or an everyday name the code
 * declares itself from something else.
 */
function findHostValues(tokens: Toks, aliases: SensitiveAliases): Counts {
  const base = tokens.map((_tok, i) => isHostValue(tokens, i, aliases));
  let locals = collectLocals(tokens);
  const names = new Set<string>();
  let verdicts: ReadonlySet<string> = new Set();
  for (let round = 0; ; round += 1) {
    const found = countHostValues(tokens, base, locals, names, verdicts);
    if (round > NAME_ROUNDS) return found;
    // A declared name whose value holds a host object is one. A parameter may be handed any host object the code uses.
    const known = [locals.length, names.size, verdicts.size];
    verdicts = comparisonResults(tokens, found);
    const any = found.within(0, tokens.length);
    locals = locals.filter((local) => !((local.param && any) || (local.source !== null && found.carried(tokens, local.source.start, local.source.end))));
    for (let i = 1; i < tokens.length; i += 1) {
      if (tokens[i]?.kind !== "eq" && !(identAt(tokens, i) === "of" && inForHead(tokens, i))) continue;
      // `w = x`, `w ??= x`, `for (const w of x)`
      let at = i - 1;
      while (at > 0 && i - at < 3 && (tokens[at]?.kind === "other" || tokens[at]?.kind === "plus")) at -= 1;
      const name = identAt(tokens, at);
      if (name !== null && !isDot(tokens[at - 1]) && !names.has(name) && found.carried(tokens, i + 1, operandEnd(tokens, i + 1))) names.add(name);
    }
    if (known[0] === locals.length && known[1] === names.size && known[2] === verdicts.size) return found;
    if (round === NAME_ROUNDS) {
      locals = [];
      verdicts = new Set();
    }
  }
}

/**
 * The names only ever assigned the answer of a comparison (`const inFrame = window !== top`). The alias analysis reads such an
 * assignment up to the operator and takes the name for the window.
 */
function comparisonResults(tokens: Toks, found: Counts): Set<string> {
  const results = new Set<string>();
  const others = new Set<string>();
  const compared = new Counts(tokens.map((tok) => tok.kind === "cmp"));
  for (let i = 1; i < tokens.length; i += 1) {
    const name = tokens[i]?.kind === "eq" ? identAt(tokens, i - 1) : null;
    if (name === null) continue;
    const end = operandEnd(tokens, i + 1);
    (compared.within(i + 1, end) && !found.carried(tokens, i + 1, end) ? results : others).add(name);
  }
  for (const name of others) results.delete(name);
  return results;
}

function countHostValues(tokens: Toks, base: ReadonlyArray<boolean>, locals: ReadonlyArray<Local>, names: ReadonlySet<string>, verdicts: ReadonlySet<string>): Counts {
  return new Counts(
    base.map((host, i) => {
      const name = identAt(tokens, i);
      const local = host && name !== null && (verdicts.has(name) || locals.some((l) => l.name === name && l.from <= i && i < l.to));
      return (host && !local) || (name !== null && names.has(name) && standsAlone(tokens, i, i + 1));
    }),
  );
}

/** Whether the `of` at at follows a name at the start of a `for (` head. */
function inForHead(tokens: Toks, at: number): boolean {
  const open = DECLARATORS.has(identAt(tokens, at - 2) ?? "") ? 3 : 2;
  const head = identAt(tokens, at - open - 1);
  return identAt(tokens, at - 1) !== null && tokens[at - open]?.kind === "lParen" && (head === "for" || head === "await");
}

/**
 * Whether the value in [start, end) is used itself: not a member name, key or arrow parameter, not under `typeof`, not
 * compared, and not read from or called.
 */
function standsAlone(tokens: Toks, start: number, end: number): boolean {
  const next = tokens[end]?.kind;
  return !(
    (isDot(tokens[start - 1]) && !isSpreadEnd(tokens, start - 1)) ||
    identAt(tokens, start - 1) === "typeof" ||
    tokens[start - 1]?.kind === "cmp" ||
    next === "cmp" || next === "dot" || next === "optDot" || next === "lParen" || next === "lBracket" || next === "arrow" || next === "eq" ||
    (next === "colon" && atKey(tokens, start))
  );
}

/** Whether the dot at pos is the last of `...`. */
const isSpreadEnd = (tokens: Toks, pos: number): boolean =>
  tokens[pos]?.kind === "dot" && tokens[pos - 1]?.kind === "dot" && tokens[pos - 2]?.kind === "dot";

/** Whether the expression that starts at i, or the member named there, is a host object used itself. */
function isHostValue(tokens: Toks, i: number, aliases: SensitiveAliases): boolean {
  const name = identAt(tokens, i);
  // A group or array that holds a host object holds the name of one too.
  if (name === null) return false;
  if (isDot(tokens[i - 1]) && !isSpreadEnd(tokens, i - 1)) {
    // `frame.contentWindow`, whatever `frame` is.
    const next = tokens[i + 1]?.kind;
    const isHostProp = aliases.docProps.has(name) || aliases.globalProps.has(name) || aliases.navProps.has(name) || aliases.perfProps.has(name);
    return isHostProp && next !== "dot" && next !== "optDot" && next !== "lParen" && next !== "lBracket" && next !== "eq";
  }
  const walk = walkHostChain(tokens, i, tokens.length, aliases);
  return walk.kind !== null && standsAlone(tokens, i, walk.cur);
}

/**
 * The end of the expression at start with all its operators (`a ?? b`, `c ? a : b`): the first `,`, `;`, `=`, `=>` or closer, or
 * the first value that follows another one, which starts the next statement.
 */
function operandEnd(tokens: Toks, start: number): number {
  let i = start;
  let afterValue = false;
  while (i < tokens.length) {
    const tok = tokens[i] as EvalTok;
    let end: number;
    switch (tok.kind) {
      case "comma": case "semi": case "eq": case "arrow": case "rParen": case "rBracket": case "rBrace":
        return i;
      case "lParen":
        end = findMatchingParenEnd(tokens, i);
        break;
      case "lBracket":
        end = findMatchingBracketEnd(tokens, i);
        break;
      case "lBrace":
        if (afterValue) return i;
        end = braceEnd(tokens, i);
        break;
      case "str": case "num":
        if (afterValue) return i;
        end = i + 1;
        break;
      case "ident": {
        const member = i > start && isDot(tokens[i - 1]);
        if (!member && (tok.value === "in" || tok.value === "instanceof")) {
          afterValue = false;
          i += 1;
          continue;
        }
        if (!member && PREFIX_WORDS.has(tok.value)) {
          i += 1;
          continue;
        }
        if (afterValue && !member) return i;
        end = i + 1;
        break;
      }
      default:
        afterValue = false;
        i += 1;
        continue;
    }
    if (end === -1) return tokens.length;
    afterValue = true;
    i = end;
  }
  return i;
}

/** Where the call of a method that reads a host's properties would open: the end of its name at i, else -1. */
function readerNameEnd(tokens: Toks, i: number): number {
  const tok = tokens[i] as EvalTok;
  if (tok.kind === "ident") return HOST_READERS.has(tok.value) ? i + 1 : -1;
  if (tok.kind !== "lBracket" || !readsMember(tokens, i)) return -1;
  const key = constBracketKey(tokens, i);
  return key !== null && !HOST_READERS.has(key) ? -1 : findMatchingBracketEnd(tokens, i);
}

/**
 * Whether the code hands a host object to a method that copies, lists or inherits its properties
 * (`Object.entries(window)`, `Reflect.ownKeys(document)`), alone or as one operand (`window ?? {}`), to a method whose name is
 * computed (`Object[m](window)`), spreads one into an object literal or makes one a prototype. namesHost says whether a host
 * object is named anywhere: then such a method used as a value, or `Object` / `Reflect` under another name or read by a
 * computed key, counts too.
 */
export function readsHostWholesale(tokens: Toks, aliases: SensitiveAliases, namesHost: boolean): boolean {
  const hosts = findHostValues(tokens, aliases);
  // The `__proto__` values already checked end here.
  let protoEnd = 0;
  // Whether each group open at this point is a brace.
  const groups: boolean[] = [];
  for (let i = 0; i < tokens.length; i += 1) {
    const tok = tokens[i] as EvalTok;
    if (tok.kind === "lBrace") groups.push(true);
    else if (tok.kind === "lParen" || tok.kind === "lBracket") groups.push(false);
    else if (tok.kind === "rBrace" || tok.kind === "rParen" || tok.kind === "rBracket") groups.pop();
    else if (tok.kind === "dot") {
      if (groups[groups.length - 1] === true && atKey(tokens, i) && isSpreadEnd(tokens, i + 2) && hosts.within(i + 3, operandEnd(tokens, i + 3))) return true;
    } else if ((tok.kind === "ident" || tok.kind === "str") && tok.value === "__proto__") {
      // `{ __proto__: x }`, `o.__proto__ = x`, `o['__proto__'] = x`
      const after = i + (tokens[i + 1]?.kind === "rBracket" ? 2 : 1);
      if (after >= protoEnd && (tokens[after]?.kind === "colon" || tokens[after]?.kind === "eq")) {
        protoEnd = operandEnd(tokens, after + 1);
        if (hosts.within(after + 1, protoEnd)) return true;
      }
    }
    const nameEnd = readerNameEnd(tokens, i);
    const open = nameEnd === -1 ? -1 : skipOptDot(tokens, nameEnd);
    if (open !== -1 && tokens[open]?.kind === "lParen") {
      const close = findMatchingParenEnd(tokens, open);
      if (close === -1 || hosts.within(open + 1, close - 1)) return true;
    }
    if (!namesHost || tok.kind !== "ident" || (tok.value !== "Object" && tok.value !== "Reflect")) continue;
    const keyAt = skipOptDot(tokens, i + 1);
    const computed = tokens[keyAt]?.kind === "lBracket" && constBracketKey(tokens, keyAt) === null;
    const reader = matchMethodAfter(tokens, i + 1, HOST_READERS);
    const readAsValue = reader !== -1 && tokens[skipOptDot(tokens, reader)]?.kind !== "lParen";
    if (computed || readAsValue || passedOn(tokens, i)) return true;
  }
  return false;
}

/**
 * Whether the identifier at i is assigned, passed or returned as a value (`const O = Object`,
 * `(o => o.entries(window))(Object)`) rather than called, read from or compared.
 */
function passedOn(tokens: Toks, i: number): boolean {
  const next = tokens[i + 1]?.kind;
  if (next === "dot" || next === "optDot" || next === "lParen" || next === "lBracket") return false;
  const before = tokens[i - 1]?.kind;
  return before === "eq" || before === "lParen" || before === "comma" || before === "lBracket" || before === "colon" || before === "arrow";
}
