// The PDF object layer of PdfText.ts: lexer, values, indirect objects (object streams included), filters and the page
// tree, every structure bounded by PDF_TEXT_LIMITS. The Rust copy is direct_cdp/pdf_text/parse.rs.
import { constants as zlibConstants, inflateSync } from "node:zlib";

export const PDF_TEXT_LIMITS = {
  maxInputBytes: 4 * 1024 * 1024,
  maxObjects: 20_000,
  maxPages: 1_000,
  maxStreamBytes: 4 * 1024 * 1024,
  /** Decoded bytes per document, every stream counted each time it is read (repeated references included). */
  maxDecodedBytes: 32 * 1024 * 1024,
  /** ToUnicode mapping entries written per document, overwrites included. */
  maxCmapEntries: 1_000_000,
  /** Bytes the object parser may consume per document (objects, trailers, object-stream entries; a re-parse counts). */
  maxParsedBytes: 32 * 1024 * 1024,
  /** Values the object parser may build per document, counted as it builds them (a re-parse counts again). */
  maxParsedNodes: 1_000_000,
  /** Visits per document: page-tree edges, content references and filter stages, each counted before it is
   * followed, failed lookups and empty streams included, so shared arrays cannot multiply the walk. */
  maxWork: 1_000_000,
  /** Longest text one ToUnicode code may map to (ligatures and decompositions are a few units). */
  maxCmapDestUnits: 256,
  /** Text all ToUnicode mappings of a document may hold, in UTF-16 units. */
  maxCmapChars: 4_000_000,
  maxOperators: 2_000_000,
  maxNesting: 32,
  maxFormDepth: 4,
  maxTextChars: 512 * 1024,
} as const;

export type PdfValue = number | boolean | null | PdfName | PdfRef | Uint8Array | PdfValue[] | PdfDict;
export interface PdfName { readonly n: string }
export interface PdfRef { readonly r: number }
export type PdfDict = Map<string, PdfValue>;
export interface PdfStream { readonly dict: PdfDict; readonly raw: Uint8Array }
export interface PdfObject { readonly value: PdfValue; readonly stream?: PdfStream }

const isObj = (v: PdfValue | undefined): v is PdfName | PdfRef =>
  typeof v === "object" && v !== null && !(v instanceof Uint8Array) && !Array.isArray(v) && !(v instanceof Map);
export const isName = (v: PdfValue | undefined): v is PdfName => isObj(v) && "n" in v;
export const isRef = (v: PdfValue | undefined): v is PdfRef => isObj(v) && "r" in v;
export const isDict = (v: PdfValue | undefined): v is PdfDict => v instanceof Map;
export const nameOf = (v: PdfValue | undefined): string | null => (isName(v) ? v.n : null);

export class Budget {
  decoded = 0;
  cmapEntries = 0;
  cmapChars = 0;
  parsed = 0;
  nodes = 0;
  work = 0;
  operators = 0;
  truncated = false;
  /** Something that was read could not be (a stream that would not decode, an object or content that would not
   * parse, a form past the depth cap): the print scan then cannot vouch for the whole document. */
  incomplete = false;
}

// ---- Lexer (shared by objects and content streams) ----

export const WS = new Set([0, 9, 10, 12, 13, 32]);
const DELIM = new Set([0x28, 0x29, 0x3c, 0x3e, 0x5b, 0x5d, 0x7b, 0x7d, 0x2f, 0x25]);
const NUMBER_RE = /^[+-]?(?:\d+\.?\d*|\.\d+)$/;
const INT_RE = /^[+-]?\d+$/;

type Tok =
  | { readonly t: "num"; readonly v: number; readonly int: boolean }
  | { readonly t: "name"; readonly v: string }
  | { readonly t: "str"; readonly v: Uint8Array }
  | { readonly t: "kw"; readonly v: string }
  | { readonly t: "[" | "]" | "<<" | ">>" | "eof" };

