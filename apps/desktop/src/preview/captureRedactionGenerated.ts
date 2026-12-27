// The part of the in-page mask helper (captureRedactionPage.ts) that reads the text a stylesheet adds with ::before and
// ::after. No text node holds it and no observer reports it, so it is read from computed styles. The helper runs from its
// own source text in the page: this is passed to it as source too and uses nothing but its argument. It decides nothing
// about secrets: main judges the text with the rules it has for all other text.
import type { CollectedText, LiveTextCandidate, LiveTextGroupSegment } from "./captureRedactionTypes.ts";

/** What the reader needs from the helper. */
export interface GeneratedTextPage {
  readonly roots: ReadonlySet<Document | ShadowRoot>;
  readonly inlineDisplays: ReadonlySet<string>;
  readonly isSkippedElement: (el: Element) => boolean;
  readonly blockContainerOf: (node: Node) => Node | null;
  /** Whether main still judges what changed since the page was read. Else it is masked. */
  readonly judges: () => boolean;
  /** New generated text was masked. texts: the text nodes it is drawn in one run with. */
  readonly onMask: (texts: ReadonlyArray<Text>) => void;
}

type Sides = { readonly left: number; readonly top: number; readonly right: number; readonly bottom: number };
export interface GeneratedText {
  /** Every inline run that generated text is part of. node: what to mask for the item. */
  readonly readAll: () => Array<{ readonly item: Omit<CollectedText, "index">; readonly node: Text | Element }>;
  /** Main has decided about what readAll answered. masked: the elements it masks. */
  readonly decide: (masked: ReadonlySet<Element>, all: boolean) => void;
  /** Reads the page again, or only some of its elements at once. Text that is new is judged by main or masked. */
  readonly look: (under?: ReadonlyArray<Node>) => void;
  readonly masksAnything: () => boolean;
  /** Where the masked text is drawn, before any clipping. clippedBy: starts above this element. Null: not known. */
  readonly places: () => Array<{ readonly rect: Sides; readonly clippedBy: Element | null } | null>;
  /** Every run that is new since the page was read, for main to judge. */
  readonly changed: () => ReadonlyArray<Omit<CollectedText, "index">>;
  /** Recordings: the block's run with its generated text, if it has some. */
  readonly runIn: (block: Node, own: Element) => LiveTextGroupSegment[] | undefined;
  readonly candidates: (from: number, budget: number) => LiveTextCandidate[];
  readonly clear: (unmask: ReadonlySet<number>) => void;
}
export type GeneratedTextReader = (page: GeneratedTextPage) => GeneratedText;

