// A parser for JavaScript regular expression source text, used by scripts/check-regex-linear.ts (Rule 3 of the
// rich-content regex audit). It covers the syntax production code uses: alternation, groups (capturing, named,
// non-capturing, modifier groups), lookaround, quantifiers (greedy and lazy, {n,m}), character classes, escapes,
// back references and the Annex B literal forms of non-Unicode patterns. Anything else throws RegexParseError, and the
// guard reports that regex as a finding: a pattern the guard cannot read is never passed silently.

export class RegexParseError extends Error {}

export type RegexNode =
  | { readonly kind: "char"; readonly source: string; readonly flags: string; readonly codePoints: readonly number[] }
  | { readonly kind: "seq"; readonly items: readonly RegexNode[] }
  | { readonly kind: "alt"; readonly alts: readonly RegexNode[] }
  | { readonly kind: "group"; readonly body: RegexNode; readonly capture: number | null; readonly name: string | null }
  | { readonly kind: "quant"; readonly body: RegexNode; readonly min: number; readonly max: number; readonly lazy: boolean }
  | { readonly kind: "assert"; readonly type: "start" | "end" | "word"; readonly multiline: boolean }
  | { readonly kind: "look"; readonly body: RegexNode; readonly negate: boolean; readonly behind: boolean }
  | { readonly kind: "backref"; readonly ref: number | string };

export interface ParsedRegex {
  readonly root: RegexNode;
  readonly groupCount: number;
  readonly groupNames: ReadonlyMap<string, number>;
}

const CLASS_ESCAPES = new Set(["d", "D", "w", "W", "s", "S"]);
const CONTROL_ESCAPES: Readonly<Record<string, number>> = { t: 9, n: 10, v: 11, f: 12, r: 13 };
const SYNTAX_CHARS = "^$\\.*+?()[]{}|/";

function hex(text: string): number | null {
  return /^[0-9a-fA-F]+$/u.test(text) ? Number.parseInt(text, 16) : null;
}

/** Counts capturing groups (and collects their names) so \N can be told apart from an Annex B octal escape. */
function scanGroups(source: string): { count: number; names: Map<string, number> } {
  let count = 0;
  const names = new Map<string, number>();
  let inClass = false;
  for (let i = 0; i < source.length; i++) {
    const ch = source[i];
    if (ch === "\\") {
      i++;
      continue;
    }
    if (inClass) {
      if (ch === "]") inClass = false;
      continue;
    }
    if (ch === "[") inClass = true;
    else if (ch === "(") {
      if (source[i + 1] !== "?") count++;
      else if (source[i + 2] === "<" && source[i + 3] !== "=" && source[i + 3] !== "!") {
        count++;
        const end = source.indexOf(">", i + 3);
        if (end > 0) names.set(source.slice(i + 3, end), count);
      }
    }
  }
  return { count, names };
}

class Parser {
  private pos = 0;
  private groupIndex = 0;
  private readonly unicode: boolean;
  private readonly unicodeSets: boolean;
  private readonly source: string;
  private readonly flags: string;
  private readonly groupCount: number;
  private readonly groupNames: ReadonlyMap<string, number>;

  constructor(source: string, flags: string, groupCount: number, groupNames: ReadonlyMap<string, number>) {
    this.source = source;
    this.flags = flags;
    this.groupCount = groupCount;
    this.groupNames = groupNames;
    this.unicodeSets = flags.includes("v");
    this.unicode = flags.includes("u") || this.unicodeSets;
  }

  parse(): RegexNode {
    const node = this.disjunction(this.flags);
    if (this.pos < this.source.length) this.fail("unbalanced )");
    return node;
  }

  private fail(message: string): never {
    throw new RegexParseError(message + " at " + this.pos);
  }

  private peek(offset = 0): string | undefined {
    return this.source[this.pos + offset];
  }

  private disjunction(flags: string): RegexNode {
    const alts = [this.alternative(flags)];
    while (this.peek() === "|") {
      this.pos++;
      alts.push(this.alternative(flags));
    }
    const [only] = alts;
    return alts.length === 1 && only ? only : { kind: "alt", alts };
  }

