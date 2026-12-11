// Bounded, dependency-free PDF text extraction for tab.read() and tab.fetch() on PDF documents (Node's zlib only).
//
// Reads the page tree (catalog -> pages, inherited resources), each page's content streams and the Form XObjects
// they draw, and decodes shown strings with each font's ToUnicode CMap (CID / Identity-H fonts as Chrome, Word and
// most generators write them), else the simple font's encoding (WinAnsi plus /Differences). Object streams,
// FlateDecode, ASCIIHexDecode and ASCII85Decode are read; encrypted documents are reported, never decrypted.
// Every dimension is capped (input bytes, objects, pages, inflated bytes, operators, nesting, output characters),
// and a document past a cap answers what was read with truncated: true. The Rust copy is
// crates/goat2-host-screen/src/direct_cdp/pdf_text.rs; both read the same fixtures.
import { constants as zlibConstants, inflateSync } from "node:zlib";

export const PDF_TEXT_LIMITS = {
  maxInputBytes: 4 * 1024 * 1024,
  maxObjects: 20_000,
  maxPages: 1_000,
  maxStreamBytes: 4 * 1024 * 1024,
  maxInflatedBytes: 32 * 1024 * 1024,
  maxOperators: 2_000_000,
  maxNesting: 32,
  maxFormDepth: 4,
  maxTextChars: 512 * 1024,
} as const;

/** text: readable text came out; encrypted: the document is encrypted; no_text: pages without any text (scanned
 * or image-only); unreadable: text whose characters cannot be mapped to Unicode, or no readable structure. */
export type PdfTextStatus = "text" | "encrypted" | "no_text" | "unreadable";

export interface PdfTextResult {
  readonly status: PdfTextStatus;
  readonly text: string;
  readonly pages: number;
  readonly truncated: boolean;
}

type PdfValue = number | boolean | null | PdfName | PdfRef | Uint8Array | PdfValue[] | PdfDict;
interface PdfName { readonly n: string }
interface PdfRef { readonly r: number }
type PdfDict = Map<string, PdfValue>;
interface PdfStream { readonly dict: PdfDict; readonly raw: Uint8Array }
interface PdfObject { readonly value: PdfValue; readonly stream?: PdfStream }

const isObj = (v: PdfValue | undefined): v is PdfName | PdfRef =>
  typeof v === "object" && v !== null && !(v instanceof Uint8Array) && !Array.isArray(v) && !(v instanceof Map);
const isName = (v: PdfValue | undefined): v is PdfName => isObj(v) && "n" in v;
const isRef = (v: PdfValue | undefined): v is PdfRef => isObj(v) && "r" in v;
const isDict = (v: PdfValue | undefined): v is PdfDict => v instanceof Map;
const nameOf = (v: PdfValue | undefined): string | null => (isName(v) ? v.n : null);

class Budget {
  inflated = 0;
  operators = 0;
  truncated = false;
}

// ---- Lexer (shared by objects and content streams) ----

const WS = new Set([0, 9, 10, 12, 13, 32]);
const DELIM = new Set([0x28, 0x29, 0x3c, 0x3e, 0x5b, 0x5d, 0x7b, 0x7d, 0x2f, 0x25]);
const NUMBER_RE = /^[+-]?(?:\d+\.?\d*|\.\d+)$/;
const INT_RE = /^[+-]?\d+$/;

type Tok =
  | { readonly t: "num"; readonly v: number; readonly int: boolean }
  | { readonly t: "name"; readonly v: string }
  | { readonly t: "str"; readonly v: Uint8Array }
  | { readonly t: "kw"; readonly v: string }
  | { readonly t: "[" | "]" | "<<" | ">>" | "eof" };

