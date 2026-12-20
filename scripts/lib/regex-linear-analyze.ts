// Static super-linear backtracking check for one regular expression (Rule 3 of the rich-content regex audit).
//
// The pattern becomes a position automaton: every character atom is a state, and the JavaScript engine itself decides
// which sample characters each atom matches (so case folding, \s, \p{..} and class ranges follow the engine). A search
// that is not anchored or sticky retries at every start index; that retry is a looping start state in front of the
// pattern. A backtracking matcher takes super-linear time when, before a part of the pattern that can still fail:
//   - one loop can read the same text along two different paths (exponential), or
//   - two different loops can each repeat the same text and the first can reach the second on it (polynomial).
// The start state is one of those loops, which is how unanchored trailing-run trims (/\s+$/) and unanchored scans
// (/<!--[\s\S]*?-->/, /\[([^\]]+)\]\(/) show up. A shape is dropped when the repeated text itself completes a match
// (/\n\s*\n/ on "\n \n"), or when the loop reads every character up to a closing $ (/[\s\S]*$/), since the engine then
// stops at the first try. Lookarounds whose body is one character atom ((?=[ \t]), (?<!\x60)) restrict the next or the
// previous character; other lookarounds count as always passing. Back references read their group's characters, and
// {n,m} with a bound above 16 counts as 16 repeats.
import { parseRegex, RegexParseError, type RegexNode } from "./regex-linear-parse.ts";

export type RegexLinearFamily =
  | "trailing-run-trim"
  | "unanchored-run"
  | "unanchored-scan"
  | "tempered-envelope"
  | "overlapping-quantifiers"
  | "ambiguous-loop"
  | "unparsed";

export interface RegexLinearFinding {
  readonly family: RegexLinearFamily;
  readonly growth: "polynomial" | "exponential" | "unknown";
  /** Text read before the repeated part (empty when the retry at every start index is the first loop). */
  readonly prefix: string;
  /** Text the two loops (or the two paths) both repeat; prefix + pump repeated n times + a failing tail is a probe. */
  readonly pump: string;
  readonly detail: string;
}

const START = 1; // ^ without m
const END = 2; // $ without m
const LINE_START = 4; // ^ with m
const LINE_END = 8; // $ with m
const CONDITION = 16; // \b, \B, lookaround, back reference

const REPEAT_CAP = 16;
const MAX_STATES = 4000;
const LINE_TERMINATORS = [0x0a, 0x0d, 0x2028, 0x2029];

const BASE_SAMPLES: readonly number[] = (() => {
  const out: number[] = [];
  for (let cp = 0x20; cp < 0x7f; cp++) out.push(cp);
  for (let cp = 0; cp < 0x20; cp++) out.push(cp);
  for (let cp = 0x7f; cp <= 0xff; cp++) out.push(cp);
  out.push(
    0x100, 0x130, 0x131, 0x17f, 0x391, 0x3b1, 0x410, 0x430, 0x5d0, 0x627, 0x905, 0xe01, 0x1100, 0x1680, 0x180e,
    0x2000, 0x2001, 0x2002, 0x2003, 0x2004, 0x2005, 0x2006, 0x2007, 0x2008, 0x2009, 0x200a, 0x200b, 0x200c, 0x200d,
    0x2028, 0x2029, 0x202f, 0x205f, 0x2060, 0x20ac, 0x2122, 0x212a, 0x2192, 0x2500, 0x3000, 0x3042, 0x30a2, 0x4e00,
    0xac00, 0xd7a3, 0xd800, 0xdbff, 0xdc00, 0xdfff, 0xe000, 0xe001, 0xf8ff, 0xfeff, 0xff01, 0xfffd, 0xffff,
    0x10000, 0x1d400, 0x1f600, 0xe0001, 0x10ffff,
  );
  return out;
})();

type Bits = Uint32Array<ArrayBuffer>;

