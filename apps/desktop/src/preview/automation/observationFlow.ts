// How a page reads as text: the line, link, list item, table cell and region each text is in, in the order a person reads
// them. Worked out from a snapshot, without page script: it lists the nodes as they are shown, what is slotted inside its
// slot. Only numbers and fixed words go along with a text.
import type { ObservedElement } from "./Observation.ts";

export interface ReadFlow {
  readonly block: number;
  /** The block of the page it stands in. The items of a row share theirs. */
  readonly box?: number;
  /** What stood before the text in its line: 1 for space the page has, 2 for the edge of a box. */
  readonly gap?: 1 | 2;
  readonly region?: "main" | "live" | "side";
  readonly link?: number;
  readonly item?: number;
  readonly depth?: number;
  readonly ordinal?: number;
  readonly table?: number;
  readonly row?: number;
  readonly col?: number;
  readonly pre?: number;
}

type Row = ObservedElement & { readonly sensitive?: boolean };

export interface ReadDocument {
  readonly url: string;
  readonly count: number;
  readonly parentOf: (node: number) => number;
  readonly typeOf: (node: number) => number | undefined;
  readonly tagOf: (node: number) => string;
  readonly attrsOf: (node: number) => Readonly<Record<string, string>>;
  readonly textOf: (node: number) => string;
  /** A computed style, or "" where the node has no box of its own. */
  readonly styleOf: (node: number, name: "display" | "opacity" | "visibility") => string;
  /** What an observation takes from a node itself. */
  readonly rowOf: (node: number) => Row | undefined;
  /** What it takes from the document inside a frame. */
  readonly insideOf: (node: number) => ReadonlyArray<Row>;
}

const ROLES: Readonly<Record<string, string>> = {
  UL: "list", OL: "list", MENU: "list", LI: "listitem", TABLE: "table", TR: "row", TD: "cell", TH: "columnheader",
  H1: "heading", H2: "heading", H3: "heading", H4: "heading", H5: "heading", H6: "heading",
};
const CELLS = /^(?:cell|gridcell|columnheader|rowheader)$/;
const LIVE = /^(?:alert|alertdialog|dialog|status)$/;
const SECTIONS = /^(?:ARTICLE|ASIDE|MAIN|NAV|SECTION)$/;
/** A page chooses the number of a list item, so a long one could be a secret. */
const MAX_ORDINAL = 99_999;
const isBlank = (text: string | undefined) => text === undefined || text.trim() === "";

interface Place extends Omit<ReadFlow, "block" | "gap"> {
  readonly level?: number;
  readonly href?: string;
  readonly count?: { n: number } | undefined;
  readonly cells?: { n: number };
  readonly flex?: boolean;
  readonly clear?: boolean;
  readonly sectioned?: boolean;
}

/** The children of each node that have a box, last to first in the list of nodes. */
function boxedChildren(doc: ReadDocument): (node: number) => ReadonlyArray<number> {
  const hasBox = new Uint8Array(doc.count);
  const children: number[][] = Array.from({ length: doc.count }, () => []);
  for (let node = doc.count - 1; node >= 0; node--) {
    if (doc.styleOf(node, "display") !== "" || doc.textOf(node) !== "") hasBox[node] = 1;
    const parent = doc.parentOf(node);
    // The page's own marks, as those of a list, are no text of it.
    if (!hasBox[node] || parent < 0 || doc.tagOf(node).startsWith("::")) continue;
    hasBox[parent] = 1;
    children[parent]?.push(node);
  }
  return (node) => children[node] ?? [];
}

function regionOf(now: Place, tag: string, role: string): ReadFlow["region"] {
  if (tag === "MAIN" || role === "main") return "main";
  if (now.region === "main" || now.region === "live") return now.region;
  if (tag === "DIALOG" || LIVE.test(role)) return "live";
  return tag === "NAV" || role === "navigation" || role === "contentinfo" || (tag === "FOOTER" && !now.sectioned) ? "side" : now.region;
}

type OpenPlace = { -readonly [K in keyof Place]: Place[K] };
type Step = { readonly node: number; readonly at: Place; readonly leave?: () => void };

class PageReading {
  private readonly rows: Row[] = [];
  private readonly doc: ReadDocument;
  private readonly childrenOf: (node: number) => ReadonlyArray<number>;
  private block = 1;
  private ids = 0;
  private said = 0;
  private gap: 1 | 2 | undefined;
  private broke = false;

  constructor(doc: ReadDocument) { this.doc = doc; this.childrenOf = boxedChildren(doc); }

  private isDataTable(table: number): boolean {
    let widest = 0, lines = 0;
    const open: number[] = [...this.childrenOf(table)];
    for (let node = open.pop(); node !== undefined; node = open.pop()) {
      const tag = this.doc.typeOf(node) === 1 ? this.doc.tagOf(node) : "";
      if (tag === "TABLE") return false;
      if (tag === "TH" || tag === "CAPTION") widest = lines = 2;
      if (tag === "TR") {
        lines += 1;
        widest = Math.max(widest, this.childrenOf(node).filter((cell) => this.doc.typeOf(cell) === 1).length);
      }
      open.push(...this.childrenOf(node));
    }
    return lines > 1 && widest > 1;
  }