class Lexer {
  readonly b: Uint8Array;
  pos: number;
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
    let out = "";
    while (this.pos < b.length && !WS.has(b[this.pos] as number) && !DELIM.has(b[this.pos] as number)) {
      const c = b[this.pos] as number;
      if (c === 0x23 && this.pos + 2 < b.length) {
        const hi = hexDigit(b[this.pos + 1] as number);
        const lo = hexDigit(b[this.pos + 2] as number);
        if (hi >= 0 && lo >= 0) {
          if (out.length < 256) out += String.fromCharCode((hi << 4) | lo);
          this.pos += 3;
          continue;
        }
      }
      if (out.length < 256) out += String.fromCharCode(c);
      this.pos += 1;
    }
    return out;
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

function hexDigit(c: number): number {
  if (c >= 0x30 && c <= 0x39) return c - 0x30;
  if (c >= 0x41 && c <= 0x46) return c - 0x37;
  if (c >= 0x61 && c <= 0x66) return c - 0x57;
  return -1;
}

function latin1(bytes: Uint8Array): string {
  let out = "";
  for (let i = 0; i < bytes.length; i += 8192) out += String.fromCharCode(...bytes.subarray(i, Math.min(bytes.length, i + 8192)));
  return out;
}

/** Parses one value; undefined on malformed or too deeply nested input (the caller stops reading it). */
function parseValue(lx: Lexer, depth: number, first?: Tok): PdfValue | undefined {
  if (depth > PDF_TEXT_LIMITS.maxNesting) return undefined;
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

class PdfDoc {
  readonly objects = new Map<number, PdfObject>();
  readonly trailers: PdfDict[] = [];
  readonly bytes: Uint8Array;
  readonly budget: Budget;
  constructor(bytes: Uint8Array, budget: Budget) {
    this.bytes = bytes;
    this.budget = budget;
  }

  load(): void {
    const text = latin1(this.bytes);
    const objRe = /(\d+)[\0\t\n\f\r ]+(\d+)[\0\t\n\f\r ]+obj(?![A-Za-z0-9_])/g;
    let m: RegExpExecArray | null;
    while ((m = objRe.exec(text)) !== null) {
      if (this.objects.size >= PDF_TEXT_LIMITS.maxObjects) {
        this.budget.truncated = true;
        break;
      }
      const num = Number(m[1]);
      const lx = new Lexer(this.bytes, m.index + m[0].length);
      const value = parseValue(lx, 0);
      if (value === undefined) continue;
      const after = lx.pos;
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
        objRe.lastIndex = Math.max(objRe.lastIndex, end);
      } else objRe.lastIndex = Math.max(objRe.lastIndex, after);
      this.objects.set(num, stream ? { value, stream } : { value });
    }
    const trailerRe = /trailer[\0\t\n\f\r ]*<</g;
    while ((m = trailerRe.exec(text)) !== null) {
      const v = parseValue(new Lexer(this.bytes, m.index + "trailer".length), 0);
      if (isDict(v)) this.trailers.push(v);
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
    for (const [num, offset] of entries) {
      if (this.objects.size >= PDF_TEXT_LIMITS.maxObjects) {
        this.budget.truncated = true;
        return;
      }
      if (this.objects.has(num)) continue;
      const value = parseValue(new Lexer(data, first + offset), 0);
      if (value !== undefined) this.objects.set(num, { value });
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

  /** The decoded stream bytes, or null for an unsupported filter or past the inflate budget. */
  decode(stream: PdfStream): Uint8Array | null {
    const filter = this.resolve(stream.dict.get("Filter"));
    const filters = Array.isArray(filter)
      ? filter.map((f) => nameOf(this.resolve(f)))
      : filter === undefined || filter === null
        ? []
        : [nameOf(filter)];
    let data: Uint8Array = stream.raw;
    for (const f of filters) {
      if (f === "FlateDecode" || f === "Fl") {
        const room = Math.min(PDF_TEXT_LIMITS.maxStreamBytes, PDF_TEXT_LIMITS.maxInflatedBytes - this.budget.inflated);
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
        this.budget.inflated += data.length;
      } else if (f === "ASCIIHexDecode" || f === "AHx") data = asciiHex(data);
      else if (f === "ASCII85Decode" || f === "A85") data = ascii85(data);
      else return null;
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

function ascii85(data: Uint8Array): Uint8Array {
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

// ---- Fonts ----

interface FontDecoder {
  /** Splits shown bytes into codes and maps each to text; codes without a mapping are counted. advance: the run's
   * width in text space per unit of font size, from the font's widths (null when the font gives none). */
  decode(bytes: Uint8Array): { readonly text: string; readonly unmapped: number; readonly advance: number | null };
}

/** Glyph widths per code in text space per unit font size: simple fonts' /Widths (Type3 scaled by its FontMatrix),
 * composite fonts' CID /W and /DW (Identity encodings, where the code is the CID). */
function makeWidths(doc: PdfDoc, font: PdfDict | null, composite: boolean): ((code: number) => number) | null {
  if (!font) return null;
  if (composite) {
    const descendants = doc.resolve(font.get("DescendantFonts"));
    const cid = Array.isArray(descendants) ? doc.dict(descendants[0]) : null;
    if (!cid) return null;
    const dwRaw = doc.resolve(cid.get("DW"));
    const dw = typeof dwRaw === "number" ? dwRaw : 1000;
    const widths = new Map<number, number>();
    const w = doc.resolve(cid.get("W"));
    if (Array.isArray(w)) {
      for (let i = 0; i < w.length && widths.size < 65_536; ) {
        const first = doc.resolve(w[i]);
        const second = doc.resolve(w[i + 1]);
        if (typeof first !== "number") break;
        if (Array.isArray(second)) {
          second.forEach((v, k) => {
            const n = doc.resolve(v);
            if (typeof n === "number") widths.set(first + k, n);
          });
          i += 2;
        } else {
          const width = doc.resolve(w[i + 2]);
          if (typeof second !== "number" || typeof width !== "number") break;
          for (let c = first; c <= second && c - first < 65_536; c += 1) widths.set(c, width);
          i += 3;
        }
      }
    }
    return (code) => (widths.get(code) ?? dw) / 1000;
  }
  const widthsRaw = doc.resolve(font.get("Widths"));
  const firstRaw = doc.resolve(font.get("FirstChar"));
  if (!Array.isArray(widthsRaw) || typeof firstRaw !== "number") return null;
  const matrix = doc.resolve(font.get("FontMatrix"));
  const scaleRaw = nameOf(font.get("Subtype")) === "Type3" && Array.isArray(matrix) ? doc.resolve(matrix[0]) : null;
  const scale = typeof scaleRaw === "number" ? Math.abs(scaleRaw) : 0.001;
  const list = widthsRaw.map((v) => doc.resolve(v));
  return (code) => {
    const v = list[code - firstRaw];
    return (typeof v === "number" ? v : 500) * scale;
  };
}

/** Windows-1252 differs from Latin-1 only in 0x80..0x9f. */
const WIN_ANSI_HIGH =
  "\u20ac\ufffd\u201a\u0192\u201e\u2026\u2020\u2021\u02c6\u2030\u0160\u2039\u0152\ufffd\u017d\ufffd\ufffd\u2018\u2019\u201c\u201d\u2022\u2013\u2014\u02dc\u2122\u0161\u203a\u0153\ufffd\u017e\u0178";
const GLYPH_NAMES: Readonly<Record<string, string>> = {
  space: " ", exclam: "!", quotedbl: "\u0022", numbersign: "#", dollar: "$", percent: "%", ampersand: "&",
  quotesingle: "'", parenleft: "(", parenright: ")", asterisk: "*", plus: "+", comma: ",", hyphen: "-", period: ".",
  slash: "/", zero: "0", one: "1", two: "2", three: "3", four: "4", five: "5", six: "6", seven: "7", eight: "8",
  nine: "9", colon: ":", semicolon: ";", less: "<", equal: "=", greater: ">", question: "?", at: "@",
  bracketleft: "[", backslash: "\u005c", bracketright: "]", asciicircum: "^", underscore: "_", grave: "\u0060",
  braceleft: "{", bar: "|", braceright: "}", asciitilde: "~", quoteleft: "\u2018", quoteright: "\u2019",
  quotedblleft: "\u201c", quotedblright: "\u201d", endash: "\u2013", emdash: "\u2014", bullet: "\u2022",
  ellipsis: "\u2026", fi: "fi", fl: "fl", ff: "ff", ffi: "ffi", ffl: "ffl", minus: "\u2212", copyright: "\u00a9",
  registered: "\u00ae", trademark: "\u2122", degree: "\u00b0", nbspace: "\u00a0",
};

function glyphText(name: string): string | null {
  if (/^[A-Za-z]$/.test(name)) return name;
  const known = GLYPH_NAMES[name];
  if (known !== undefined) return known;
  const uni = /^uni((?:[0-9A-Fa-f]{4})+)$/.exec(name);
  if (uni) {
    const hex = uni[1] as string;
    let out = "";
    for (let i = 0; i < hex.length; i += 4) out += String.fromCharCode(Number.parseInt(hex.slice(i, i + 4), 16));
    return out;
  }
  const u = /^u([0-9A-Fa-f]{4,6})$/.exec(name);
  if (u) {
    const cp = Number.parseInt(u[1] as string, 16);
    return cp <= 0x10ffff ? String.fromCodePoint(cp) : null;
  }
  return null;
}

function utf16be(bytes: Uint8Array): string {
  let out = "";
  for (let i = 0; i + 1 < bytes.length; i += 2) out += String.fromCharCode(((bytes[i] as number) << 8) | (bytes[i + 1] as number));
  return out;
}

function bytesToInt(bytes: Uint8Array): number {
  let v = 0;
  for (const b of bytes) v = v * 256 + b;
  return v;
}

const codeKey = (len: number, code: number): string => len + ":" + code;

interface ToUnicode {
  readonly ranges: Array<{ readonly len: number; readonly lo: number; readonly hi: number }>;
  readonly map: Map<string, string>;
}

/** A ToUnicode CMap: codespace ranges (the code lengths) and its bfchar / bfrange mappings. */
function parseToUnicode(data: Uint8Array): ToUnicode {
  const lx = new Lexer(data);
  const ranges: Array<{ len: number; lo: number; hi: number }> = [];
  const map = new Map<string, string>();
  let mode: "" | "space" | "char" | "range" = "";
  const operands: Array<Uint8Array | PdfValue[]> = [];
  for (;;) {
    const t = lx.next();
    if (t.t === "eof") break;
    if (t.t === "kw") {
      if (t.v === "begincodespacerange") mode = "space";
      else if (t.v === "beginbfchar") mode = "char";
      else if (t.v === "beginbfrange") mode = "range";
      else if (t.v.startsWith("end")) mode = "";
      operands.length = 0;
      continue;
    }
    if (t.t === "[") {
      const arr = parseValue(lx, 1, t);
      if (Array.isArray(arr)) operands.push(arr);
    } else if (t.t === "str") operands.push(t.v);
    else continue;
    if (mode === "space" && operands.length === 2) {
      const [lo, hi] = operands;
      if (lo instanceof Uint8Array && hi instanceof Uint8Array && lo.length > 0 && lo.length <= 4) ranges.push({ len: lo.length, lo: bytesToInt(lo), hi: bytesToInt(hi) });
      operands.length = 0;
    } else if (mode === "char" && operands.length === 2) {
      const [src, dst] = operands;
      if (src instanceof Uint8Array && dst instanceof Uint8Array && src.length > 0 && src.length <= 4) map.set(codeKey(src.length, bytesToInt(src)), utf16be(dst));
      operands.length = 0;
    } else if (mode === "range" && operands.length === 3) {
      const [lo, hi, dst] = operands;
      if (lo instanceof Uint8Array && hi instanceof Uint8Array && lo.length > 0 && lo.length <= 4) {
        const from = bytesToInt(lo);
        const to = Math.min(bytesToInt(hi), from + 65_535);
        if (dst instanceof Uint8Array && dst.length >= 2) {
          const base = utf16be(dst);
          const last = base.charCodeAt(base.length - 1);
          for (let code = from; code <= to; code += 1) map.set(codeKey(lo.length, code), base.slice(0, -1) + String.fromCharCode((last + (code - from)) & 0xffff));
        } else if (Array.isArray(dst)) {
          dst.forEach((item, i) => {
            if (item instanceof Uint8Array && from + i <= to) map.set(codeKey(lo.length, from + i), utf16be(item));
          });
        }
      }
      operands.length = 0;
    }
    if (map.size > 200_000) break;
  }
  return { ranges, map };
}

function makeFont(doc: PdfDoc, fontRef: PdfValue | undefined): FontDecoder {
  const font = doc.dict(fontRef);
  const composite = nameOf(font?.get("Subtype")) === "Type0";
  const toUnicode = doc.streamOf(font?.get("ToUnicode"));
  const cmapData = toUnicode ? doc.decode(toUnicode) : null;
  const cmap = cmapData ? parseToUnicode(cmapData) : null;
  const widthOf = makeWidths(doc, font, composite);
  if (cmap && cmap.map.size > 0) {
    const lens = [...new Set(cmap.ranges.map((r) => r.len))].sort((a, b) => a - b);
    const fallbackLen = composite ? 2 : 1;
    return {
      decode(bytes) {
        let text = "";
        let unmapped = 0;
        let advance = 0;
        for (let i = 0; i < bytes.length; ) {
          let len = 0;
          for (const l of lens) {
            if (i + l > bytes.length) break;
            const code = bytesToInt(bytes.subarray(i, i + l));
            if (cmap.ranges.some((r) => r.len === l && code >= r.lo && code <= r.hi)) {
              len = l;
              break;
            }
          }
          if (len === 0) len = Math.min(fallbackLen, bytes.length - i);
          const code = bytesToInt(bytes.subarray(i, i + len));
          const mapped = cmap.map.get(codeKey(len, code));
          if (mapped === undefined) unmapped += 1;
          else text += mapped;
          if (widthOf) advance += widthOf(code);
          i += len;
        }
        return { text, unmapped, advance: widthOf ? advance : null };
      },
    };
  }
  // Glyph ids of a composite font without a ToUnicode map cannot be turned into text.
  if (composite) return { decode: (bytes) => ({ text: "", unmapped: Math.ceil(bytes.length / 2), advance: null }) };
  const differences = new Map<number, string>();
  const encoding = doc.resolve(font?.get("Encoding"));
  if (isDict(encoding)) {
    const diffs = doc.resolve(encoding.get("Differences"));
    if (Array.isArray(diffs)) {
      let code = 0;
      for (const item of diffs) {
        if (typeof item === "number") code = item;
        else if (isName(item)) {
          const text = glyphText(item.n);
          if (text !== null) differences.set(code, text);
          code += 1;
        }
      }
    }
  }
  return {
    decode(bytes) {
      let text = "";
      let advance = 0;
      for (const b of bytes) {
        const diff = differences.get(b);
        if (diff !== undefined) text += diff;
        else if (b >= 0x80 && b <= 0x9f) text += WIN_ANSI_HIGH[b - 0x80] as string;
        else text += String.fromCharCode(b);
        if (widthOf) advance += widthOf(b);
      }
      return { text, unmapped: 0, advance: widthOf ? advance : null };
    },
  };
}

// ---- Content streams ----

const LATIN1_FONT: FontDecoder = { decode: (bytes) => ({ text: latin1(bytes), unmapped: 0, advance: null }) };

/** Collects shown text in reading order. Lines come from the text position (a new baseline starts a line); within
 * a line a gap wider than a fraction of the font size, measured from where the previous run ended, is a space. */
class TextSink {
  readonly parts: string[] = [];
  chars = 0;
  shows = 0;
  unmapped = 0;
  mapped = 0;
  full = false;
  // Text state: the line start and current point (text space, the matrix's translation), its scale, font size.
  x = 0;
  y = 0;
  lineX = 0;
  lineY = 0;
  scaleX = 1;
  scaleY = 1;
  fontSize = 1;
  private lastY: number | null = null;
  private lastEndX: number | null = null;
  private pendingSpace = false;
  private pendingLine = false;
  beginText(): void {
    this.x = this.lineX = 0;
    this.y = this.lineY = 0;
    this.scaleX = this.scaleY = 1;
  }
  setMatrix(a: number, d: number, e: number, f: number): void {
    this.scaleX = a === 0 ? 1 : a;
    this.scaleY = d === 0 ? 1 : d;
    this.x = this.lineX = e;
    this.y = this.lineY = f;
  }
  moveLine(tx: number, ty: number): void {
    this.lineX += tx * this.scaleX;
    this.lineY += ty * this.scaleY;
    this.x = this.lineX;
    this.y = this.lineY;
  }
  nextLine(): void {
    this.pendingLine = true;
    this.x = this.lineX;
  }
  /** A TJ adjustment, in thousandths of the font size (negative moves right). */
  adjust(thousandths: number, knownWidths: boolean): void {
    this.x -= (thousandths / 1000) * this.fontSize * this.scaleX;
    if (!knownWidths && thousandths < -200) this.pendingSpace = true;
  }
  page(): void {
    if (this.chars > 0) this.push("\n\n");
    this.lastY = null;
    this.lastEndX = null;
    this.pendingLine = false;
    this.pendingSpace = false;
  }
  show(text: string, unmapped: number, advance: number | null): void {
    this.shows += 1;
    this.unmapped += unmapped;
    this.mapped += text.length;
    const em = Math.abs(this.fontSize * this.scaleX) || 1;
    const startX = this.x;
    if (advance !== null) this.x += advance * this.fontSize * this.scaleX;
    if (text.length === 0) return;
    const prev = this.parts[this.parts.length - 1] ?? "";
    const tolerance = Math.max(1, Math.abs(this.fontSize * this.scaleY) * 0.3);
    const newLine = this.lastY !== null && (this.pendingLine || Math.abs(this.y - this.lastY) > tolerance);
    if (newLine) this.push("\n");
    else if (this.lastY !== null && prev.length > 0 && !/\s$/.test(prev) && !/^\s/.test(text)) {
      const gap = this.lastEndX === null ? null : Math.abs(startX - this.lastEndX);
      if (gap === null ? this.pendingSpace : gap > em * 0.15) this.push(" ");
    }
    this.pendingLine = false;
    this.pendingSpace = false;
    this.lastY = this.y;
    this.lastEndX = advance === null ? null : this.x;
    this.push(text);
  }
  private push(text: string): void {
    if (this.full) return;
    const room = PDF_TEXT_LIMITS.maxTextChars - this.chars;
    if (text.length > room) {
      this.parts.push(text.slice(0, room));
      this.chars += room;
      this.full = true;
      return;
    }
    this.parts.push(text);
    this.chars += text.length;
  }
}

function runContent(doc: PdfDoc, data: Uint8Array, resources: PdfDict | null, sink: TextSink, depth: number): void {
  const lx = new Lexer(data);
  const operands: PdfValue[] = [];
  const fonts = new Map<string, FontDecoder>();
  let font: FontDecoder = LATIN1_FONT;
  let knownWidths = false;
  const fontFor = (name: string): FontDecoder => {
    const fontDict = doc.dict(resources?.get("Font"));
    if (!fontDict) return LATIN1_FONT;
    let dec = fonts.get(name);
    if (!dec) {
      dec = makeFont(doc, fontDict.get(name));
      fonts.set(name, dec);
    }
    return dec;
  };
  const show = (s: PdfValue | undefined): void => {
    if (s instanceof Uint8Array) {
      const out = font.decode(s);
      knownWidths = out.advance !== null;
      sink.show(out.text, out.unmapped, out.advance);
    }
  };
  const num = (i: number): number => {
    const v = operands[operands.length - i];
    return typeof v === "number" ? v : 0;
  };
  for (;;) {
    if (sink.full) return;
    doc.budget.operators += 1;
    if (doc.budget.operators > PDF_TEXT_LIMITS.maxOperators) {
      doc.budget.truncated = true;
      return;
    }
    const t = lx.next();
    if (t.t === "eof") return;
    if (t.t !== "kw") {
      const v = parseValue(lx, 1, t);
      if (v === undefined) return;
      operands.push(v);
      if (operands.length > 64) operands.shift();
      continue;
    }
    switch (t.v) {
      case "BI": {
        // An inline image: skip its binary data up to the EI that ends it.
        const id = findWord(data, lx.pos, 0x49, 0x44);
        const end = id < 0 ? -1 : findWord(data, id + 3, 0x45, 0x49);
        if (end < 0) return;
        lx.pos = end + 2;
        break;
      }
      case "BT":
        sink.beginText();
        break;
      case "Tf": {
        const name = nameOf(operands[operands.length - 2]);
        if (name !== null) font = fontFor(name);
        sink.fontSize = num(1) || 1;
        break;
      }
      case "Td":
      case "TD":
        sink.moveLine(num(2), num(1));
        break;
      case "Tm":
        sink.setMatrix(num(6), num(3), num(2), num(1));
        break;
      case "T*":
        sink.nextLine();
        break;
      case "Tj":
        show(operands[operands.length - 1]);
        break;
      case "'":
      case "\u0022":
        sink.nextLine();
        show(operands[operands.length - 1]);
        break;
      case "TJ": {
        const arr = operands[operands.length - 1];
        if (Array.isArray(arr)) {
          for (const item of arr) {
            if (typeof item === "number") sink.adjust(item, knownWidths);
            else show(item);
          }
        }
        break;
      }
      case "Do": {
        if (depth >= PDF_TEXT_LIMITS.maxFormDepth) break;
        const name = nameOf(operands[operands.length - 1]);
        const xobjects = doc.dict(resources?.get("XObject"));
        const form = name !== null ? doc.streamOf(xobjects?.get(name)) : null;
        if (form && nameOf(form.dict.get("Subtype")) === "Form") {
          const body = doc.decode(form);
          if (body) runContent(doc, body, doc.dict(form.dict.get("Resources")) ?? resources, sink, depth + 1);
        }
        break;
      }
      default:
        break;
    }
    operands.length = 0;
  }
}

/** The next two-letter operator (ID, EI) standing alone between whitespace, from \u0060from\u0060; -1 when none. */
function findWord(data: Uint8Array, from: number, a: number, b: number): number {
  for (let i = Math.max(0, from); i + 1 < data.length; i += 1) {
    if (data[i] !== a || data[i + 1] !== b) continue;
    const before = i === 0 || WS.has(data[i - 1] as number);
    const after = i + 2 >= data.length || WS.has(data[i + 2] as number);
    if (before && after) return i;
  }
  return -1;
}

function isReadable(text: string): boolean {
  let total = 0;
  let printable = 0;
  for (const ch of text) {
    const code = ch.codePointAt(0) ?? 0;
    if (code === 10 || code === 32) continue;
    total += 1;
    if (code !== 0xfffd && code >= 0x20 && code !== 0x7f && !(code >= 0x80 && code < 0xa0)) printable += 1;
  }
  return total > 0 && printable / total >= 0.85;
}

function tidy(text: string): string {
  return text
    .replace(/[\u0000-\u0008\u000b\u000c\u000e-\u001f\u007f]/g, "")
    .split("\n")
    .map((line) => line.replace(/[ \t\u00a0]+/g, " ").trim())
    .join("\n")
    .replace(/\n{3,}/g, "\n\n")
    .trim();
}

/** Extracts the text of a PDF. Never throws; bounded in time and memory by PDF_TEXT_LIMITS. */
export function extractPdfText(input: Uint8Array, options?: { readonly inputTruncated?: boolean }): PdfTextResult {
  const budget = new Budget();
  let bytes = input;
  if (bytes.length > PDF_TEXT_LIMITS.maxInputBytes) {
    bytes = bytes.subarray(0, PDF_TEXT_LIMITS.maxInputBytes);
    budget.truncated = true;
  }
  const cut = (): boolean => options?.inputTruncated === true || budget.truncated;
  if (!latin1(bytes.subarray(0, Math.min(bytes.length, 1024))).includes("%PDF-")) return { status: "unreadable", text: "", pages: 0, truncated: cut() };
  const doc = new PdfDoc(bytes, budget);
  const sink = new TextSink();
  let pageCount = 0;
  try {
    doc.load();
    const pages = doc.pages();
    pageCount = pages.length;
    if (doc.encrypted()) return { status: "encrypted", text: "", pages: pageCount, truncated: cut() };
    if (pages.length > 0) {
      for (const page of pages) {
        sink.page();
        const contents = doc.resolve(page.dict.get("Contents"));
        const list = Array.isArray(contents) ? contents : [page.dict.get("Contents")];
        // A page's content array is one stream split in parts: join them before reading.
        const chunks: Uint8Array[] = [];
        for (const item of list) {
          const s = doc.streamOf(item);
          const data = s ? doc.decode(s) : null;
          if (data) chunks.push(data, Uint8Array.of(10));
        }
        runContent(doc, Buffer.concat(chunks), page.resources, sink, 0);
        if (sink.full) break;
      }
    } else {
      for (const s of doc.looseContentStreams()) {
        const data = doc.decode(s);
        if (data) runContent(doc, data, null, sink, 0);
        if (sink.full) break;
      }
    }
  } catch {
    budget.truncated = true;
  }
  const truncated = cut() || sink.full;
  const text = tidy(sink.parts.join(""));
  if (text.length > 0 && isReadable(text) && sink.mapped >= sink.unmapped) return { status: "text", text, pages: pageCount, truncated };
  if (sink.shows === 0 && pageCount > 0) return { status: "no_text", text: "", pages: pageCount, truncated };
  return { status: "unreadable", text: "", pages: pageCount, truncated };
}

/** The one-line note an agent reads with a PDF's text, or in its place; null when the whole text came out. */
export function pdfTextNote(result: PdfTextResult): string | null {
  switch (result.status) {
    case "text":
      return result.truncated ? "The PDF was cut at a size limit; this is the text of the part that was read." : null;
    case "encrypted":
      return "The PDF is encrypted; its text cannot be read. Use tab.screenshot() to view its pages.";
    case "no_text":
      return "The PDF has no text layer (scanned or image-only pages). Use tab.screenshot() to view its pages.";
    case "unreadable":
      return result.truncated
        ? "The PDF was cut at a size limit and the part that was read holds no readable text. Use tab.screenshot() to view its pages."
        : "The PDF's text could not be read (fonts without a Unicode map, or an unsupported format). Use tab.screenshot() to view its pages.";
  }
}