/** items[index], or a RangeError: the automaton only indexes states and words it created. */
function at<T>(items: ArrayLike<T>, index: number): T {
  const item = items[index];
  if (item === undefined) throw new RangeError("regex-linear: index " + index + " is out of range");
  return item;
}

function word(a: Bits, i: number): number {
  return a[i] ?? 0;
}

function setBit(a: Bits, index: number) {
  a[index >>> 5] = word(a, index >>> 5) | (1 << (index & 31));
}

interface Universe {
  readonly points: readonly number[];
  readonly words: number;
  readonly full: Bits;
  readonly lines: Bits;
}

function bitsAnd(a: Bits, b: Bits): Bits {
  const out = new Uint32Array(a.length);
  for (let i = 0; i < a.length; i++) out[i] = word(a, i) & word(b, i);
  return out;
}

function bitsOr(a: Bits, b: Bits): Bits {
  const out = new Uint32Array(a.length);
  for (let i = 0; i < a.length; i++) out[i] = word(a, i) | word(b, i);
  return out;
}

function bitsMinus(a: Bits, b: Bits): Bits {
  const out = new Uint32Array(a.length);
  for (let i = 0; i < a.length; i++) out[i] = word(a, i) & ~word(b, i);
  return out;
}

function bitsAny(a: Bits): boolean {
  for (const word of a) if (word !== 0) return true;
  return false;
}

function bitsCovers(a: Bits, b: Bits): boolean {
  for (let i = 0; i < a.length; i++) if ((word(a, i) & word(b, i)) >>> 0 !== word(b, i)) return false;
  return true;
}

function bitsFirst(a: Bits): number {
  for (let i = 0; i < a.length; i++) {
    const w = word(a, i);
    if (w !== 0) return i * 32 + 31 - Math.clz32(w & -w);
  }
  return -1;
}

function bitsHas(a: Bits, index: number): boolean {
  return (word(a, index >>> 5) & (1 << (index & 31))) !== 0;
}

function collectCodePoints(node: RegexNode, add: (cp: number) => void) {
  if (node.kind === "char") for (const cp of node.codePoints) [cp, cp - 1, cp + 1].forEach(add);
  else if (node.kind === "seq") node.items.forEach((item) => collectCodePoints(item, add));
  else if (node.kind === "alt") node.alts.forEach((alt) => collectCodePoints(alt, add));
  else if (node.kind === "group" || node.kind === "quant" || node.kind === "look") collectCodePoints(node.body, add);
}

function universeFor(root: RegexNode, unicode: boolean): Universe {
  const seen = new Set<number>();
  const points: number[] = [];
  const add = (cp: number) => {
    if (cp < 0 || cp > (unicode ? 0x10ffff : 0xffff) || seen.has(cp)) return;
    seen.add(cp);
    points.push(cp);
  };
  for (const cp of BASE_SAMPLES) add(cp);
  collectCodePoints(root, add);
  const words = Math.ceil(points.length / 32);
  const full = new Uint32Array(words);
  const lines = new Uint32Array(words);
  points.forEach((cp, index) => {
    setBit(full, index);
    if (LINE_TERMINATORS.includes(cp)) setBit(lines, index);
  });
  return { points, words, full, lines };
}

function charBits(universe: Universe, source: string, flags: string): Bits {
  const matcher = new RegExp("^(?:" + source + ")$", flags.replace(/[dgmy]/gu, ""));
  const unicode = /[uv]/u.test(flags);
  const out = new Uint32Array(universe.words);
  universe.points.forEach((cp, index) => {
    const text = unicode ? String.fromCodePoint(cp) : String.fromCharCode(cp);
    if (matcher.test(text)) setBit(out, index);
  });
  return out;
}

/** A character restriction from a one-atom lookaround; atStart says whether the start of input passes a lookbehind. */
interface Constraint {
  readonly bits: Bits;
  readonly atStart: boolean;
}