  private alternative(flags: string): RegexNode {
    const items: RegexNode[] = [];
    while (this.pos < this.source.length && this.peek() !== "|" && this.peek() !== ")") {
      items.push(this.term(flags));
    }
    const [only] = items;
    return items.length === 1 && only ? only : { kind: "seq", items };
  }

  private term(flags: string): RegexNode {
    const ch = this.peek();
    const multiline = flags.includes("m");
    if (ch === "^") {
      this.pos++;
      return { kind: "assert", type: "start", multiline };
    }
    if (ch === "$") {
      this.pos++;
      return { kind: "assert", type: "end", multiline };
    }
    if (ch === "\\" && (this.peek(1) === "b" || this.peek(1) === "B")) {
      this.pos += 2;
      return { kind: "assert", type: "word", multiline };
    }
    if (ch === "(" && this.peek(1) === "?") {
      const lookahead = this.peek(2) === "=" || this.peek(2) === "!";
      const lookbehind = this.peek(2) === "<" && (this.peek(3) === "=" || this.peek(3) === "!");
      if (lookahead || lookbehind) {
        const negate = this.peek(lookahead ? 2 : 3) === "!";
        this.pos += lookahead ? 3 : 4;
        const body = this.disjunction(flags);
        if (this.peek() !== ")") this.fail("unterminated lookaround");
        this.pos++;
        const node: RegexNode = { kind: "look", body, negate, behind: lookbehind };
        // Annex B allows a quantifier after a lookahead in a non-Unicode pattern; it changes no consumed text.
        if (lookahead && !this.unicode) this.quantifier(node);
        return node;
      }
    }
    if (ch === "*" || ch === "+" || ch === "?") this.fail("nothing to repeat");
    if (ch === "{" && (this.unicode || this.readBraceQuantifier(false) !== null)) this.fail("nothing to repeat");
    return this.quantifier(this.atom(flags));
  }

  /** Reads {n}, {n,} or {n,m} at pos; returns null (leaving pos) when the text is not a quantifier. */
  private readBraceQuantifier(consume: boolean): { min: number; max: number } | null {
    const match = /^\{(\d+)(,(\d*))?\}/u.exec(this.source.slice(this.pos));
    if (!match) return null;
    const min = Number(match[1]);
    const max = match[2] === undefined ? min : match[3] === "" ? Number.POSITIVE_INFINITY : Number(match[3]);
    if (max < min) this.fail("numbers out of order in {} quantifier");
    if (consume) this.pos += match[0].length;
    return { min, max };
  }

  private quantifier(atom: RegexNode): RegexNode {
    let min: number;
    let max: number;
    const ch = this.peek();
    if (ch === "*") [min, max] = [0, Number.POSITIVE_INFINITY];
    else if (ch === "+") [min, max] = [1, Number.POSITIVE_INFINITY];
    else if (ch === "?") [min, max] = [0, 1];
    else if (ch === "{") {
      const brace = this.readBraceQuantifier(true);
      if (brace === null) {
        if (this.unicode) this.fail("incomplete quantifier");
        return atom;
      }
      ({ min, max } = brace);
    } else return atom;
    if (ch !== "{") this.pos++;
    let lazy = false;
    if (this.peek() === "?") {
      lazy = true;
      this.pos++;
    }
    if (atom.kind === "assert" || atom.kind === "look") return atom;
    return { kind: "quant", body: atom, min, max, lazy };
  }

