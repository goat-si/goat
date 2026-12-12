// Bounded, dependency-free PDF text extraction for tab.read() and tab.fetch() on PDF documents (Node's zlib only).
//
// Reads the page tree (catalog -> pages, inherited resources), each page's content streams and the Form XObjects
// they draw, and decodes shown strings with each font's ToUnicode CMap (CID / Identity-H fonts as Chrome, Word and
// most generators write them), else the simple font's encoding (WinAnsi plus /Differences). Object streams,
// FlateDecode, ASCIIHexDecode and ASCII85Decode are read; encrypted documents are reported, never decrypted.
// Every dimension is capped (input bytes, objects, pages, inflated bytes, operators, nesting, output characters),
// and a document past a cap answers what was read with truncated: true. The Rust copy is
// crates/goat2-host-screen/src/direct_cdp/pdf_text.rs; both read the same fixtures. The object layer is PdfTextParse.ts.
import { Budget, Lexer, PDF_TEXT_LIMITS, PdfDoc, WS, isDict, isName, latin1, nameOf, parseValue, type PdfDict, type PdfStream, type PdfValue } from "./PdfTextParse.ts";

export { PDF_TEXT_LIMITS };

/** text: readable text came out; encrypted: the document is encrypted; no_text: pages without any text (scanned
 * or image-only); unreadable: text whose characters cannot be mapped to Unicode, or no readable structure. */
export type PdfTextStatus = "text" | "encrypted" | "no_text" | "unreadable";

export interface PdfTextResult {
  readonly status: PdfTextStatus;
  readonly text: string;
  readonly pages: number;
  readonly truncated: boolean;
}

// ---- Fonts ----