interface Entry {
  readonly pos: number;
  readonly mask: number;
  readonly mult: number;
  /** Interned lookahead restriction on the next character (0 = none). */
  readonly ahead: number;
  /** Interned lookbehind restriction on the previous character (0 = none). */
  readonly behind: number;
}

type Empty = Omit<Entry, "pos">;

interface Fragment {
  readonly first: readonly Entry[];
  readonly last: readonly Entry[];
  readonly nullable: readonly Empty[];
}

const EPSILON: Fragment = { first: [], last: [], nullable: [{ mask: 0, mult: 1, ahead: 0, behind: 0 }] };

function entryKey(entry: Empty & { pos?: number }): string {
  return (entry.pos ?? -1) + ":" + entry.mask + ":" + entry.ahead + ":" + entry.behind;
}

function merge<T extends Empty>(entries: readonly T[]): T[] {
  const byKey = new Map<string, T>();
  for (const entry of entries) {
    const key = entryKey(entry);
    const prior = byKey.get(key);
    byKey.set(key, prior ? { ...entry, mult: Math.min(2, prior.mult + entry.mult) } : entry);
  }
  return [...byKey.values()];
}

interface Position {
  readonly bits: Bits;
  readonly label: string;
  readonly tempered: boolean;
}

interface Edge {
  readonly to: number;
  readonly mask: number;
  readonly mult: number;
  readonly ahead: number;
  readonly behind: number;
}

class AutomatonBuilder {
  readonly positions: Position[] = [];
  readonly edges = new Map<number, Map<string, Edge>>();
  readonly constraints: Constraint[] = [{ bits: new Uint32Array(0), atStart: true }];
  private readonly constraintIds = new Map<string, number>();
  private readonly groupBits = new Map<number | string, Bits>();
  private readonly memo = new Map<string, Bits>();
  private readonly universe: Universe;
  private readonly groupNames: ReadonlyMap<string, number>;

  constructor(universe: Universe, groupNames: ReadonlyMap<string, number>) {
    this.universe = universe;
    this.groupNames = groupNames;
  }

  private intern(constraint: Constraint): number {
    const key = constraint.atStart + ":" + constraint.bits.join(",");
    let id = this.constraintIds.get(key);
    if (id === undefined) {
      id = this.constraints.length;
      this.constraints.push(constraint);
      this.constraintIds.set(key, id);
    }
    return id;
  }

  private both(a: number, b: number): number {
    if (a === 0 || a === b) return b;
    if (b === 0) return a;
    const x = at(this.constraints, a);
    const y = at(this.constraints, b);
    return this.intern({ bits: bitsAnd(x.bits, y.bits), atStart: x.atStart && y.atStart });
  }

  private join<T extends Empty, U extends Empty>(x: T, y: U): Empty {
    return { mask: x.mask | y.mask, mult: x.mult * y.mult, ahead: this.both(x.ahead, y.ahead), behind: this.both(x.behind, y.behind) };
  }

  private bits(node: RegexNode & { kind: "char" }): Bits {
    const key = node.flags + "\u0000" + node.source;
    let bits = this.memo.get(key);
    if (!bits) this.memo.set(key, (bits = charBits(this.universe, node.source, node.flags)));
    return bits;
  }

  private addPosition(bits: Bits, label: string, tempered: boolean): number {
    if (this.positions.length >= MAX_STATES) throw new RegexParseError("pattern expands to more than " + MAX_STATES + " states");
    this.positions.push({ bits, label, tempered });
    return this.positions.length - 1;
  }

  private link(l: Entry, f: Entry) {
    const joined = this.join(l, f);
    let out = this.edges.get(l.pos);
    if (!out) this.edges.set(l.pos, (out = new Map()));
    const key = entryKey({ ...joined, pos: f.pos });
    const prior = out.get(key);
    out.set(key, { to: f.pos, mask: joined.mask, ahead: joined.ahead, behind: joined.behind, mult: Math.min(2, (prior?.mult ?? 0) + joined.mult) });
  }

