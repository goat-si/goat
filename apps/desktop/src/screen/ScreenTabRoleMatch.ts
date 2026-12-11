// Unified role selector parser and matcher (aligned with prelude.js getByRole):
// supports case-insensitive NFC-normalized substring default, exact (`s`/`exact`), and linear-safe `/pattern/flags` RegExp.
import type { Observation, ObservedElement } from "../preview/automation/Observation.ts";

interface ParsedRoleSelector {
  readonly role: string;
  readonly name?: string;
  readonly exact?: boolean;
  readonly regex?: { readonly source: string; readonly flags: string };
}

const MAX_REGEX_SOURCE_LEN = 256;
const MAX_REGEX_QUANTIFIER_BOUND = 64;
const MAX_NFA_STATES = 1024;
const MAX_CANDIDATE_MATCH_CHARS = 1024;

const normRoleText = (s: string): string => s.normalize("NFC").replace(/\s+/g, " ").trim();

type NfaAst =
  | { readonly kind: "empty" }
  | { readonly kind: "char"; readonly src: string }
  | { readonly kind: "anchor"; readonly op: "^" | "$" | "b" | "B" }
  | { readonly kind: "seq"; readonly items: ReadonlyArray<NfaAst> }
  | { readonly kind: "alt"; readonly branches: ReadonlyArray<NfaAst> }
  | { readonly kind: "rep"; readonly child: NfaAst; readonly min: number; readonly max: number };

type NfaState =
  | { readonly kind: "split"; out1: number; out2: number }
  | { readonly kind: "char"; readonly test: (ch: string) => boolean; out1: number }
  | { readonly kind: "anchor"; readonly op: "^" | "$" | "b" | "B"; out1: number }
  | { readonly kind: "match" };