export class Lexer {
  readonly b: Uint8Array;
  pos: number;
  /** Values parseValue may still build from this lexer; past it parseValue answers undefined and sets exhausted. */
  room = Number.POSITIVE_INFINITY;
  exhausted = false;
  constructor(b: Uint8Array, pos = 0) {
    this.b = b;
    this.pos = pos;
  }
  skipWs(): void {
    const b = this.b;
    while (this.pos < b.length) {
      const c = b[this.pos] as number;
      if (WS.has(c)) this.pos += 1;
      else if (c === 0x25) {
        while (this.pos < b.length && b[this.pos] !== 10 && b[this.pos] !== 13) this.pos += 1;
      } else break;
    }
  }
  next(): Tok {
    this.skipWs();
    const b = this.b;
    if (this.pos >= b.length) return { t: "eof" };
    const c = b[this.pos] as number;
    if (c === 0x5b) {
      this.pos += 1;
      return { t: "[" };
    }
    if (c === 0x5d) {
      this.pos += 1;
      return { t: "]" };
    }
    if (c === 0x3c && b[this.pos + 1] === 0x3c) {
      this.pos += 2;
      return { t: "<<" };
    }
    if (c === 0x3e && b[this.pos + 1] === 0x3e) {
      this.pos += 2;
      return { t: ">>" };
    }
    if (c === 0x3c) return { t: "str", v: this.hex() };
    if (c === 0x28) return { t: "str", v: this.literal() };
    if (c === 0x2f) return { t: "name", v: this.name() };
    if (c === 0x7b || c === 0x7d || c === 0x3e || c === 0x29) {
      this.pos += 1;
      return { t: "kw", v: String.fromCharCode(c) };
    }
    const start = this.pos;
    while (this.pos < b.length && !WS.has(b[this.pos] as number) && !DELIM.has(b[this.pos] as number)) this.pos += 1;
    const word = latin1(b.subarray(start, Math.min(this.pos, start + 64)));
    if (NUMBER_RE.test(word)) return { t: "num", v: Number(word), int: INT_RE.test(word) };
    return { t: "kw", v: word };
  }
  private name(): string {
    const b = this.b;
    this.pos += 1;
    const out: string[] = [];
    while (this.pos < b.length && !WS.has(b[this.pos] as number) && !DELIM.has(b[this.pos] as number)) {
      const c = b[this.pos] as number;
      if (c === 0x23 && this.pos + 2 < b.length) {
        const hi = hexDigit(b[this.pos + 1] as number);
        const lo = hexDigit(b[this.pos + 2] as number);
        if (hi >= 0 && lo >= 0) {
          if (out.length < 256) out.push(String.fromCharCode((hi << 4) | lo));
          this.pos += 3;
          continue;
        }
      }
      if (out.length < 256) out.push(String.fromCharCode(c));
      this.pos += 1;
    }
    return out.join("");
  }
  private hex(): Uint8Array {
    const b = this.b;
    this.pos += 1;
    const out: number[] = [];
    let hi = -1;
    while (this.pos < b.length && b[this.pos] !== 0x3e) {
      const d = hexDigit(b[this.pos] as number);
      this.pos += 1;
      if (d < 0) continue;
      if (hi < 0) hi = d;
      else {
        out.push((hi << 4) | d);
        hi = -1;
      }
    }
    if (hi >= 0) out.push(hi << 4);
    this.pos += 1;
    return Uint8Array.from(out);
  }
  private literal(): Uint8Array {
    const b = this.b;
    this.pos += 1;
    const out: number[] = [];
    let depth = 1;
    while (this.pos < b.length) {
      const c = b[this.pos] as number;
      this.pos += 1;
      if (c === 0x5c) {
        const n = b[this.pos];
        if (n === undefined) break;
        this.pos += 1;
        if (n === 0x6e) out.push(10);
        else if (n === 0x72) out.push(13);
        else if (n === 0x74) out.push(9);
        else if (n === 0x62) out.push(8);
        else if (n === 0x66) out.push(12);
        else if (n === 13) {
          if (b[this.pos] === 10) this.pos += 1;
        } else if (n === 10) {
          // a line continuation adds nothing
        } else if (n >= 0x30 && n <= 0x37) {
          let code = n - 0x30;
          for (let k = 0; k < 2; k += 1) {
            const d = b[this.pos];
            if (d === undefined || d < 0x30 || d > 0x37) break;
            code = code * 8 + (d - 0x30);
            this.pos += 1;
          }
          out.push(code & 0xff);
        } else out.push(n);
        continue;
      }
      if (c === 0x28) depth += 1;
      else if (c === 0x29) {
        depth -= 1;
        if (depth === 0) break;
      }
      out.push(c);
    }
    return Uint8Array.from(out);
  }
}