  private groupFlags(flags: string): string | null {
    // Modifier group (?ims-ims:...).
    const match = /^\(\?([ims]*)(?:-([ims]*))?:/u.exec(this.source.slice(this.pos));
    if (!match || (match[1] === "" && match[2] === undefined)) return null;
    this.pos += match[0].length;
    let next = flags;
    for (const f of match[1] ?? "") if (!next.includes(f)) next += f;
    for (const f of match[2] ?? "") next = next.replace(f, "");
    return next;
  }

  private atom(flags: string): RegexNode {
    const ch = this.peek();
    if (ch === "(") {
      let capture: number | null = null;
      let name: string | null = null;
      let inner = flags;
      if (this.peek(1) !== "?") {
        this.pos++;
        capture = ++this.groupIndex;
      } else if (this.peek(2) === ":") {
        this.pos += 3;
      } else if (this.peek(2) === "<") {
        const end = this.source.indexOf(">", this.pos + 3);
        if (end < 0) this.fail("invalid group name");
        name = this.source.slice(this.pos + 3, end);
        this.pos = end + 1;
        capture = ++this.groupIndex;
      } else {
        const modified = this.groupFlags(flags);
        if (modified === null) this.fail("invalid group");
        inner = modified;
      }
      const body = this.disjunction(inner);
      if (this.peek() !== ")") this.fail("unterminated group");
      this.pos++;
      return { kind: "group", body, capture, name };
    }
    if (ch === "[") return this.characterClass(flags);
    if (ch === ".") {
      this.pos++;
      return { kind: "char", source: ".", flags, codePoints: [] };
    }
    if (ch === "\\") return this.atomEscape(flags);
    if (this.unicode && (ch === ")" || ch === "]" || ch === "}")) this.fail("lone " + ch);
    return this.literal(flags);
  }

  private literal(flags: string): RegexNode {
    const cp = this.source.codePointAt(this.pos) ?? 0;
    const width = this.unicode && cp > 0xffff ? 2 : 1;
    const unit = this.unicode ? cp : this.source.charCodeAt(this.pos);
    const text = this.source.slice(this.pos, this.pos + width);
    this.pos += width;
    return { kind: "char", source: SYNTAX_CHARS.includes(text) ? "\\" + text : text, flags, codePoints: [unit] };
  }

  /** Reads one escape after a backslash; returns its code point, or null for a class escape (\d, \p{..}, ...). */
  private escapeValue(inClass: boolean): { cp: number | null; text: string } {
    const start = this.pos;
    this.pos++; // backslash
    const ch = this.peek();
    if (ch === undefined) this.fail("\\ at end of pattern");
    this.pos++;
    const done = (cp: number | null) => ({ cp, text: this.source.slice(start, this.pos) });
    if (CLASS_ESCAPES.has(ch)) return done(null);
    if ((ch === "p" || ch === "P") && this.unicode) {
      const end = this.source.indexOf("}", this.pos);
      if (this.peek() !== "{" || end < 0) this.fail("invalid property name");
      this.pos = end + 1;
      return done(null);
    }
    const control = CONTROL_ESCAPES[ch];
    if (control !== undefined) return done(control);
    if (ch === "b" && inClass) return done(8);
    if (ch === "0" && !/\d/u.test(this.peek() ?? "")) return done(0);
    if (ch === "c") {
      const letter = this.peek();
      if (letter !== undefined && /[A-Za-z]/u.test(letter)) {
        this.pos++;
        return done(letter.charCodeAt(0) % 32);
      }
      if (this.unicode) this.fail("invalid \\c escape");
      this.pos--; // Annex B: a lone \c is a backslash followed by c.
      return done(92);
    }
    if (ch === "x") {
      const value = hex(this.source.slice(this.pos, this.pos + 2));
      if (value !== null && this.source.slice(this.pos, this.pos + 2).length === 2) {
        this.pos += 2;
        return done(value);
      }
      if (this.unicode) this.fail("invalid \\x escape");
      return done(120);
    }
    if (ch === "u") {
      if (this.peek() === "{" && this.unicode) {
        const end = this.source.indexOf("}", this.pos);
        const value = end < 0 ? null : hex(this.source.slice(this.pos + 1, end));
        if (value === null || value > 0x10ffff) this.fail("invalid \\u{} escape");
        this.pos = end + 1;
        return done(value);
      }
      const value = hex(this.source.slice(this.pos, this.pos + 4));
      if (value !== null && this.source.slice(this.pos, this.pos + 4).length === 4) {
        this.pos += 4;
        if (this.unicode && value >= 0xd800 && value <= 0xdbff && this.source.slice(this.pos, this.pos + 2) === "\\u") {
          const low = hex(this.source.slice(this.pos + 2, this.pos + 6));
          if (low !== null && low >= 0xdc00 && low <= 0xdfff) {
            this.pos += 6;
            return done(0x10000 + ((value - 0xd800) << 10) + (low - 0xdc00));
          }
        }
        return done(value);
      }
      if (this.unicode) this.fail("invalid \\u escape");
      return done(117);
    }
    if (/\d/u.test(ch)) {
      if (this.unicode && !inClass) this.fail("invalid escape");
      // Annex B legacy octal escape (\1-\377), or the digit itself for \8 and \9.
      let digits = ch;
      while (digits.length < 3 && /[0-7]/u.test(this.peek() ?? "") && /^[0-7]+$/u.test(digits)) {
        const next = digits + this.peek();
        if (Number.parseInt(next, 8) > 0o377) break;
        digits = next;
        this.pos++;
      }
      return done(/^[0-7]+$/u.test(digits) ? Number.parseInt(digits, 8) : digits.charCodeAt(0));
    }
    if (this.unicode && !SYNTAX_CHARS.includes(ch) && !(inClass && ch === "-")) this.fail("invalid escape \\" + ch);
    const cp = this.source.codePointAt(this.pos - 1) ?? 0;
    if (this.unicode && cp > 0xffff) this.pos++;
    return done(this.unicode ? cp : ch.charCodeAt(0));
  }

  private atomEscape(flags: string): RegexNode {
    const next = this.peek(1);
    if (next === "k" && (this.unicode || this.groupNames.size > 0)) {
      const end = this.source.indexOf(">", this.pos);
      if (this.peek(2) !== "<" || end < 0) this.fail("invalid named reference");
      const name = this.source.slice(this.pos + 3, end);
      if (!this.groupNames.has(name)) this.fail("undefined group name " + name);
      this.pos = end + 1;
      return { kind: "backref", ref: name };
    }
    if (next !== undefined && /[1-9]/u.test(next)) {
      const match = /^\d+/u.exec(this.source.slice(this.pos + 1));
      const ref = Number(match?.[0]);
      if (ref <= this.groupCount) {
        this.pos += 1 + (match?.[0].length ?? 0);
        return { kind: "backref", ref };
      }
    }
    const { cp, text } = this.escapeValue(false);
    return { kind: "char", source: text, flags, codePoints: cp === null ? [] : [cp] };
  }

  private characterClass(flags: string): RegexNode {
    const start = this.pos;
    this.pos++;
    if (this.peek() === "^") this.pos++;
    const codePoints: number[] = [];
    while (true) {
      const ch = this.peek();
      if (ch === undefined) this.fail("unterminated character class");
      if (ch === "]") {
        this.pos++;
        break;
      }
      if (this.unicodeSets && (ch === "[" || (ch === "&" && this.peek(1) === "&") || (ch === "-" && this.peek(1) === "-"))) {
        this.fail("unsupported v-flag class set syntax");
      }
      if (this.unicodeSets && ch === "\\" && this.peek(1) === "q") this.fail("unsupported v-flag \\q{} syntax");
      const low = this.classAtom();
      if (this.peek() === "-" && this.peek(1) !== "]" && this.peek(1) !== undefined) {
        this.pos++;
        const high = this.classAtom();
        if (low === null || high === null) {
          if (this.unicode) this.fail("invalid character class range");
        } else {
          if (low > high) this.fail("range out of order in character class");
          codePoints.push(low, high);
        }
      } else if (low !== null) codePoints.push(low);
    }
    return { kind: "char", source: this.source.slice(start, this.pos), flags, codePoints };
  }

  private classAtom(): number | null {
    if (this.peek() === "\\") return this.escapeValue(true).cp;
    const cp = this.source.codePointAt(this.pos) ?? 0;
    if (this.unicode && cp > 0xffff) {
      this.pos += 2;
      return cp;
    }
    this.pos++;
    return this.source.charCodeAt(this.pos - 1);
  }
}

/** Parses a regex source with its flags; throws RegexParseError on syntax this parser does not cover. */
export function parseRegex(source: string, flags: string): ParsedRegex {
  if (/[^dgimsuvy]/u.test(flags) || new Set(flags).size !== flags.length) throw new RegexParseError("invalid flags " + flags);
  if (flags.includes("u") && flags.includes("v")) throw new RegexParseError("u and v flags together");
  const { count, names } = scanGroups(source);
  const parser = new Parser(source, flags.replace(/[dgy]/gu, ""), count, names);
  return { root: parser.parse(), groupCount: count, groupNames: names };
}