function parseLinearRegexAst(source: string, unicode: boolean): NfaAst | null {
  if (source.length === 0 || source.length > MAX_REGEX_SOURCE_LEN) return null;
  let pos = 0;

  const parseEscapeAtom = (): string | null => {
    const start = pos;
    pos += 1;
    const ch = source[pos];
    if (ch === undefined) return null;
    // Reject numeric backreferences (\1..\9) and named backreferences (\k<...>).
    if ((ch >= "1" && ch <= "9") || ch === "k") return null;
    pos += 1;
    if (ch === "x") {
      if (pos + 2 > source.length) return null;
      pos += 2;
    } else if (ch === "u") {
      if (source[pos] === "{") {
        const close = source.indexOf("}", pos + 1);
        if (close === -1) return null;
        pos = close + 1;
      } else {
        if (pos + 4 > source.length) return null;
        pos += 4;
      }
    } else if (ch === "p" || ch === "P") {
      if (source[pos] !== "{") return null;
      const close = source.indexOf("}", pos + 1);
      if (close === -1) return null;
      pos = close + 1;
    } else if (ch === "c") {
      if (pos >= source.length) return null;
      pos += 1;
    }
    return source.slice(start, pos);
  };

  const parseCharClass = (): string | null => {
    const start = pos;
    pos += 1;
    while (pos < source.length) {
      const ch = source[pos];
      if (ch === "\\") {
        if (pos + 1 >= source.length) return null;
        pos += 2;
        continue;
      }
      if (ch === "]") {
        pos += 1;
        return source.slice(start, pos);
      }
      pos += 1;
    }
    return null;
  };

  const parseAtom = (): NfaAst | null => {
    const ch = source[pos];
    if (ch === undefined || ch === "|" || ch === ")") return null;
    if (ch === "*" || ch === "+" || ch === "?") return null;
    if (ch === "^") {
      pos += 1;
      return { kind: "anchor", op: "^" };
    }
    if (ch === "$") {
      pos += 1;
      return { kind: "anchor", op: "$" };
    }
    if (ch === "(") {
      pos += 1;
      if (source[pos] === "?") {
        const next = source[pos + 1];
        if (next === ":") {
          pos += 2;
        } else if (next === "<" && source[pos + 2] !== "=" && source[pos + 2] !== "!") {
          const closeAngle = source.indexOf(">", pos + 2);
          if (closeAngle === -1 || closeAngle === pos + 2) return null;
          const groupName = source.slice(pos + 2, closeAngle);
          if (!/^[A-Za-z_$][A-Za-z0-9_$]*$/.test(groupName)) return null;
          pos = closeAngle + 1;
        } else {
          // Reject lookarounds (`(?=`, `(?!`, `(?<=`, `(?<!`) and unsupported group modifiers.
          return null;
        }
      }
      const inner = parseAlt();
      if (!inner || source[pos] !== ")") return null;
      pos += 1;
      return inner;
    }
    if (ch === "[") {
      const cls = parseCharClass();
      return cls ? { kind: "char", src: cls } : null;
    }
    if (ch === "\\") {
      const next = source[pos + 1];
      if (next === "b" || next === "B") {
        pos += 2;
        return { kind: "anchor", op: next };
      }
      const esc = parseEscapeAtom();
      return esc ? { kind: "char", src: esc } : null;
    }
    const code = source.charCodeAt(pos);
    if (unicode && code >= 0xd800 && code <= 0xdbff && pos + 1 < source.length) {
      const low = source.charCodeAt(pos + 1);
      if (low >= 0xdc00 && low <= 0xdfff) {
        const pair = source.slice(pos, pos + 2);
        pos += 2;
        return { kind: "char", src: pair };
      }
    }
    pos += 1;
    return { kind: "char", src: ch };
  };

  const parseFactor = (): NfaAst | null => {
    const atom = parseAtom();
    if (!atom) return null;
    const ch = source[pos];
    let min = -1;
    let max = -1;
    if (ch === "*") {
      min = 0;
      max = Infinity;
      pos += 1;
    } else if (ch === "+") {
      min = 1;
      max = Infinity;
      pos += 1;
    } else if (ch === "?") {
      min = 0;
      max = 1;
      pos += 1;
    } else if (ch === "{") {
      const close = source.indexOf("}", pos + 1);
      if (close > pos + 1) {
        const m = /^(\d+)(?:,(\d*))?$/.exec(source.slice(pos + 1, close));
        if (m) {
          min = Number(m[1]);
          max = m[2] === undefined ? min : m[2] === "" ? Infinity : Number(m[2]);
          if (min > MAX_REGEX_QUANTIFIER_BOUND || (Number.isFinite(max) && max > MAX_REGEX_QUANTIFIER_BOUND) || max < min) {
            return null;
          }
          pos = close + 1;
        }
      }
    }
    if (min === -1) return atom;
    if (atom.kind === "anchor") return null;
    if (source[pos] === "?") pos += 1; // Non-greedy modifier (same boolean match result)
    // Reject chained quantifiers (e.g. a++, a+*).
    const after = source[pos];
    if (after === "*" || after === "+" || after === "?") return null;
    return { kind: "rep", child: atom, min, max };
  };

  const parseSeq = (): NfaAst | null => {
    const items: NfaAst[] = [];
    while (pos < source.length && source[pos] !== "|" && source[pos] !== ")") {
      const factor = parseFactor();
      if (!factor) return null;
      items.push(factor);
    }
    if (items.length === 0) return { kind: "empty" };
    return items.length === 1 ? (items[0] as NfaAst) : { kind: "seq", items };
  };

  const parseAlt = (): NfaAst | null => {
    const branches: NfaAst[] = [];
    const first = parseSeq();
    if (!first) return null;
    branches.push(first);
    while (source[pos] === "|") {
      pos += 1;
      const next = parseSeq();
      if (!next) return null;
      branches.push(next);
    }
    return branches.length === 1 ? (branches[0] as NfaAst) : { kind: "alt", branches };
  };

  const root = parseAlt();
  return root && pos === source.length ? root : null;
}