export /**
 * The next "N G obj" header at or after `from`: the object number and where "obj" ends. Linear: each "obj" walks back
 * over whitespace and digits only up to the previous token, so no run of digits is scanned twice (a regular
 * expression here backtracks quadratically on long digit runs). The Rust copy is parse.rs next_object_header.
 */
function nextObjectHeader(b: Uint8Array, text: string, from: number): { readonly num: number; readonly end: number } | null {
  const isDigit = (c: number | undefined): boolean => c !== undefined && c >= 0x30 && c <= 0x39;
  const isWord = (c: number | undefined): boolean =>
    c !== undefined && ((c >= 0x30 && c <= 0x39) || (c >= 0x41 && c <= 0x5a) || (c >= 0x61 && c <= 0x7a) || c === 0x5f);
  for (let at = text.indexOf("obj", from); at >= 0; at = text.indexOf("obj", at + 1)) {
    if (isWord(b[at + 3])) continue;
    let j = at;
    const ws1 = j;
    while (j > 0 && WS.has(b[j - 1] as number)) j -= 1;
    if (j === ws1) continue;
    const genEnd = j;
    while (j > 0 && isDigit(b[j - 1])) j -= 1;
    if (j === genEnd) continue;
    const ws2 = j;
    while (j > 0 && WS.has(b[j - 1] as number)) j -= 1;
    if (j === ws2) continue;
    const numEnd = j;
    while (j > 0 && isDigit(b[j - 1])) j -= 1;
    if (j === numEnd) continue;
    return { num: Number(text.slice(j, numEnd)), end: at + 3 };
  }
  return null;
}

function hexDigit(c: number): number {
  if (c >= 0x30 && c <= 0x39) return c - 0x30;
  if (c >= 0x41 && c <= 0x46) return c - 0x37;
  if (c >= 0x61 && c <= 0x66) return c - 0x57;
  return -1;
}

export function latin1(bytes: Uint8Array): string {
  const parts: string[] = [];
  for (let i = 0; i < bytes.length; i += 8192) parts.push(String.fromCharCode(...bytes.subarray(i, Math.min(bytes.length, i + 8192))));
  return parts.join("");
}

/**
 * Parses one value; undefined on malformed or too deeply nested input (the caller stops reading it), or once the
 * lexer's room is spent: every value is counted before it is built, so a budget holds however large the array.
 */
export function parseValue(lx: Lexer, depth: number, first?: Tok): PdfValue | undefined {
  if (depth > PDF_TEXT_LIMITS.maxNesting) return undefined;
  if (lx.room <= 0) {
    lx.exhausted = true;
    return undefined;
  }
  lx.room -= 1;
  const tok = first ?? lx.next();
  switch (tok.t) {
    case "num": {
      if (!tok.int || tok.v < 0) return tok.v;
      const save = lx.pos;
      const gen = lx.next();
      if (gen.t === "num" && gen.int) {
        const r = lx.next();
        if (r.t === "kw" && r.v === "R") return { r: tok.v };
      }
      lx.pos = save;
      return tok.v;
    }
    case "name":
      return { n: tok.v };
    case "str":
      return tok.v;
    case "[": {
      const items: PdfValue[] = [];
      for (;;) {
        const t = lx.next();
        if (t.t === "]") return items;
        if (t.t === "eof") return undefined;
        const v = parseValue(lx, depth + 1, t);
        if (v === undefined) return undefined;
        items.push(v);
      }
    }
    case "<<": {
      const dict: PdfDict = new Map();
      for (;;) {
        const k = lx.next();
        if (k.t === ">>") return dict;
        if (k.t !== "name") return undefined;
        const v = parseValue(lx, depth + 1);
        if (v === undefined) return undefined;
        dict.set(k.v, v);
      }
    }
    case "kw":
      if (tok.v === "true") return true;
      if (tok.v === "false") return false;
      if (tok.v === "null") return null;
      return undefined;
    default:
      return undefined;
  }
}

// ---- Document ----

export class PdfDoc {
  readonly objects = new Map<number, PdfObject>();
  readonly trailers: PdfDict[] = [];
  readonly bytes: Uint8Array;
  readonly budget: Budget;
  constructor(bytes: Uint8Array, budget: Budget) {
    this.bytes = bytes;
    this.budget = budget;
  }