  private concat(a: Fragment, b: Fragment): Fragment {
    for (const l of a.last) for (const f of b.first) this.link(l, f);
    const first: Entry[] = [...a.first];
    for (const n of a.nullable) for (const f of b.first) first.push({ ...this.join(n, f), pos: f.pos });
    const last: Entry[] = [...b.last];
    for (const n of b.nullable) for (const l of a.last) last.push({ ...this.join(l, n), pos: l.pos });
    const nullable: Empty[] = [];
    for (const x of a.nullable) for (const y of b.nullable) nullable.push(this.join(x, y));
    return { first: merge(first), last: merge(last), nullable: merge(nullable) };
  }

  private loop(fragment: Fragment, nullable: boolean): Fragment {
    for (const l of fragment.last) for (const f of fragment.first) this.link(l, f);
    return { ...fragment, nullable: nullable ? merge([...fragment.nullable, ...EPSILON.nullable]) : fragment.nullable };
  }

  build(node: RegexNode, tempered: boolean): Fragment {
    switch (node.kind) {
      case "char": {
        const pos = this.addPosition(this.bits(node), node.source, tempered);
        const entry = [{ pos, mask: 0, mult: 1, ahead: 0, behind: 0 }];
        return { first: entry, last: entry, nullable: [] };
      }
      case "seq":
        return node.items.reduce<Fragment>((acc, item) => this.concat(acc, this.build(item, tempered)), EPSILON);
      case "alt": {
        const parts = node.alts.map((alt) => this.build(alt, tempered));
        return {
          first: merge(parts.flatMap((p) => p.first)),
          last: merge(parts.flatMap((p) => p.last)),
          nullable: merge(parts.flatMap((p) => p.nullable)),
        };
      }
      case "group": {
        const from = this.positions.length;
        const fragment = this.build(node.body, tempered);
        if (node.capture !== null) {
          let bits = new Uint32Array(this.universe.words);
          for (let i = from; i < this.positions.length; i++) bits = bitsOr(bits, at(this.positions, i).bits);
          this.groupBits.set(node.capture, bits);
          if (node.name !== null) this.groupBits.set(node.name, bits);
        }
        return fragment;
      }
      case "assert": {
        const mask =
          node.type === "start" ? (node.multiline ? LINE_START : START) : node.type === "end" ? (node.multiline ? LINE_END : END) : CONDITION;
        return { first: [], last: [], nullable: [{ mask, mult: 1, ahead: 0, behind: 0 }] };
      }
      case "look": {
        const body = unwrapGroup(node.body);
        let ahead = 0;
        let behind = 0;
        if (body.kind === "char") {
          const bits = this.bits(body);
          const id = this.intern({ bits: node.negate ? bitsMinus(this.universe.full, bits) : bits, atStart: node.negate });
          if (node.behind) behind = id;
          else ahead = id;
        }
        return { first: [], last: [], nullable: [{ mask: CONDITION, mult: 1, ahead, behind }] };
      }
      case "backref": {
        const ref = typeof node.ref === "string" ? (this.groupNames.get(node.ref) ?? node.ref) : node.ref;
        const bits = this.groupBits.get(ref);
        const empty = { mask: CONDITION, mult: 1, ahead: 0, behind: 0 };
        if (!bits || !bitsAny(bits)) return { first: [], last: [], nullable: [empty] };
        const pos = this.addPosition(bits, "\\" + String(node.ref), tempered);
        const entry = [{ ...empty, pos }];
        return { first: entry, last: entry, nullable: [empty] };
      }
      case "quant": {
        const body = unwrapGroup(node.body);
        const temperedBody = tempered || (body.kind === "seq" && body.items[0]?.kind === "look");
        const copy = () => this.build(node.body, temperedBody);
        if (node.max === 0) return EPSILON;
        let fragment: Fragment = EPSILON;
        const required = Math.min(node.min, REPEAT_CAP);
        if (node.max === Number.POSITIVE_INFINITY) {
          for (let i = 0; i < required - 1; i++) fragment = this.concat(fragment, copy());
          return this.concat(fragment, this.loop(copy(), required === 0));
        }
        for (let i = 0; i < required; i++) fragment = this.concat(fragment, copy());
        const optionalTail = (count: number): Fragment => {
          if (count === 0) return EPSILON;
          const inner = this.concat(copy(), optionalTail(count - 1));
          return { ...inner, nullable: merge([...inner.nullable, ...EPSILON.nullable]) };
        };
        return this.concat(fragment, optionalTail(Math.min(node.max - node.min, REPEAT_CAP)));
      }
    }
  }
}