interface FontDecoder {
  /** Splits shown bytes into codes and maps each to text; codes without a mapping are counted. advance: the run's
   * width in text space per unit of font size, from the font's widths (null when the font gives none). */
  decode(bytes: Uint8Array, room: number): { readonly text: string; readonly unmapped: number; readonly advance: number | null };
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
    // CIDs are bounded integers and every width written is work against the document's mapping budget, so a range
    // like [1e20 1e20 500] or many overlapping ranges cannot spin.
    const isCid = (v: PdfValue | undefined): v is number => typeof v === "number" && Number.isSafeInteger(v) && v >= 0 && v <= 0xffffffff;
    const charge = (): boolean => {
      doc.budget.cmapEntries += 1;
      if (doc.budget.cmapEntries <= PDF_TEXT_LIMITS.maxCmapEntries) return true;
      doc.budget.truncated = true;
      return false;
    };
    if (Array.isArray(w)) {
      scan: for (let i = 0; i < w.length; ) {
        // Every entry is work before its payload is read, so empty lists and reversed ranges in a /W array shared by
        // many fonts cannot multiply the walk.
        if (!charge()) break;
        const first = doc.resolve(w[i]);
        const second = doc.resolve(w[i + 1]);
        if (!isCid(first)) break;
        if (Array.isArray(second)) {
          for (let k = 0; k < second.length; k += 1) {
            if (!charge()) break scan;
            const n = doc.resolve(second[k]);
            if (typeof n === "number") widths.set(first + k, n);
          }
          i += 2;
        } else {
          const width = doc.resolve(w[i + 2]);
          if (!isCid(second) || typeof width !== "number") break;
          for (let c = first; c <= Math.min(second, first + 65_535); c += 1) {
            if (!charge()) break scan;
            widths.set(c, width);
          }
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
  // A Widths array shared by many fonts is work per font: it is charged to the mapping budget.
  doc.budget.cmapEntries += widthsRaw.length;
  if (doc.budget.cmapEntries > PDF_TEXT_LIMITS.maxCmapEntries) {
    doc.budget.truncated = true;
    return null;
  }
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
  bracketleft: "[", backslash: "\u005c", bracketright: "]", asciicircum: "^", underscore: "_", grave: "`",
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
    const parts: string[] = [];
    for (let i = 0; i < hex.length; i += 4) parts.push(String.fromCharCode(Number.parseInt(hex.slice(i, i + 4), 16)));
    return parts.join("");
  }
  const u = /^u([0-9A-Fa-f]{4,6})$/.exec(name);
  if (u) {
    const cp = Number.parseInt(u[1] as string, 16);
    return cp <= 0x10ffff ? String.fromCodePoint(cp) : null;
  }
  return null;
}

function utf16be(bytes: Uint8Array): string {
  const parts: string[] = [];
  for (let i = 0; i + 1 < bytes.length; i += 2) parts.push(String.fromCharCode(((bytes[i] as number) << 8) | (bytes[i + 1] as number)));
  return parts.join("");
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

/** Codespace ranges per code length, merged and sorted, so finding a code's length is a binary search. */
function codespaceIndex(ranges: ToUnicode["ranges"]): Array<{ readonly len: number; readonly spans: Array<[number, number]> }> {
  const byLen = new Map<number, Array<[number, number]>>();
  for (const r of ranges) {
    const list = byLen.get(r.len) ?? [];
    list.push([r.lo, r.hi]);
    byLen.set(r.len, list);
  }
  return [...byLen.entries()]
    .sort(([a], [b]) => a - b)
    .map(([len, list]) => {
      list.sort((a, b) => a[0] - b[0]);
      const spans: Array<[number, number]> = [];
      for (const [lo, hi] of list) {
        const last = spans[spans.length - 1];
        if (last && lo <= last[1] + 1) last[1] = Math.max(last[1], hi);
        else spans.push([lo, hi]);
      }
      return { len, spans };
    });
}

function inSpans(spans: ReadonlyArray<readonly [number, number]>, code: number): boolean {
  let lo = 0;
  let hi = spans.length - 1;
  while (lo <= hi) {
    const mid = (lo + hi) >> 1;
    const span = spans[mid] as readonly [number, number];
    if (code < span[0]) hi = mid - 1;
    else if (code > span[1]) lo = mid + 1;
    else return true;
  }
  return false;
}

/** A ToUnicode CMap: codespace ranges (the code lengths) and its bfchar / bfrange mappings. */
function parseToUnicode(data: Uint8Array, budget: Budget): ToUnicode {
  const lx = new Lexer(data);
  const ranges: Array<{ len: number; lo: number; hi: number }> = [];
  const map = new Map<string, string>();
  // Every write counts against the document's budget, overwrites included, so repeated ranges cannot spin.
  // A destination longer than any real mapping is skipped (its code stays unmapped), and all mapped text together
  // is capped, so a short CMap cannot hold gigabytes.
  const set = (key: string, value: string): boolean => {
    budget.cmapEntries += 1;
    if (budget.cmapEntries > PDF_TEXT_LIMITS.maxCmapEntries) {
      budget.truncated = true;
      return false;
    }
    if (value.length > PDF_TEXT_LIMITS.maxCmapDestUnits) {
      budget.truncated = true;
      return true;
    }
    budget.cmapChars += value.length;
    if (budget.cmapChars > PDF_TEXT_LIMITS.maxCmapChars) {
      budget.truncated = true;
      return false;
    }
    map.set(key, value);
    return true;
  };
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
      // Array elements count against the mapping budget as they are built.
      lx.room = PDF_TEXT_LIMITS.maxCmapEntries - budget.cmapEntries;
      const arr = parseValue(lx, 1, t);
      budget.cmapEntries = PDF_TEXT_LIMITS.maxCmapEntries - lx.room;
      if (lx.exhausted) {
        budget.truncated = true;
        break;
      }
      if (Array.isArray(arr)) operands.push(arr);
    } else if (t.t === "str") operands.push(t.v);
    else continue;
    if (mode === "space" && operands.length === 2) {
      const [lo, hi] = operands;
      // A codespace range counts against the mapping budget like a mapping.
      budget.cmapEntries += 1;
      if (budget.cmapEntries > PDF_TEXT_LIMITS.maxCmapEntries) budget.truncated = true;
      else if (lo instanceof Uint8Array && hi instanceof Uint8Array && lo.length > 0 && lo.length <= 4) ranges.push({ len: lo.length, lo: bytesToInt(lo), hi: bytesToInt(hi) });
      operands.length = 0;
    } else if (mode === "char" && operands.length === 2) {
      const [src, dst] = operands;
      if (src instanceof Uint8Array && dst instanceof Uint8Array && src.length > 0 && src.length <= 4) set(codeKey(src.length, bytesToInt(src)), utf16be(dst));
      operands.length = 0;
    } else if (mode === "range" && operands.length === 3) {
      const [lo, hi, dst] = operands;
      if (lo instanceof Uint8Array && hi instanceof Uint8Array && lo.length > 0 && lo.length <= 4) {
        const from = bytesToInt(lo);
        const to = Math.min(bytesToInt(hi), from + 65_535);
        if (dst instanceof Uint8Array && dst.length > PDF_TEXT_LIMITS.maxCmapDestUnits * 2) budget.truncated = true;
        else if (dst instanceof Uint8Array && dst.length >= 2) {
          const base = utf16be(dst);
          const last = base.charCodeAt(base.length - 1);
          for (let code = from; code <= to; code += 1) {
            if (!set(codeKey(lo.length, code), base.slice(0, -1) + String.fromCharCode((last + (code - from)) & 0xffff))) break;
          }
        } else if (Array.isArray(dst)) {
          dst.forEach((item, i) => {
            if (item instanceof Uint8Array && from + i <= to) set(codeKey(lo.length, from + i), utf16be(item));
          });
        }
      }
      operands.length = 0;
    }
    if (budget.cmapEntries > PDF_TEXT_LIMITS.maxCmapEntries) break;
  }
  return { ranges, map };
}

function makeFont(doc: PdfDoc, fontRef: PdfValue | undefined): FontDecoder {
  const font = doc.dict(fontRef);
  const composite = nameOf(font?.get("Subtype")) === "Type0";
  const toUnicode = doc.streamOf(font?.get("ToUnicode"));
  const cmapData = toUnicode ? doc.decode(toUnicode) : null;
  const cmap = cmapData ? parseToUnicode(cmapData, doc.budget) : null;
  const widthOf = makeWidths(doc, font, composite);
  if (cmap && cmap.map.size > 0) {
    const index = codespaceIndex(cmap.ranges);
    const fallbackLen = composite ? 2 : 1;
    return {
      decode(bytes, room) {
        const parts: string[] = [];
        let textLength = 0;
        let unmapped = 0;
        let advance = 0;
        for (let i = 0; i < bytes.length; ) {
          // The output stops at the room the sink has left: nothing past it is ever built.
          if (textLength >= room) {
            doc.budget.truncated = true;
            break;
          }
          // Each glyph is work: past the operator budget the rest of the string is not decoded.
          doc.budget.operators += 1;
          if (doc.budget.operators > PDF_TEXT_LIMITS.maxOperators) {
            doc.budget.truncated = true;
            break;
          }
          let len = 0;
          for (const { len: l, spans } of index) {
            if (i + l > bytes.length) break;
            if (inSpans(spans, bytesToInt(bytes.subarray(i, i + l)))) {
              len = l;
              break;
            }
          }
          if (len === 0) len = Math.min(fallbackLen, bytes.length - i);
          const code = bytesToInt(bytes.subarray(i, i + len));
          const mapped = cmap.map.get(codeKey(len, code));
          if (mapped === undefined) unmapped += 1;
          else { parts.push(mapped); textLength += mapped.length; }
          if (widthOf) advance += widthOf(code);
          i += len;
        }
        return { text: parts.join(""), unmapped, advance: widthOf ? advance : null };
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
      // A Differences array shared by many fonts is work per font: every entry is charged to the mapping budget.
      for (const item of diffs) {
        doc.budget.cmapEntries += 1;
        if (doc.budget.cmapEntries > PDF_TEXT_LIMITS.maxCmapEntries) {
          doc.budget.truncated = true;
          break;
        }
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
    decode(bytes, room) {
      const parts: string[] = [];
      let textLength = 0;
      let advance = 0;
      for (const b of bytes) {
        // A glyph name can map one byte to many units: the length produced so far is checked before each glyph.
        if (textLength >= room) {
          doc.budget.truncated = true;
          break;
        }
        const diff = differences.get(b);
        const value = diff !== undefined ? diff : b >= 0x80 && b <= 0x9f ? WIN_ANSI_HIGH[b - 0x80] as string : String.fromCharCode(b);
        parts.push(value);
        textLength += value.length;
        if (widthOf) advance += widthOf(b);
      }
      return { text: parts.join(""), unmapped: 0, advance: widthOf ? advance : null };
    },
  };
}

// ---- Content streams ----

const LATIN1_FONT: FontDecoder = { decode: (bytes, room) => ({ text: latin1(bytes.subarray(0, Math.max(0, room))), unmapped: 0, advance: null }) };

/** Collects shown text in reading order. Lines come from the text position (a new baseline starts a line); within
 * a line a gap wider than a fraction of the font size, measured from where the previous run ended, is a space. */
class TextSink {
  readonly parts: string[] = [];
  /** Font decoders of this document, by font object. */
  readonly fonts = new Map<PdfDict, FontDecoder>();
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
  let font: FontDecoder = LATIN1_FONT;
  let knownWidths = false;
  const fontFor = (name: string): FontDecoder => {
    const fontDict = doc.dict(resources?.get("Font"));
    if (!fontDict) return LATIN1_FONT;
    // One decoder per font object per document: a CMap is parsed once however many pages or forms use it.
    const fontObj = doc.dict(fontDict.get(name));
    if (!fontObj) return makeFont(doc, undefined);
    let dec = sink.fonts.get(fontObj);
    if (!dec) {
      dec = makeFont(doc, fontObj);
      sink.fonts.set(fontObj, dec);
    }
    return dec;
  };
  const show = (s: PdfValue | undefined): void => {
    if (s instanceof Uint8Array) {
      // One unit more than the sink has left, so a cut run still fills it and marks it full.
      const out = font.decode(s, PDF_TEXT_LIMITS.maxTextChars - sink.chars + 1);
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
      // Operand values (the items of a TJ array included) count against the operator budget as they are built.
      lx.room = PDF_TEXT_LIMITS.maxOperators - doc.budget.operators;
      const v = parseValue(lx, 1, t);
      doc.budget.operators = PDF_TEXT_LIMITS.maxOperators - lx.room;
      if (lx.exhausted) {
        doc.budget.truncated = true;
        return;
      }
      if (v === undefined) {
        doc.budget.incomplete = true;
        return;
      }
      operands.push(v);
      if (operands.length > 64) operands.shift();
      continue;
    }
    switch (t.v) {
      case "BI": {
        // An inline image: skip its binary data up to the EI that ends it.
        const id = findWord(data, lx.pos, 0x49, 0x44);
        const end = id < 0 ? -1 : findWord(data, id + 3, 0x45, 0x49);
        if (end < 0) {
          doc.budget.incomplete = true;
          return;
        }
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
        if (depth >= PDF_TEXT_LIMITS.maxFormDepth) {
          doc.budget.incomplete = true;
          break;
        }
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

/** The next two-letter operator (ID, EI) standing alone between whitespace, from `from`; -1 when none. */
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

/** Reads each page's content (its parts joined: a content array is one stream split in parts) with its resources. */
function readPages(doc: PdfDoc, pages: ReturnType<PdfDoc["pages"]>, sink: TextSink, used: Set<PdfStream>): void {
  for (const page of pages) {
    sink.page();
    const contents = doc.resolve(page.dict.get("Contents"));
    const list = Array.isArray(contents) ? contents : [page.dict.get("Contents")];
    const chunks: Uint8Array[] = [];
    for (const item of list) {
      // Every reference is work, followed or not, so many pages sharing one large content array cannot multiply it.
      if (!doc.spend(1)) break;
      const stream = doc.streamOf(item);
      if (stream) used.add(stream);
      const data = stream ? doc.decode(stream) : null;
      if (data) chunks.push(data, Uint8Array.of(10));
      // Past a budget nothing more is read: the remaining references are not even looked at.
      if (doc.budget.truncated) break;
    }
    runContent(doc, Buffer.concat(chunks), page.resources, sink, 0);
    if (sink.full || doc.budget.truncated) return;
  }
}

/**
 * Every string a PDF shows, for secret checks before printed bytes leave (tab.pdf()): the page tree's text decoded
 * with its fonts, plus every content-like stream no page uses (read as Latin-1), with no readability filter. Reading
 * a PDF answers extractPdfText; this scan is deliberately wider so nothing a viewer could show escapes the check.
 * complete is false when any part could not be read (a cap, a stream that would not decode, encryption, a parse
 * error): the caller then withholds the bytes, since what was not read was not checked.
 */
export function scanPdfText(input: Uint8Array): { readonly text: string; readonly complete: boolean } {
  const bytes = input.length > PDF_TEXT_LIMITS.maxInputBytes ? input.subarray(0, PDF_TEXT_LIMITS.maxInputBytes) : input;
  const budget = new Budget();
  const doc = new PdfDoc(bytes, budget);
  const sink = new TextSink();
  let complete = bytes.length === input.length && latin1(bytes.subarray(0, Math.min(bytes.length, 1024))).includes("%PDF-");
  try {
    doc.load();
    const used = new Set<PdfStream>();
    readPages(doc, doc.pages(), sink, used);
    for (const stream of doc.looseContentStreams()) {
      if (used.has(stream) || sink.full) continue;
      const data = doc.decode(stream);
      sink.page();
      if (data) runContent(doc, data, null, sink, 0);
    }
    if (doc.encrypted()) complete = false;
  } catch {
    // What was read so far is still checked, and the scan is incomplete.
    complete = false;
  }
  // Glyphs without a Unicode map could spell anything: they make the scan incomplete too.
  if (budget.truncated || budget.incomplete || sink.full || sink.unmapped > 0) complete = false;
  return { text: tidy(sink.parts.join("")), complete };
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
    if (pages.length > 0) readPages(doc, pages, sink, new Set());
    else {
      for (const s of doc.looseContentStreams()) {
        const data = doc.decode(s);
        if (data) runContent(doc, data, null, sink, 0);
        if (sink.full || budget.truncated) break;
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