  private enterList(next: OpenPlace, now: Place, tag: string, role: string, attrs: Readonly<Record<string, string>>): void {
    if (role === "list") next.count = tag === "OL" ? { n: Number.parseInt(attrs["start"] ?? "1", 10) - 1 || 0 } : undefined;
    if (role !== "listitem") return;
    next.item = this.ids += 1;
    next.depth = (now.depth ?? 0) + 1;
    delete next.ordinal;
    if (!now.count) return;
    now.count.n = Number.parseInt(attrs["value"] ?? "", 10) || now.count.n + 1;
    if (now.count.n >= 0 && now.count.n <= MAX_ORDINAL) next.ordinal = now.count.n;
  }

  private enterTable(next: OpenPlace, now: Place, node: number, tag: string, role: string, colspan: string | undefined): void {
    if (tag === "TABLE" && role === "table" ? this.isDataTable(node) : /^(?:table|grid|treegrid)$/.test(role)) next.table = this.ids += 1;
    if (next.table === undefined) return;
    if (role === "row") {
      next.row = this.ids += 1;
      next.cells = { n: 0 };
      delete next.col;
    } else if (now.cells && now.col === undefined && CELLS.test(role)) {
      next.col = now.cells.n;
      now.cells.n += Math.min(Number.parseInt(colspan ?? "1", 10) || 1, 64);
    }
  }

  private enter(node: number, now: Place, tag: string, role: string): Place {
    const { doc } = this;
    const attrs = doc.attrsOf(node);
    const next: OpenPlace = { ...now };
    if (doc.styleOf(node, "opacity") === "0") next.clear = true;
    if (SECTIONS.test(tag)) next.sectioned = true;
    const region = regionOf(now, tag, role);
    if (region) next.region = region;
    if (tag === "PRE") next.pre = this.ids += 1;
    if (tag === "A" && attrs["href"]) {
      next.href = URL.canParse(attrs["href"], doc.url) ? new URL(attrs["href"], doc.url).href : attrs["href"];
      next.link = this.ids += 1;
    }
    if (role === "heading") next.level = Number(/^H[1-6]$/.test(tag) ? tag.slice(1) : attrs["aria-level"]) || 2;
    this.enterList(next, now, tag, role, attrs);
    this.enterTable(next, now, node, tag, role, attrs["colspan"]);
    return next;
  }

  private place(row: Row, { level, href, count: _count, cells: _cells, flex: _flex, clear: _clear, sectioned: _sectioned, ...at }: Place, words: Partial<Row>): void {
    const { name: _name, text: _text, href: _href, level: _level, ...rest } = row;
    const { block, gap } = this;
    this.rows.push({ ...rest, ...words, ...(level !== undefined ? { level } : {}), ...(href !== undefined ? { href } : {}), flow: { ...at, block, ...(gap ? { gap } : {}) } });
    this.said += 1;
  }

  private readText(node: number, at: Place): void {
    const text = this.doc.textOf(node);
    if (at.clear || text === "" || this.doc.styleOf(node, "visibility") === "hidden") return;
    if (at.pre === undefined && isBlank(text)) {
      if (!this.broke) this.gap ??= 1;
      return;
    }
    const own = this.doc.rowOf(node);
    if (!own) return;
    this.place(own, at, { text: own.text ?? "" });
    [this.gap, this.broke] = [undefined, false];
  }

  private edge(breaks: boolean, display: string): void {
    if (breaks) this.block += 1;
    this.broke ||= breaks;
    if (display.startsWith("inline-")) this.gap ??= 2;
  }

  private readNode(node: number, at: Place, open: Step[]): void {
    const { doc } = this;
    const own = doc.rowOf(node);
    const isElement = doc.typeOf(node) === 1;
    const tag = isElement ? doc.tagOf(node) : "";
    const role = isElement ? ((doc.attrsOf(node)["role"] ?? "").trim().toLowerCase().split(/\s+/)[0] || ROLES[tag] || "") : "";
    const display = isElement ? doc.styleOf(node, "display") : "";
    const inline = display === "" || /^(?:inline|contents|ruby)/.test(display);
    const breaks = tag === "BR" || tag === "IFRAME" || role === "heading" || role === "listitem" || !inline;
    this.edge(breaks, display);
    const entered = isElement ? this.enter(node, at, tag, role) : at;
    const flex = display === "" ? at.flex : /flex|grid/.test(display);
    const inside: Place = { ...entered, ...(!inline && !at.flex ? { box: (this.ids += 1) } : {}), ...(flex === undefined ? {} : { flex }) };
    const before = this.said;
    if (own && (own.omitted !== undefined || own.sensitive)) this.rows.push(own);
    else if (own?.field && own.name) {
      this.place(own, inside, { name: own.name });
      [this.gap, this.broke] = [undefined, false];
    }
    const { region } = inside;
    for (const row of doc.insideOf(node)) this.rows.push(row.flow && region ? { ...row, flow: { region, ...row.flow } } : row);
    const leave = (): void => {
      // A picture, an icon button or a box with a label reads as its name.
      if (this.said === before && !inside.clear && own?.name && own.omitted === undefined && !own.sensitive) this.place(own, inside, { name: own.name });
      this.edge(breaks, display);
    };
    open.push({ node, at, leave });
    for (const child of this.childrenOf(node)) open.push({ node: child, at: inside });
  }

  read(): Row[] {
    const open: Step[] = [{ node: 0, at: {} }];
    for (let step = open.pop(); step; step = open.pop()) {
      if (step.leave) step.leave();
      else if (this.doc.typeOf(step.node) === 3) this.readText(step.node, step.at);
      else this.readNode(step.node, step.at, open);
    }
    return this.rows;
  }
}

/** The rows of a document that say something, in reading order and with their place. A row that is left out for its
 * content comes along without one. */
export const rowsInReadingOrder = (doc: ReadDocument): Row[] => new PageReading(doc).read();