function unwrapGroup(node: RegexNode): RegexNode {
  return node.kind === "group" ? unwrapGroup(node.body) : node;
}

interface Transition {
  readonly to: number;
  readonly bits: Bits;
  readonly mult: number;
}

interface Automaton {
  readonly universe: Universe;
  readonly unicode: boolean;
  readonly positions: readonly Position[];
  readonly transitions: readonly Transition[][];
  readonly initial: number;
  readonly retry: ReadonlySet<number>;
  readonly safeAccept: ReadonlySet<number>;
  readonly trailingEnd: ReadonlySet<number>;
  readonly directFromRetry: ReadonlySet<number>;
}

function buildAutomaton(source: string, flags: string): Automaton {
  const parsed = parseRegex(source, flags);
  const unicode = /[uv]/u.test(flags);
  const universe = universeFor(parsed.root, unicode);
  const builder = new AutomatonBuilder(universe, parsed.groupNames);
  const root = builder.build(parsed.root, false);
  const { positions, constraints } = builder;
  const count = positions.length;
  const initial = count;
  const restrict = (bits: Bits, id: number) => (id === 0 ? bits : bitsAnd(bits, at(constraints, id).bits));
  const transitions: Transition[][] = Array.from({ length: count + 1 }, () => []);
  const meetsLine = (bits: Bits) => bitsAny(bitsAnd(bits, universe.lines));
  for (const [from, out] of builder.edges) {
    for (const edge of out.values()) {
      if (edge.mask & (START | END)) continue;
      if (edge.mask & LINE_START && !meetsLine(at(positions, from).bits)) continue;
      if (edge.mask & LINE_END && !meetsLine(at(positions, edge.to).bits)) continue;
      if (edge.behind !== 0 && !bitsAny(restrict(at(positions, from).bits, edge.behind))) continue;
      const bits = restrict(at(positions, edge.to).bits, edge.ahead);
      if (bitsAny(bits)) at(transitions, from).push({ to: edge.to, bits, mult: edge.mult });
    }
  }
  // The retry at every start index, split by the class of the character read just before the next try: line
  // terminators (for ^ with m) and the first one-atom lookbehind at the start of the pattern.
  const sticky = flags.includes("y");
  const leadBehind = root.first.find((e) => e.behind !== 0)?.behind ?? 0;
  const classes: Bits[] = [];
  if (!sticky) {
    for (const line of [universe.lines, bitsMinus(universe.full, universe.lines)]) {
      for (const side of leadBehind === 0 ? [universe.full] : [at(constraints, leadBehind).bits, bitsMinus(universe.full, at(constraints, leadBehind).bits)]) {
        const bits = bitsAnd(line, side);
        if (bitsAny(bits)) classes.push(bits);
      }
    }
  }
  const retry = new Set<number>();
  classes.forEach((_, i) => {
    retry.add(count + 1 + i);
    transitions.push([]);
  });
  const directFromRetry = new Set<number>();
  for (const entry of root.first) {
    if (entry.mask & END) continue;
    const bits = restrict(at(positions, entry.pos).bits, entry.ahead);
    if (!bitsAny(bits)) continue;
    if (entry.behind === 0 || at(constraints, entry.behind).atStart) at(transitions, initial).push({ to: entry.pos, bits, mult: entry.mult });
    if (entry.mask & START) continue;
    classes.forEach((cls, i) => {
      if (entry.mask & LINE_START && !bitsAny(bitsAnd(cls, universe.lines))) return;
      if (entry.behind !== 0 && !bitsAny(bitsAnd(cls, at(constraints, entry.behind).bits))) return;
      at(transitions, count + 1 + i).push({ to: entry.pos, bits, mult: entry.mult });
      directFromRetry.add(entry.pos);
    });
  }
  for (const from of [initial, ...retry]) classes.forEach((cls, i) => at(transitions, from).push({ to: count + 1 + i, bits: cls, mult: 1 }));
  const safeAccept = new Set<number>();
  for (const e of root.last) {
    if (e.ahead !== 0) continue;
    if (e.mask === 0) safeAccept.add(e.pos);
    // A loop that reads every character (every non-terminator before a multiline $) always reaches its $.
    const self = at(transitions, e.pos).find((t) => t.to === e.pos);
    if (!self) continue;
    if (e.mask === END && bitsCovers(self.bits, universe.full)) safeAccept.add(e.pos);
    if (e.mask === LINE_END && bitsCovers(self.bits, bitsMinus(universe.full, universe.lines))) safeAccept.add(e.pos);
  }
  const trailingEnd = new Set(root.last.filter((e) => e.mask & (END | LINE_END)).map((e) => e.pos));
  return { universe, unicode, positions, transitions, initial, retry, safeAccept, trailingEnd, directFromRetry };
}