  /** Charges `units` of document work; false once the work budget is spent (the caller stops there). */
  spend(units: number): boolean {
    this.budget.work += units;
    if (this.budget.work <= PDF_TEXT_LIMITS.maxWork) return true;
    this.budget.truncated = true;
    this.budget.incomplete = true;
    return false;
  }

  /**
   * Parses one value at `start` within what is left of the document's parse budgets: the lexer sees only the bytes
   * left and may build only the values left, so nothing past a budget is ever allocated. Null once a budget is spent
   * (the load stops there); the value is undefined when the input there does not parse.
   */
  private parseAt(data: Uint8Array, start: number): { readonly value: PdfValue | undefined; readonly end: number } | null {
    const clip = Math.min(data.length, start + Math.max(0, PDF_TEXT_LIMITS.maxParsedBytes - this.budget.parsed));
    const lx = new Lexer(clip === data.length ? data : data.subarray(0, clip), start);
    lx.room = PDF_TEXT_LIMITS.maxParsedNodes - this.budget.nodes;
    const value = parseValue(lx, 0);
    this.budget.nodes = PDF_TEXT_LIMITS.maxParsedNodes - lx.room;
    this.budget.parsed += Math.max(0, Math.min(lx.pos, clip) - start);
    if (lx.exhausted || (clip < data.length && lx.pos >= clip)) {
      this.budget.truncated = true;
      this.budget.incomplete = true;
      return null;
    }
    return { value, end: lx.pos };
  }

  load(): void {
    const text = latin1(this.bytes);
    let from = 0;
    for (;;) {
      const header = nextObjectHeader(this.bytes, text, from);
      if (header === null) break;
      if (this.objects.size >= PDF_TEXT_LIMITS.maxObjects) {
        this.budget.truncated = true;
        break;
      }
      from = header.end;
      const num = header.num;
      const parsed = this.parseAt(this.bytes, header.end);
      if (parsed === null) break;
      const value = parsed.value;
      if (value === undefined) {
        this.budget.incomplete = true;
        continue;
      }
      const after = parsed.end;
      const lx = new Lexer(this.bytes, after);
      const kw = lx.next();
      let stream: PdfStream | undefined;
      if (kw.t === "kw" && kw.v === "stream" && isDict(value)) {
        let start = lx.pos;
        if (this.bytes[start] === 13) start += 1;
        if (this.bytes[start] === 10) start += 1;
        const declared = value.get("Length");
        let end = -1;
        if (typeof declared === "number" && declared >= 0 && start + declared <= this.bytes.length) {
          const tail = latin1(this.bytes.subarray(start + declared, Math.min(this.bytes.length, start + declared + 32)));
          if (/^[\0\t\n\f\r ]*endstream/.test(tail)) end = start + declared;
        }
        if (end < 0) {
          const found = text.indexOf("endstream", start);
          end = found < 0 ? this.bytes.length : found;
        }
        stream = { dict: value, raw: this.bytes.subarray(start, end) };
        from = Math.max(from, end);
      } else from = Math.max(from, after);
      this.objects.set(num, stream ? { value, stream } : { value });
    }
    for (let at = text.indexOf("trailer"); at >= 0 && !this.budget.truncated; at = text.indexOf("trailer", at + 7)) {
      const lx = new Lexer(this.bytes, at + 7);
      lx.skipWs();
      if (this.bytes[lx.pos] !== 0x3c || this.bytes[lx.pos + 1] !== 0x3c) continue;
      const parsed = this.parseAt(this.bytes, at + 7);
      if (parsed === null) break;
      if (isDict(parsed.value)) this.trailers.push(parsed.value);
    }
    for (const obj of [...this.objects.values()]) {
      const type = obj.stream ? nameOf(obj.stream.dict.get("Type")) : null;
      if (obj.stream && type === "XRef") this.trailers.push(obj.stream.dict);
      if (obj.stream && type === "ObjStm") this.loadObjectStream(obj.stream);
    }
  }