/**
 * Compiles a regular expression to a guaranteed linear-time O(|states| * |text|) Thompson NFA matcher.
 * Zero backtracking: immune to all ReDoS classes (nested quantifiers, quantified alternations, and flat overlapping quantifiers).
 */
function compileLinearRegex(source: string, flags: string): ((text: string) => boolean) | null {
  if (!/^[imsu]*$/.test(flags)) return null;
  try {
    new RegExp(source, flags);
  } catch {
    return null;
  }
  const unicode = flags.includes("u");
  const ast = parseLinearRegexAst(source, unicode);
  if (!ast) return null;

  const ignoreCase = flags.includes("i");
  const multiline = flags.includes("m");
  const dotAll = flags.includes("s");
  const charFlags = `${ignoreCase ? "i" : ""}${dotAll ? "s" : ""}${unicode ? "u" : ""}`;
  const states: NfaState[] = [];
  let overflow = false;
  let emitSteps = 0;

  const addState = (st: NfaState): number => {
    if (states.length >= MAX_NFA_STATES) {
      overflow = true;
      return -1;
    }
    states.push(st);
    return states.length - 1;
  };

  const makeCharTest = (src: string): ((ch: string) => boolean) => {
    if (src === ".") {
      return dotAll ? () => true : (ch) => ch !== "\n" && ch !== "\r" && ch !== "\u2028" && ch !== "\u2029";
    }
    if (src.length === 1 && !ignoreCase) {
      return (ch) => ch === src;
    }
    const single = new RegExp(`^(?:${src})$`, charFlags);
    return (ch) => single.test(ch);
  };

  const emit = (node: NfaAst, next: number): number => {
    emitSteps += 1;
    if (overflow || emitSteps > MAX_NFA_STATES * 4) {
      overflow = true;
      return -1;
    }
    switch (node.kind) {
      case "empty":
        return next;
      case "char":
        return addState({ kind: "char", test: makeCharTest(node.src), out1: next });
      case "anchor":
        return addState({ kind: "anchor", op: node.op, out1: next });
      case "seq": {
        let cur = next;
        for (let i = node.items.length - 1; i >= 0; i -= 1) {
          cur = emit(node.items[i] as NfaAst, cur);
          if (overflow) return -1;
        }
        return cur;
      }
      case "alt": {
        let cur = emit(node.branches[node.branches.length - 1] as NfaAst, next);
        for (let i = node.branches.length - 2; i >= 0; i -= 1) {
          const left = emit(node.branches[i] as NfaAst, next);
          cur = addState({ kind: "split", out1: left, out2: cur });
          if (overflow) return -1;
        }
        return cur;
      }
      case "rep": {
        if (node.max === 0 || node.child.kind === "empty") return next;
        let cur = next;
        if (node.max === Infinity) {
          const splitId = addState({ kind: "split", out1: -1, out2: cur });
          if (overflow) return -1;
          const bodyStart = emit(node.child, splitId);
          if (overflow) return -1;
          (states[splitId] as { kind: "split"; out1: number; out2: number }).out1 = bodyStart;
          cur = splitId;
        } else {
          for (let i = 0; i < node.max - node.min; i += 1) {
            const branchStart = emit(node.child, cur);
            cur = addState({ kind: "split", out1: branchStart, out2: cur });
            if (overflow) return -1;
          }
        }
        for (let i = 0; i < node.min; i += 1) {
          cur = emit(node.child, cur);
          if (overflow) return -1;
        }
        return cur;
      }
    }
  };

  const matchId = addState({ kind: "match" });
  const startId = emit(ast, matchId);
  if (overflow || startId < 0) return null;

  const isWord = (ch: string | undefined): boolean => ch !== undefined && /^[A-Za-z0-9_]$/.test(ch);
  const visited = new Int32Array(states.length);
  let gen = 0;

  return (rawText: string): boolean => {
    const truncated = rawText.length > MAX_CANDIDATE_MATCH_CHARS;
    const clipped = truncated ? rawText.slice(0, MAX_CANDIDATE_MATCH_CHARS) : rawText;
    const chars = unicode ? Array.from(clipped) : clipped.split("");
    const len = chars.length;

    const anchorOk = (op: "^" | "$" | "b" | "B", p: number): boolean => {
      if (op === "^") return p === 0 || (multiline && (chars[p - 1] === "\n" || chars[p - 1] === "\r"));
      if (op === "$") return (p === len && !truncated) || (multiline && (chars[p] === "\n" || chars[p] === "\r"));
      const before = isWord(p > 0 ? chars[p - 1] : undefined);
      const after = isWord(p < len ? chars[p] : undefined);
      return op === "b" ? before !== after : before === after;
    };

    let current: number[] = [];
    let nextList: number[] = [];

    const addClosure = (id: number, list: number[], p: number, stamp: number): boolean => {
      const stack = [id];
      while (stack.length > 0) {
        const s = stack.pop() as number;
        if (s < 0 || visited[s] === stamp) continue;
        visited[s] = stamp;
        const st = states[s];
        if (!st) continue;
        if (st.kind === "match") return true;
        if (st.kind === "split") {
          stack.push(st.out2, st.out1);
        } else if (st.kind === "anchor") {
          if (anchorOk(st.op, p)) stack.push(st.out1);
        } else {
          list.push(s);
        }
      }
      return false;
    };

    gen += 1;
    if (addClosure(startId, current, 0, gen)) return true;

    for (let p = 0; p < len; p += 1) {
      const ch = chars[p] as string;
      nextList.length = 0;
      gen += 1;
      for (let i = 0; i < current.length; i += 1) {
        const st = states[current[i] as number];
        if (st && st.kind === "char" && st.test(ch)) {
          if (addClosure(st.out1, nextList, p + 1, gen)) return true;
        }
      }
      if (addClosure(startId, nextList, p + 1, gen)) return true;
      const swap = current;
      current = nextList;
      nextList = swap;
    }
    return false;
  };
}