function stronglyConnected(transitions: readonly Transition[][]): { component: Int32Array; cyclic: boolean[] } {
  const n = transitions.length;
  const index = new Int32Array(n).fill(-1);
  const low = new Int32Array(n);
  const component = new Int32Array(n).fill(-1);
  const onStack = new Uint8Array(n);
  const stack: number[] = [];
  const sizes: number[] = [];
  let counter = 0;
  for (let start = 0; start < n; start++) {
    if (index[start] !== -1) continue;
    const work: Array<[number, number]> = [[start, 0]];
    index[start] = low[start] = counter++;
    stack.push(start);
    onStack[start] = 1;
    while (work.length > 0) {
      const frame = at(work, work.length - 1);
      const v = frame[0];
      const out = at(transitions, v);
      if (frame[1] < out.length) {
        const w = at(out, frame[1]++).to;
        if (index[w] === -1) {
          index[w] = low[w] = counter++;
          stack.push(w);
          onStack[w] = 1;
          work.push([w, 0]);
        } else if (onStack[w]) low[v] = Math.min(at(low, v), at(index, w));
        continue;
      }
      work.pop();
      if (work.length > 0) {
        const parent = at(work, work.length - 1)[0];
        low[parent] = Math.min(at(low, parent), at(low, v));
      }
      if (low[v] === index[v]) {
        let size = 0;
        let w: number;
        do {
          w = stack.pop() as number;
          onStack[w] = 0;
          component[w] = sizes.length;
          size++;
        } while (w !== v);
        sizes.push(size);
      }
    }
  }
  const cyclic = Array.from({ length: n }, (_, v) => at(sizes, at(component, v)) > 1 || at(transitions, v).some((t) => t.to === v));
  return { component, cyclic };
}

function reachable(transitions: readonly Transition[][], from: number, reverse = false): Uint8Array {
  const seen = new Uint8Array(transitions.length);
  const incoming: number[][] = reverse ? transitions.map(() => []) : [];
  if (reverse) transitions.forEach((out, v) => out.forEach((t) => at(incoming, t.to).push(v)));
  const queue = [from];
  seen[from] = 1;
  while (queue.length > 0) {
    const v = queue.pop() as number;
    for (const w of reverse ? at(incoming, v) : at(transitions, v).map((t) => t.to)) {
      if (seen[w]) continue;
      seen[w] = 1;
      queue.push(w);
    }
  }
  return seen;
}

interface Step {
  readonly prev: number;
  readonly index: number;
}