  private loadObjectStream(stream: PdfStream): void {
    const data = this.decode(stream);
    const count = stream.dict.get("N");
    const first = stream.dict.get("First");
    if (!data || typeof count !== "number" || typeof first !== "number") return;
    const lx = new Lexer(data);
    const entries: Array<[number, number]> = [];
    for (let i = 0; i < count && i < PDF_TEXT_LIMITS.maxObjects; i += 1) {
      const a = lx.next();
      const b = lx.next();
      if (a.t !== "num" || b.t !== "num") break;
      entries.push([a.v, b.v]);
    }
    // Each offset is parsed once: entries that alias an offset another entry already took are skipped.
    const offsets = new Set<number>();
    for (const [num, offset] of entries) {
      if (this.objects.size >= PDF_TEXT_LIMITS.maxObjects) {
        this.budget.truncated = true;
        return;
      }
      if (this.objects.has(num) || offsets.has(offset)) continue;
      offsets.add(offset);
      const at = Math.floor(first + offset);
      if (!(at >= 0)) continue;
      const parsed = this.parseAt(data, at);
      if (parsed === null) return;
      if (parsed.value !== undefined) this.objects.set(num, { value: parsed.value });
      else this.budget.incomplete = true;
    }
  }

  encrypted(): boolean {
    return this.trailers.some((t) => t.has("Encrypt"));
  }

  resolve(v: PdfValue | undefined): PdfValue | undefined {
    let cur = v;
    for (let hops = 0; hops < 16 && isRef(cur); hops += 1) cur = this.objects.get(cur.r)?.value;
    return isRef(cur) ? undefined : cur;
  }

  dict(v: PdfValue | undefined): PdfDict | null {
    const r = this.resolve(v);
    return isDict(r) ? r : null;
  }

  streamOf(v: PdfValue | undefined): PdfStream | null {
    let cur = v;
    for (let hops = 0; hops < 16 && isRef(cur); hops += 1) {
      const obj = this.objects.get(cur.r);
      if (obj?.stream) return obj.stream;
      cur = obj?.value;
    }
    return null;
  }

  /** The decoded stream bytes, or null for an unsupported filter, corrupt data or past the decoded-bytes budget. */
  decode(stream: PdfStream): Uint8Array | null {
    // Every read is work, one unit plus one per filter stage, charged before the filters are even listed: a large
    // filter array shared by an empty stream that many references repeat cannot multiply the work.
    const filter = this.resolve(stream.dict.get("Filter"));
    if (!this.spend(1 + (Array.isArray(filter) ? filter.length : 1))) return null;
    // Every read counts, its input before decoding and its output after, so a content array or form that repeats one
    // stream cannot multiply the work, and nothing is read once the budget is spent.
    if (this.budget.decoded + stream.raw.length > PDF_TEXT_LIMITS.maxDecodedBytes) {
      this.budget.truncated = true;
      this.budget.incomplete = true;
      return null;
    }
    this.budget.decoded += stream.raw.length;
    const data = this.decodeFilters(stream, filter);
    if (data === null) {
      this.budget.incomplete = true;
      return null;
    }
    if (this.budget.decoded + data.length > PDF_TEXT_LIMITS.maxDecodedBytes) {
      this.budget.truncated = true;
      this.budget.incomplete = true;
      return null;
    }
    this.budget.decoded += data.length;
    return data;
  }

  private decodeFilters(stream: PdfStream, filter: PdfValue | undefined): Uint8Array | null {
    const filters = Array.isArray(filter)
      ? filter.map((f) => nameOf(this.resolve(f)))
      : filter === undefined || filter === null
        ? []
        : [nameOf(filter)];
    let data: Uint8Array = stream.raw;
    for (const f of filters) {
      if (f === "FlateDecode" || f === "Fl") {
        const room = Math.min(PDF_TEXT_LIMITS.maxStreamBytes, PDF_TEXT_LIMITS.maxDecodedBytes - this.budget.decoded);
        if (room <= 0) {
          this.budget.truncated = true;
          return null;
        }
        try {
          data = inflateSync(data, { maxOutputLength: room, finishFlush: zlibConstants.Z_SYNC_FLUSH });
        } catch (error) {
          // Past the size cap the stream is skipped and the result says it was cut; a corrupt stream is skipped.
          if (error instanceof RangeError) this.budget.truncated = true;
          return null;
        }
      } else if (f === "ASCIIHexDecode" || f === "AHx") data = asciiHex(data);
      else if (f === "ASCII85Decode" || f === "A85") {
        const out = ascii85(data, PDF_TEXT_LIMITS.maxStreamBytes);
        if (out === null) {
          this.budget.truncated = true;
          return null;
        }
        data = out;
      } else return null;
      // Every stage stays within the per-stream cap, so a filter chain cannot grow past it.
      if (data.length > PDF_TEXT_LIMITS.maxStreamBytes) {
        this.budget.truncated = true;
        return null;
      }
    }
    return data;
  }