export const captureRedactionGenerated: GeneratedTextReader = function captureRedactionGenerated(page) {
  const PARTS = ["::before", "::after"] as const;
  /** Elements read at once when something changed: a recording reads the whole page again four times a second. */
  const MAX_AT_ONCE = 500, MAX_CHANGED_CHARS = 256 * 1024, MAX_KNOWN = 64, MAX_RUN_CHARS = 4 * 1024 * 1024;
  interface Item { readonly text: string; readonly leadingSep?: string; readonly maskedByCss?: boolean; readonly node: Text | Element }
  /** key: the number of the run's text, the same for every element in that run. size: its length. */
  interface Entry { readonly key: number; readonly size: number; readonly own: string[]; readonly run: Item[] }
  let entries = new Map<Element, Entry>();
  const runKeys = new Map<string, number>();
  let lastKey = 0, runChars = 0;
  const masked = new Set<Element>();
  /** The runs of an element main has let through. Text that is animated comes back to them. */
  let shown = new WeakMap<Element, Set<number>>(), declined = new WeakMap<Element, number>();
  let decided = false, maskAll = false, used = 0, group = 0;
  const changed: Array<Omit<CollectedText, "index">> = [], noted = new Set<number>();
  let offered: Array<{ readonly host: Element; readonly key: number }> = [], offeredFrom = 0;

  const px = (value: string): number => parseFloat(value) || 0;
  const isSet = (value: string | undefined): value is string => value !== undefined && value !== "" && value !== "none" && value !== "normal";
  const parentAcross = (node: Node): Element | null =>
    node.parentElement ?? (node.parentNode instanceof ShadowRoot ? node.parentNode.host : null);
  /** The strings of a computed content value. Pictures, counters and the alternative text after a slash are left out. */
  const stringsOf = (content: string): string => {
    const parts: string[] = [];
    for (const [whole, string] of content.matchAll(/url\("(?:[^"\\]|\\[\s\S])*"\)|"((?:[^"\\]|\\[\s\S])*)"|\//g)) {
      if (whole === "/") break;
      parts.push((string ?? "").replace(/\\([0-9a-f]{1,6})\s?|\\([\s\S])/gi, (_all, hex?: string, plain?: string) => (hex ? String.fromCodePoint(Math.min(parseInt(hex, 16), 0x10ffff)) : plain ?? "")));
    }
    return parts.join("");
  };
  /** An element with display: contents has no box of its own. */
  const boxOf = (host: Element): Element => {
    let cur = host;
    while (getComputedStyle(cur).display === "contents") {
      const parent = parentAcross(cur);
      if (!parent) break;
      cur = parent;
    }
    return cur;
  };
  /** Generated text that is drawn now. The glyphs of an icon font stand in the private use area: they say nothing. */
  const partOf = (host: Element, part: string): Item | undefined => {
    const style = getComputedStyle(host, part);
    if (!isSet(style.content)) return undefined;
    const text = stringsOf(style.content);
    if (!/[^\s\p{Co}]/u.test(text) || style.display === "none" || style.visibility !== "visible" || parseFloat(style.opacity) === 0) return undefined;
    const security = style.getPropertyValue("-webkit-text-security");
    return { text, node: host, ...(isSet(security) ? { maskedByCss: true } : {}) };
  };
  const partsOf = (host: Element): Item[] => {
    const parts = PARTS.flatMap((part) => partOf(host, part) ?? []);
    return parts.length === 0 || page.isSkippedElement(host) || !boxOf(host).checkVisibility() ? [] : parts;
  };
  const scopeOf = (node: Node): Node => {
    const block = page.blockContainerOf(node) ?? node, root = node.getRootNode();
    return block.getRootNode() === root ? block : root;
  };
  /** The inline run of a block with its generated text, in the order it is drawn. */
  const runOf = (scope: Node): Item[] => {
    const run: Item[] = [];
    let sep = "";
    const add = (item: Item | undefined): void => {
      if (!item) return;
      run.push({ ...item, ...(sep ? { leadingSep: sep } : {}) });
      sep = "";
    };
    const visit = (node: Node): void => {
      if (node instanceof Text) {
        const text = node.nodeValue ?? "";
        if (text.trim() === "") sep += text;
        else add({ text, node });
        return;
      }
      if (node instanceof Element) {
        if (page.isSkippedElement(node)) return;
        const display = node === scope ? "inline" : getComputedStyle(node).display;
        if (display === "none") return;
        if (!page.inlineDisplays.has(display)) { sep += "\n"; return; }
        add(partOf(node, PARTS[0]));
      }
      for (const child of node.childNodes) visit(child);
      if (node instanceof Element) add(partOf(node, PARTS[1]));
    };
    visit(scope);
    return run;
  };
  /** Counts on when the texts are forgotten: a run is then taken for a new one. */
  const keyOf = (run: Item[]): { readonly key: number; readonly size: number } => {
    const text = JSON.stringify(run.map((item) => [item.leadingSep, item.text, item.maskedByCss]));
    let key = runKeys.get(text);
    if (key === undefined) {
      runChars += text.length;
      if (runChars > MAX_RUN_CHARS) { runKeys.clear(); runChars = text.length; }
      key = lastKey += 1;
      runKeys.set(text, key);
    }
    return { key, size: text.length };
  };
  const read = (elements: Iterable<Element>): Map<Element, Entry> => {
    const found = new Map<Element, Entry>(), runs = new Map<Node, Omit<Entry, "own">>();
    for (const host of elements) {
      const own = partsOf(host);
      if (own.length === 0) continue;
      const scope = scopeOf(host);
      let known = runs.get(scope);
      if (!known) {
        const run = runOf(scope);
        known = { run, ...keyOf(run) };
        runs.set(scope, known);
      }
      found.set(host, { ...known, own: own.map((item) => item.text) });
    }
    return found;
  };
  function* everyElement(): Generator<Element> {
    for (const root of page.roots) yield* root.querySelectorAll("*");
  }
  const elementsUnder = (nodes: ReadonlyArray<Node>): Set<Element> => {
    const found = new Set<Element>();
    for (const node of nodes) {
      const top = node instanceof Element || node instanceof ShadowRoot ? node : parentAcross(node);
      if (!top?.isConnected) continue;
      if (top instanceof Element) found.add(top);
      for (const el of top.querySelectorAll("*")) {
        if (found.size >= MAX_AT_ONCE) return found;
        found.add(el);
      }
    }
    return found;
  };
  const letThrough = (host: Element, key: number): void => {
    const known = shown.get(host) ?? new Set<number>();
    if (known.size >= MAX_KNOWN) known.clear();
    shown.set(host, known.add(key));
    masked.delete(host);
  };
  const withoutNode = ({ node: _node, ...item }: Item): Omit<Item, "node"> => item;
  const note = (host: Element, { key, size, run }: Entry): boolean => {
    if (!noted.has(key)) {
      used += size;
      if (used > MAX_CHANGED_CHARS) return false;
      noted.add(key);
      group -= 1;
      for (const item of run) changed.push({ ...withoutNode(item), groupId: group });
    }
    letThrough(host, key);
    return true;
  };

  /** The element an absolute or fixed box is placed in, null for the page itself. */
  const holderOf = (host: Element, fixed: boolean): Element | null => {
    for (let cur: Element | null = host; cur; cur = cur.assignedSlot ?? parentAcross(cur)) {
      const style = getComputedStyle(cur);
      if (style.display === "contents") continue;
      if (!fixed && style.position !== "static") return cur;
      if ([style.transform, style.translate, style.scale, style.rotate, style.perspective, style.filter, style.backdropFilter].some(isSet)) return cur;
      if (/paint|layout|strict|content/.test(style.contain) || /transform|translate|scale|rotate|filter|perspective/.test(style.willChange)) return cur;
      if (isSet(style.getPropertyValue("container-type")) || style.getPropertyValue("content-visibility") === "auto") return cur;
    }
    return null;
  };
  /** Whether an element is drawn upright: only then its box says where something inside it is. */
  const isUpright = (el: Element): boolean => {
    for (let cur: Element | null = el; cur; cur = cur.assignedSlot ?? parentAcross(cur)) {
      const style = getComputedStyle(cur);
      if (isSet(style.rotate) || isSet(style.offsetPath)) return false;
      if (!isSet(style.transform)) continue;
      const m = new DOMMatrix(style.transform);
      if (!m.is2D || Math.abs(m.b) > 1e-6 || Math.abs(m.c) > 1e-6 || !(m.a > 0) || !(m.d > 0)) return false;
    }
    return true;
  };
  const shiftOf = (translate: string, width: number, height: number): [number, number] => {
    const [x = 0, y = 0] = isSet(translate) ? translate.split(" ").map((part, i) => px(part) * (part.endsWith("%") ? (i === 0 ? width : height) / 100 : 1)) : [];
    return [x, y];
  };
  type Place = { readonly rect: Sides; readonly clippedBy: Element | null };
  /** The box of generated text that is out of the flow, such as a tooltip. Null when it cannot be worked out. */
  const placedBox = (host: Element, style: CSSStyleDeclaration): Place | null => {
    if (![style.left, style.top, style.width, style.height].every((value) => value.endsWith("px")) || isSet(style.scale) || isSet(style.rotate) || isSet(style.offsetPath)) return null;
    const fixed = style.position === "fixed", holder = holderOf(host, fixed);
    let x = fixed ? 0 : -window.scrollX, y = fixed ? 0 : -window.scrollY, sx = 1, sy = 1;
    if (holder) {
      const boxes = holder.getClientRects(), box = boxes[0];
      if (!box || boxes.length !== 1 || !isUpright(holder)) return null;
      const own = getComputedStyle(holder), { offsetWidth, offsetHeight } = holder as HTMLElement;
      if (offsetWidth > 0) sx = box.width / offsetWidth;
      if (offsetHeight > 0) sy = box.height / offsetHeight;
      x = box.left + ((holder.clientLeft || px(own.borderLeftWidth)) - holder.scrollLeft) * sx;
      y = box.top + ((holder.clientTop || px(own.borderTopWidth)) - holder.scrollTop) * sy;
    }
    const whole = style.boxSizing === "border-box";
    const width = px(style.width) + (whole ? 0 : px(style.paddingLeft) + px(style.paddingRight) + px(style.borderLeftWidth) + px(style.borderRightWidth));
    const height = px(style.height) + (whole ? 0 : px(style.paddingTop) + px(style.paddingBottom) + px(style.borderTopWidth) + px(style.borderBottomWidth));
    const [dx, dy] = shiftOf(style.translate, width, height);
    const left = px(style.left) + px(style.marginLeft) + dx, top = px(style.top) + px(style.marginTop) + dy;
    const m = new DOMMatrix(isSet(style.transform) ? style.transform : undefined), [ox = 0, oy = 0] = style.transformOrigin.split(" ").map(px);
    if (!m.is2D) return null;
    const corners = [[0, 0], [width, 0], [0, height], [width, height]].map(([cx = 0, cy = 0]) => m.transformPoint({ x: cx - ox, y: cy - oy }));
    const xs = corners.map((point) => x + (left + ox + point.x) * sx), ys = corners.map((point) => y + (top + oy + point.y) * sy);
    // What is drawn beyond its own box: a line that does not wrap in a box of a set width.
    const over = style.overflow === "visible" && style.whiteSpace.includes("nowrap") ? px(style.fontSize) * stringsOf(style.content).length * sx : 0;
    const right = Math.min(...xs) + Math.max(over, Math.max(...xs) - Math.min(...xs));
    return { rect: { left: Math.min(...xs), top: Math.min(...ys), right, bottom: Math.max(...ys) }, clippedBy: null };
  };
  /** The box of the element, grown by as much as the generated text may be drawn beside its place in the line. */
  const flowBox = (host: Element, style: CSSStyleDeclaration): Place => {
    let el = boxOf(host);
    if (isSet(style.float) && getComputedStyle(el).display === "inline") {
      const block = page.blockContainerOf(el);
      if (block instanceof Element) el = block;
    }
    const box = el.getBoundingClientRect(), own = getComputedStyle(el), { offsetWidth, offsetHeight } = el as HTMLElement;
    const sx = offsetWidth > 0 ? box.width / offsetWidth : 1, sy = offsetHeight > 0 ? box.height / offsetHeight : 1, size = Math.max(box.width, box.height);
    let grow = 0;
    if (style.position !== "static") grow += Math.abs(px(style.left)) + Math.abs(px(style.top));
    for (const margin of [style.marginLeft, style.marginTop, style.marginRight, style.marginBottom]) grow += Math.max(0, -px(margin));
    for (const shift of shiftOf(style.translate, size, size)) grow += Math.abs(shift);
    if (isSet(style.transform)) {
      const m = new DOMMatrix(style.transform);
      grow += Math.abs(m.e) + Math.abs(m.f) + (m.a === 1 && m.d === 1 && m.b === 0 && m.c === 0 ? 0 : size * Math.max(1, Math.abs(m.a), Math.abs(m.b), Math.abs(m.c), Math.abs(m.d)));
    }
    if (isSet(style.scale) || isSet(style.rotate)) grow += size * Math.max(1, ...style.scale.split(" ").map(px));
    // The box of an inline element is as high as its own font, whatever stands in it.
    if (own.display === "inline") grow += Math.max(0, Math.max(px(style.fontSize) * 1.3, px(style.height)) - box.height / sy);
    grow *= Math.max(1, sx, sy);
    let left = box.left, right = box.right, bottom = box.bottom;
    if (own.overflowX === "visible") {
      if (own.direction === "rtl") left = Math.min(left, right - el.scrollWidth * sx);
      else right = Math.max(right, left + (el.clientLeft + el.scrollWidth) * sx);
    }
    if (own.overflowY === "visible") bottom = Math.max(bottom, box.top + (el.clientTop + el.scrollHeight) * sy);
    return { rect: { left: left - grow, top: box.top - grow, right: right + grow, bottom: bottom + grow }, clippedBy: el };
  };

  return {
    readAll: () => {
      entries = read(everyElement());
      const runs = new Map([...entries.values()].map((entry) => [entry.run, entry] as const));
      return [...runs.keys()].flatMap((run) => {
        group -= 1;
        return run.map((item) => ({ item: { ...withoutNode(item), groupId: group }, node: item.node }));
      });
    },
    decide: (hosts, all) => {
      decided = true; maskAll = all;
      masked.clear(); shown = new WeakMap(); declined = new WeakMap();
      for (const [host, { key }] of entries) {
        if (!all && !hosts.has(host)) { letThrough(host, key); continue; }
        masked.add(host);
        if (!all) declined.set(host, key);
      }
    },
    look: (under) => {
      if (!decided) return;
      const elements = under && elementsUnder(under), found = read(elements ?? everyElement());
      if (elements) { for (const el of elements) if (!found.has(el)) entries.delete(el); for (const [host, entry] of found) entries.set(host, entry); }
      else entries = found;
      for (const host of [...masked]) if (!entries.has(host)) masked.delete(host);
      const texts = new Set<Text>();
      let isNew = false;
      for (const [host, entry] of found) {
        if (masked.has(host) || (!maskAll && shown.get(host)?.has(entry.key))) continue;
        if (!maskAll && page.judges() && note(host, entry)) continue;
        masked.add(host); isNew = true;
        for (const { node } of entry.run) if (node instanceof Text) texts.add(node);
      }
      if (isNew) page.onMask([...texts]);
    },
    masksAnything: () => masked.size > 0,
    places: () => [...masked].flatMap((host) => (host.isConnected ? PARTS : []).flatMap((part) => {
      if (!partOf(host, part)) return [];
      const style = getComputedStyle(host, part);
      return [style.position === "absolute" || style.position === "fixed" ? placedBox(host, style) : flowBox(host, style)];
    })),
    changed: () => changed,
    runIn: (block, own) => {
      const run = [...entries].some(([host]) => block.contains(host)) ? runOf(block) : [];
      return run.length < 2 ? undefined
        : run.map(({ text, leadingSep, node }) => ({ text, ...(leadingSep ? { leadingSep } : {}), ...(node instanceof Text && own.contains(node) ? { own: true } : {}) }));
    },
    candidates: (from, budget) => {
      offered = []; offeredFrom = from;
      const found: LiveTextCandidate[] = [];
      let size = 0;
      for (const host of masked) {
        const entry = entries.get(host);
        if (maskAll || !entry || declined.get(host) === entry.key) continue;
        size += entry.size;
        if (size > budget) break;
        const groupTexts = entry.run.map(({ text, leadingSep, node }) => ({ text, ...(leadingSep ? { leadingSep } : {}), ...(node === host ? { own: true } : {}) }));
        found.push({
          index: from + offered.length, texts: entry.own, ...(groupTexts.length >= 2 ? { groupTexts } : {}),
          ...(entry.run.some((item) => item.node === host && item.maskedByCss) ? { maskedByCss: true } : {}),
        });
        offered.push({ host, key: entry.key });
      }
      return found;
    },
    clear: (unmask) => {
      const now = read(offered.map((offer) => offer.host));
      offered.forEach(({ host, key }, i) => {
        if (now.get(host)?.key !== key) return;
        if (unmask.has(offeredFrom + i)) letThrough(host, key);
        else declined.set(host, key);
      });
      offered = [];
    },
  };
};