function unwind(automaton: Automaton, parent: Map<number, Step>, end: number): number[] {
  const out: number[] = [];
  for (let k = end; k !== -1; ) {
    const step = parent.get(k);
    if (!step || step.prev === -1) break;
    out.unshift(step.index);
    k = step.prev;
  }
  void automaton;
  return out;
}

function text(automaton: Automaton, indexes: readonly number[]): string {
  const cps = indexes.map((i) => at(automaton.universe.points, i));
  return automaton.unicode ? String.fromCodePoint(...cps) : String.fromCharCode(...cps);
}

/** Two different paths from q back to q reading the same text. */
function findAmbiguousLoop(automaton: Automaton, q: number, component: Int32Array): number[] | null {
  const t = automaton.transitions;
  const key = (a: number, b: number, d: number) => (a * t.length + b) * 2 + d;
  const parent = new Map<number, Step>([[key(q, q, 0), { prev: -1, index: -1 }]]);
  const queue: Array<[number, number, number]> = [[q, q, 0]];
  for (let head = 0; head < queue.length; head++) {
    const [a, b, d] = at(queue, head);
    for (const ta of at(t, a)) {
      if (component[ta.to] !== component[q]) continue;
      for (const tb of at(t, b)) {
        if (component[tb.to] !== component[q]) continue;
        const both = bitsAnd(ta.bits, tb.bits);
        if (!bitsAny(both)) continue;
        const diverged = d === 1 || ta.to !== tb.to || (ta === tb && ta.mult > 1) ? 1 : 0;
        const next = key(ta.to, tb.to, diverged);
        if (parent.has(next)) continue;
        parent.set(next, { prev: key(a, b, d), index: bitsFirst(both) });
        if (ta.to === q && tb.to === q && diverged === 1) return unwind(automaton, parent, next);
        queue.push([ta.to, tb.to, diverged]);
      }
    }
  }
  return null;
}

/** One text w with p ->w p, p ->w q and q ->w q. */
function findOverlappingLoops(automaton: Automaton, p: number, q: number, component: Int32Array, middle: Uint8Array): number[] | null {
  const t = automaton.transitions;
  const n = t.length;
  const key = (x: number, y: number, z: number) => (x * n + y) * n + z;
  const parent = new Map<number, Step>([[key(p, p, q), { prev: -1, index: -1 }]]);
  const queue: Array<[number, number, number]> = [[p, p, q]];
  for (let head = 0; head < queue.length; head++) {
    const [x, y, z] = at(queue, head);
    for (const tx of at(t, x)) {
      if (component[tx.to] !== component[p]) continue;
      for (const ty of at(t, y)) {
        if (!middle[ty.to]) continue;
        const xy = bitsAnd(tx.bits, ty.bits);
        if (!bitsAny(xy)) continue;
        for (const tz of at(t, z)) {
          if (component[tz.to] !== component[q]) continue;
          const all = bitsAnd(xy, tz.bits);
          if (!bitsAny(all)) continue;
          const next = key(tx.to, ty.to, tz.to);
          if (parent.has(next)) continue;
          parent.set(next, { prev: key(x, y, z), index: bitsFirst(all) });
          if (tx.to === p && ty.to === q && tz.to === q) return unwind(automaton, parent, next);
          queue.push([tx.to, ty.to, tz.to]);
        }
      }
    }
  }
  return null;
}

/** True when q, reading the pump twice, can reach an unconditional end of match: the engine then stops at once. */
function pumpCompletesMatch(automaton: Automaton, q: number, pump: readonly number[]): boolean {
  let states = new Set([q]);
  for (const index of [...pump, ...pump]) {
    const next = new Set<number>();
    for (const s of states) for (const t of at(automaton.transitions, s)) if (bitsHas(t.bits, index)) next.add(t.to);
    for (const s of next) if (automaton.safeAccept.has(s)) return true;
    states = next;
  }
  return false;
}