  /** Pages in reading order with their resources: the catalog's page tree, else every page object by number. */
  pages(): Array<{ readonly dict: PdfDict; readonly resources: PdfDict | null }> {
    const out: Array<{ dict: PdfDict; resources: PdfDict | null }> = [];
    const seen = new Set<PdfDict>();
    const walk = (node: PdfDict | null, inherited: PdfDict | null, depth: number): void => {
      if (!node || seen.has(node) || depth > 64) return;
      seen.add(node);
      const resources = this.dict(node.get("Resources")) ?? inherited;
      const kids = this.resolve(node.get("Kids"));
      if (Array.isArray(kids)) {
        for (const kid of kids) {
          if (out.length >= PDF_TEXT_LIMITS.maxPages) {
            this.budget.truncated = true;
            return;
          }
          // Every edge is work, so a /Kids array shared by many nodes cannot multiply the walk.
          if (!this.spend(1)) return;
          walk(this.dict(kid), resources, depth + 1);
        }
      } else if (nameOf(node.get("Type")) === "Page" || node.has("Contents")) out.push({ dict: node, resources });
    };
    let catalog: PdfDict | null = null;
    for (const obj of this.objects.values()) if (isDict(obj.value) && nameOf(obj.value.get("Type")) === "Catalog") catalog = obj.value;
    if (catalog) walk(this.dict(catalog.get("Pages")), null, 0);
    if (out.length > 0) return out;
    const loose = [...this.objects.entries()].filter(([, o]) => isDict(o.value) && nameOf(o.value.get("Type")) === "Page").sort(([a], [b]) => a - b);
    for (const [, o] of loose.slice(0, PDF_TEXT_LIMITS.maxPages)) {
      const dict = o.value as PdfDict;
      out.push({ dict, resources: this.dict(dict.get("Resources")) });
    }
    return out;
  }

  /** Streams that look like page content when no page survived (a cut download): no Type, Subtype or font data. */
  looseContentStreams(): PdfStream[] {
    const out: PdfStream[] = [];
    for (const [, obj] of [...this.objects.entries()].sort(([a], [b]) => a - b)) {
      const s = obj.stream;
      if (!s || s.dict.has("Type") || s.dict.has("Subtype") || s.dict.has("Length1") || s.dict.has("N")) continue;
      out.push(s);
    }
    return out;
  }
}

function asciiHex(data: Uint8Array): Uint8Array {
  const out: number[] = [];
  let hi = -1;
  for (const c of data) {
    if (c === 0x3e) break;
    const d = hexDigit(c);
    if (d < 0) continue;
    if (hi < 0) hi = d;
    else {
      out.push((hi << 4) | d);
      hi = -1;
    }
  }
  if (hi >= 0) out.push(hi << 4);
  return Uint8Array.from(out);
}

/** ASCII85 decoding, or null past `cap` output bytes ("z" turns one byte into four). */
function ascii85(data: Uint8Array, cap: number): Uint8Array | null {
  const out: number[] = [];
  const group: number[] = [];
  const flush = (n: number) => {
    let v = 0;
    for (const g of group) v = v * 85 + g;
    const bytes = [Math.floor(v / 16777216) & 0xff, (v >>> 16) & 0xff, (v >>> 8) & 0xff, v & 0xff];
    out.push(...bytes.slice(0, n));
  };
  for (const c of data) {
    if (c === 0x7e) break;
    if (WS.has(c)) continue;
    if (out.length > cap) return null;
    if (c === 0x7a && group.length === 0) {
      out.push(0, 0, 0, 0);
      continue;
    }
    if (c < 0x21 || c > 0x75) continue;
    group.push(c - 0x21);
    if (group.length === 5) {
      flush(4);
      group.length = 0;
    }
  }
  if (group.length > 1) {
    const n = group.length - 1;
    while (group.length < 5) group.push(84);
    flush(n);
  }
  return Uint8Array.from(out);
}