export function parseRoleSelector(selector: string): ParsedRoleSelector | null {
  const trimmed = selector.trim();
  const reMatch = /^role=([a-zA-Z0-9_-]+)\[name=\/(.{1,256})\/([imsu]*)\]$/.exec(trimmed);
  if (reMatch) {
    const role = reMatch[1]?.toLowerCase();
    const source = reMatch[2];
    const flags = reMatch[3] ?? "";
    if (!role || !source || !compileLinearRegex(source, flags)) return null;
    return { role, regex: { source, flags } };
  }
  const match = /^role=([a-zA-Z0-9_-]+)(?:\[name=("(?:[^"\\]|\\.)*")(?:\s+(s|i|exact))?\])?$/.exec(trimmed);
  if (!match) return null;
  const role = match[1]?.toLowerCase();
  if (!role) return null;
  if (match[2] === undefined) return { role };
  try {
    const name = JSON.parse(match[2]) as unknown;
    const mode = match[3];
    return typeof name === "string" ? { role, name, exact: mode === "s" || mode === "exact" } : null;
  } catch {
    return null;
  }
}

export function findByRoleSelector(obs: Observation, parsed: ParsedRoleSelector): ObservedElement | null {
  const reTest = parsed.regex ? compileLinearRegex(parsed.regex.source, parsed.regex.flags) : null;
  const needle = parsed.name !== undefined ? normRoleText(parsed.name) : undefined;
  const matches = (raw: string | undefined): boolean => {
    if (raw === undefined) return false;
    const got = normRoleText(raw);
    if (reTest) return reTest(got);
    if (needle === undefined) return true;
    return parsed.exact === true ? got === needle : got.toLowerCase().includes(needle.toLowerCase());
  };
  return (
    obs.elements.find(
      (el) =>
        el.role.toLowerCase() === parsed.role &&
        ((parsed.name === undefined && reTest === null) || matches(el.name) || matches(el.text)),
    ) ?? null
  );
}