function shortestPrefix(automaton: Automaton, target: number): string {
  const t = automaton.transitions;
  const parent = new Map<number, Step>([[automaton.initial, { prev: -1, index: -1 }]]);
  const queue = [automaton.initial];
  for (let head = 0; head < queue.length; head++) {
    const v = at(queue, head);
    if (v === target) return text(automaton, unwind(automaton, parent, v));
    for (const tr of at(t, v)) {
      if (automaton.retry.has(tr.to) || parent.has(tr.to)) continue;
      parent.set(tr.to, { prev: v, index: bitsFirst(tr.bits) });
      queue.push(tr.to);
    }
  }
  return "";
}

function unparsed(detail: string): RegexLinearFinding {
  return { family: "unparsed", growth: "unknown", prefix: "", pump: "", detail };
}

/** Returns why the regex can take super-linear time, or null when the static check finds no such shape. */
export function analyzeRegexLinearity(source: string, flags: string): RegexLinearFinding | null {
  return analyzeRegexLinearityAll(source, flags, 1)[0] ?? null;
}

/**
 * Every loop shape the check finds (up to limit), each with its own pump text; the manual timing probe
 * (scripts/regex-linear-probe.ts) tries them all, since the first shape is not always the slowest one.
 */
export function analyzeRegexLinearityAll(source: string, flags: string, limit = 64): RegexLinearFinding[] {
  try {
    new RegExp(source, flags);
  } catch (error) {
    return [unparsed("invalid regex: " + (error as Error).message)];
  }
  let automaton: Automaton;
  try {
    automaton = buildAutomaton(source, flags);
  } catch (error) {
    if (!(error instanceof RegexParseError)) throw error;
    return [unparsed("the guard's parser cannot read it: " + error.message)];
  }
  const found: RegexLinearFinding[] = [];
  const { transitions, positions, safeAccept } = automaton;
  const { component, cyclic } = stronglyConnected(transitions);
  const failing = (q: number) => q < positions.length && cyclic[q] && !safeAccept.has(q);
  for (let q = 0; q < positions.length && found.length < limit; q++) {
    if (!failing(q)) continue;
    const pump = findAmbiguousLoop(automaton, q, component);
    if (pump === null || pumpCompletesMatch(automaton, q, pump)) continue;
    const pumpText = text(automaton, pump);
    found.push({
      family: "ambiguous-loop", growth: "exponential", prefix: shortestPrefix(automaton, q), pump: pumpText,
      detail: "the loop through " + at(positions, q).label + " can read " + JSON.stringify(pumpText) + " along two different paths",
    });
  }
  const loops = transitions.map((_, v) => v).filter((v) => cyclic[v] && v !== automaton.initial);
  for (const p of loops) {
    if (found.length >= limit) break;
    const fromP = reachable(transitions, p);
    for (let q = 0; q < positions.length && found.length < limit; q++) {
      if (q === p || !failing(q) || component[q] === component[p] || !fromP[q]) continue;
      const toQ = reachable(transitions, q, true);
      const pump = findOverlappingLoops(automaton, p, q, component, fromP.map((v, i) => v & at(toQ, i)));
      if (pump === null || pumpCompletesMatch(automaton, q, pump)) continue;
      const pumpText = text(automaton, pump);
      const retry = automaton.retry.has(p);
      const family: RegexLinearFamily = !retry
        ? "overlapping-quantifiers"
        : at(positions, q).tempered
          ? "tempered-envelope"
          : !automaton.directFromRetry.has(q)
            ? "unanchored-scan"
            : automaton.trailingEnd.has(q)
              ? "trailing-run-trim"
              : "unanchored-run";
      const detail = retry
        ? "the search retries at every start index and " + at(positions, q).label + " repeats the same text " + JSON.stringify(pumpText)
        : at(positions, p).label + " and " + at(positions, q).label + " both repeat " + JSON.stringify(pumpText);
      found.push({ family, growth: "polynomial", prefix: retry ? "" : shortestPrefix(automaton, p), pump: pumpText, detail });
    }
  }
  return found;
}
