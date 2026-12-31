// What of a page an observation delivers. The whole page is masked first: a secret split over elements is only
// recognised while all of them are there.
import { DEFAULT_OBSERVATION_LIMITS, finalizeObservation, joinedHits, TRUNCATION_MARKER, type Observation, type ObservationDraft, type ObservationLimits, type ObservationMasking, type ObservedElement } from "./Observation.ts";
import { MAX_DRAFT_ELEMENTS, type DomSnapshot } from "./ObservationDraftBuilder.ts";

const INTERACTIVE_ROLES: ReadonlySet<string> = new Set([
  "button", "link", "textbox", "searchbox", "combobox", "checkbox", "radio", "switch", "slider", "spinbutton", "tab",
  "menuitem", "menuitemcheckbox", "menuitemradio", "option", "treeitem", "gridcell",
]);

const EVERYTHING: ObservationLimits = { ...DEFAULT_OBSERVATION_LIMITS, maxElements: Infinity, maxFrames: Infinity, maxSelected: Infinity, maxTextChars: Infinity };

export interface ObservationFilter {
  /** The nodes of the page's own document that a scope holds. */
  readonly scope?: ReadonlySet<number> | undefined;
  readonly interactiveOnly?: boolean | undefined;
  readonly fullPage?: boolean | undefined;
  /** For read_page: the texts in reading order, without navigation and footer unless a scope asks for them. */
  readonly read?: boolean | undefined;
}

const ENDS_IN_WORD = /[\p{L}\p{N}_*.:;,"'-]$/u;
const STARTS_IN_WORD = /^[\p{L}\p{N}_*.-]/u;
const HEADER = /^\s*(?:(?:set-)?cookie|authorization|proxy-)/i;
/** The lengths of the secrets that no letter or digit may follow: card numbers and one kind of key. Both hold digits. */
const [MIN_CLOSED_SECRET, MAX_CLOSED_SECRET] = [13, 64];
/** How many edges of lines and boxes are each tried as the one that stands for a space. */
const MAX_PLACES = 6;
/** How far a search goes at first. It goes further where it ends inside a secret, a token in parts or an address. */
const FIRST_REACH = 256;
const [TOKEN, NO_TOKEN, OPEN_ADDRESS] = [/eyJ|g2s1\.|:\/\//, /[^\w.+/=-]/, /:\/\/[^\s/?#@"'<>`\\,;&()[\]{}|]*@?$/];
/** More of one text than a read delivers. */
const MAX_SEARCHED = 120_000;
/** The names of plans and tabs in a row are no credentials: "Basic", "Standard", "Premium". */
const NAME = /^\s*(?:[A-Za-z][a-z]{2,}|[A-Z]{3,5})\+?(?:\s|$)/;
/** What stands between two texts. Without any, they are put together as the page has them. */
type Between = "" | " " | ((next: number) => string) | undefined;

/** Whether a read shows the space of a text as it is. */
const isCode = (el: ObservedElement | undefined): boolean => el?.flow?.pre !== undefined && el.flow.row === undefined;
const bothEnds = (text: string): string => (text.length > MAX_SEARCHED ? text.slice(0, MAX_SEARCHED / 2) + "\n" + text.slice(-MAX_SEARCHED / 2) : text);
const oneSpaced = (text: string): string => text.replace(/\s+/g, " ");

/** Whether texts count up, as the days of a month and the links to more pages do. The digits of a card never do. */
const countsUp = (texts: ReadonlyArray<string>): boolean =>
  texts.length > 1 && texts.every((text, at) => /^\s*\d{1,9}\s*$/.test(text) && (at === 0 || Number(text) === Number(texts[at - 1]) + 1 || (Number(texts[at - 1]) >= 28 && Number(text) === 1)));

/** The raw texts of a read, searched for secrets that a page has split over them. */
class SplitSearch {
  readonly hidden = new Set<number>();
  /** How many of the first texts were searched to the end. */
  searched = 0;
  // Bounds the work a page can ask for: what is not searched any more is hidden.
  private left = 16_000_000;
  private readonly texts: ReadonlyArray<ObservedElement>;
  private readonly raw: ReadonlyArray<string>;
  /** The texts with the space a read shows. */
  private readonly values: ReadonlyArray<string>;
  private readonly masking: ObservationMasking;

  constructor(texts: ReadonlyArray<ObservedElement>, masking: ObservationMasking) {
    this.texts = texts;
    this.raw = texts.map((el) => bothEnds(el.text ?? el.name ?? ""));
    this.values = texts.map((el, at) => (isCode(el) ? (this.raw[at] ?? "") : oneSpaced(this.raw[at] ?? "")));
    this.masking = masking;
    this.run();
  }

  readonly spent = (): boolean => this.left <= 0;
  private readonly mask = (text: string): string => this.masking.redactText(this.masking.maskDynamic(text));

  private isEdge(next: number): boolean {
    const [a, b] = [this.texts[next - 1], this.texts[next]];
    return a?.frameId !== b?.frameId || a?.flow?.block !== b?.flow?.block;
  }

  private inLine(next: number): string {
    const [a, b] = [this.texts[next - 1], this.texts[next]];
    return !this.values[next - 1]?.endsWith(" ") && (b?.flow?.gap !== undefined || a?.text === undefined || b?.text === undefined) ? " " : "";
  }

  /** An edge of a line or box, which can stand for a space in a secret or for nothing. */
  private readonly isOpen = (next: number): boolean => this.isEdge(next) || this.texts[next]?.flow?.gap === 2;
  private readonly tight = (next: number): string => (this.isOpen(next) ? "" : this.inLine(next));
  private readonly shown = (edge: string) => (next: number): string => (this.isEdge(next) ? edge : this.inLine(next));

  /** Whether a secret can go on from one text to another: in the same line, box, table cell or code block. */
  private goesOn(from: number, to: number): boolean {
    const [a, b] = [this.texts[from], this.texts[to]];
    const shares = (part: "block" | "pre" | "box" | "row") => a?.flow?.[part] !== undefined && a.flow[part] === b?.flow?.[part];
    return a?.frameId === b?.frameId && (shares("block") || shares("pre") || shares("box") || (shares("row") && a?.flow?.col === b?.flow?.col));
  }

  private partOf(from: number, to: number, between: Between): string[] {
    if (between === undefined) return this.raw.slice(from, to);
    const all = typeof between === "string";
    // Space at the start or end of a line shows nowhere, and without space between the texts none may be left.
    return this.values.slice(from, to).map((value, at) => {
      const start = all || this.isEdge(from + at) || (at > 0 && this.values[from + at - 1]?.endsWith(" ")), end = all || this.isEdge(from + at + 1);
      return start && end ? value.trim() : start ? value.trimStart() : end ? value.trimEnd() : value;
    });
  }

  /** Hides what the texts hold together. Returns whether something that starts before a text goes on to the last one. */
  private search(from: number, to: number, ways: ReadonlyArray<Between>, before = to): boolean {
    if (to - from < 2) return false;
    const searched = new Set<string>(); let goesOn = false;
    for (const between of ways) {
      const part = this.partOf(from, to, between);
      const gap = (next: number): string => (typeof between === "function" ? between(from + next) : (between ?? ""));
      const join = (values: ReadonlyArray<string>): string => values.map((value, at) => (at === 0 ? "" : gap(at)) + value).join("");
      const joined = join(part);
      if (searched.has(joined)) continue;
      searched.add(joined);
      this.left -= joined.length + 20;
      if (this.spent()) return false;
      const { hits, last } = joinedHits(part, gap, this.mask, this.masking.replacement, 1_000);
      if (hits.length === 0) continue;
      this.left -= joined.length * 2;
      goesOn ||= (hits.at(-1) ?? 0) >= part.findLastIndex((value) => value.trim() !== "") && from + last < before;
      // What the texts hold each on its own is masked in place, and their other words stay.
      const alone = [...part];
      for (const at of hits) alone[at] = this.mask(part[at] ?? "");
      if (join(alone) === this.mask(joined) || countsUp(hits.map((at) => part[at] ?? ""))) continue;
      for (const at of hits) this.hidden.add(from + at);
    }
    return goesOn;
  }

  /** Searches from the start of a line, a header or, in the middle of a word, a text. The first one of a line or box goes to
   * its end. The others go on while a secret that starts early in them does, or a token or an address. */
  private searchFrom(at: number, isFirst: boolean, inWord: boolean): void {
    const { texts, values } = this, isLine = this.isOpen(at);
    let reach = isFirst ? MAX_SEARCHED : isLine ? FIRST_REACH : FIRST_REACH / 2;
    let to = at, first = 0, size = 0, tail = "";
    const places: number[] = [];
    for (;;) {
      const before = to;
      for (; to < texts.length && this.goesOn(at, to) && (to <= Math.max(before, at + 1) || size < reach || ((TOKEN.test(tail) || (isLine && places.length === 0)) && size < MAX_SEARCHED)); to++) {
        if (to > at && this.isOpen(to) && places.push(to) === 1) reach = Math.max(reach, size + FIRST_REACH);
        size += values[to]?.length ?? 0;
        // A page can break the start of a token too. An address shows its password only with what follows it.
        const seen = tail + (values[to] ?? "").trim();
        // Where another address starts, the one before has none.
        const from = seen.search(OPEN_ADDRESS), isAddress = from === 0 || (from > 0 && tail !== "://");
        tail = isAddress ? "://" : (TOKEN.exec(seen.split(NO_TOKEN).at(-1) ?? "")?.[0] ?? seen.slice(-4));
      }
      const isNamed = (place: number): boolean => /\bbasic\s*$/i.test(values[place - 1] ?? "") && [place, place + 1].every((next) => NAME.test(values[next] ?? "Name"));
      const single = places.slice(0, MAX_PLACES).filter((place) => !isNamed(place)).map((place) => (next: number) => (next === place ? " " : this.tight(next)));
      // Where a line starts, the search of the whole box finds what stands after space.
      const apart = isFirst || !isLine ? [this.shown(" "), this.shown("\n")] : [];
      const goesOn = this.search(at, to, [undefined, ...(inWord ? [] : ["" as const, " " as const]), this.shown(""), ...apart, this.tight, ...single], (first ||= to));
      if (!goesOn || to === before || to >= texts.length || this.spent()) return;
      reach = size + Math.max(reach, FIRST_REACH);
    }
  }

  private run(): void {
    const { texts, values } = this;
    for (let at = 0; at < texts.length && !this.spent(); at++) {
      const isFirst = at === 0 || !this.goesOn(at - 1, at);
      const inWord = !isFirst && ENDS_IN_WORD.test((values[at - 1] ?? "").slice(-20)) && STARTS_IN_WORD.test(values[at] ?? "");
      const ahead = values.slice(at, at + 13).map((value) => value.slice(0, 40).trim()).join("");
      if (isFirst || this.isOpen(at) || inWord || HEADER.test(ahead)) this.searchFrom(at, isFirst, inWord && !this.isOpen(at));
      for (let from = at - 1, size = 0, digits = false; inWord && from >= 0 && size < MAX_CLOSED_SECRET && this.goesOn(from, at); from--) {
        size += values[from]?.length ?? 0;
        digits ||= /\d/.test(values[from] ?? "");
        if (digits && size >= MIN_CLOSED_SECRET) this.search(from, at, ["", this.shown(""), this.tight]);
      }
      if (!this.spent()) this.searched = at + 1;
    }
  }
}

/** A read puts the pieces of a line next to each other again, which a page may have split a secret into. So the raw texts
 * are searched as shown and with other space between them, from each line on, and from and to each place where a text goes
 * on in the middle of a word: rules find a secret only where one starts, and some only where it ends. */
function hideSplitSecrets<T extends ObservedElement>(elements: ReadonlyArray<T>, masking: ObservationMasking): { readonly elements: ReadonlyArray<T>; readonly spent: boolean } {
  const texts = elements.filter((el) => el.flow !== undefined && (el.text ?? el.name) !== undefined && el.omitted === undefined);
  const search = new SplitSearch(texts, masking);
  const gone = new Set(texts.filter((_, at) => at >= search.searched || search.hidden.has(at)));
  // Space that no read shows can keep a rule from matching, so it goes before the texts are masked one by one.
  const shown = (el: T): string => (gone.has(el) ? masking.replacement : isCode(el) ? (el.text ?? el.name ?? "") : oneSpaced(masking.redactText(masking.maskDynamic(el.text ?? el.name ?? ""))));
  const words = new Map(texts.map((el) => [el, el.text === undefined ? { name: shown(el) } : { text: shown(el) }]));
  return { elements: elements.map((el) => ({ ...el, ...words.get(el) })), spent: search.spent() };
}

/** The main part of a page that has one with words, and otherwise everything but its navigation and footer. */
function regionsToKeep(elements: ReadonlyArray<ObservedElement>): (el: ObservedElement) => boolean {
  const speaks = (el: ObservedElement) => /[\p{L}\p{N}]/u.test(el.text ?? el.name ?? "");
  const isIn = (el: ObservedElement, ...regions: ReadonlyArray<string | undefined>) => el.flow === undefined || regions.includes(el.flow.region);
  if (elements.some((el) => el.flow?.region === "main" && speaks(el))) return (el) => isIn(el, "main", "live");
  return elements.some((el) => el.flow && el.flow.region !== "side" && speaks(el)) ? (el) => isIn(el, "live", undefined) : () => true;
}

/** A node of the page's own document and everything below it, whether an observation shows it or not. */
export function nodesUnder(snapshot: DomSnapshot, rootBackendNodeId: number | null): ReadonlySet<number> {
  const nodes = snapshot.documents[0]?.nodes;
  const inside = new Set<number>();
  const ids = new Set<number>();
  if (rootBackendNodeId === null) return ids;
  // A snapshot lists a node before its children.
  nodes?.backendNodeId?.forEach((id, node) => {
    if (id !== rootBackendNodeId && !inside.has(nodes.parentIndex?.[node] ?? -1)) return;
    inside.add(node);
    ids.add(id);
  });
  return ids;
}

const isInteractive = (el: ObservedElement): boolean =>
  el.omitted === "sensitive" ||
  INTERACTIVE_ROLES.has(el.role) ||
  el.field !== undefined ||
  el.href !== undefined ||
  (el.states?.some((state) => state === "pointer" || state === "focused") ?? false);

export function maskThenFilter(draft: ObservationDraft, masking: ObservationMasking, limits: ObservationLimits, filter: ObservationFilter): Observation {
  const keyOf = (el: ObservedElement) => el.frameId + ":" + el.backendNodeId;
  const edge = new Set(draft.elements.filter((el) => el.edge).map(keyOf));
  const whole = filter.read ? hideSplitSecrets(draft.elements, masking) : { elements: draft.elements, spent: false };
  // One text can be a whole page, as a log is.
  const runs = filter.read ? { maxRunChars: MAX_SEARCHED } : {};
  const { url, title, dialog, recentAlerts, frames, elements, truncated: isCut } = finalizeObservation({ ...draft, elements: whole.elements }, masking, { ...EVERYTHING, ...runs });
  const top = draft.frames[0]?.frameId;
  const inPart = filter.read && !filter.scope ? regionsToKeep(elements) : () => true;
  const isKept = (el: ObservedElement): boolean =>
    inPart(el) &&
    !edge.has(keyOf(el)) &&
    (!filter.scope || (el.frameId === top && filter.scope.has(el.backendNodeId))) &&
    (filter.interactiveOnly !== true || isInteractive(el)) &&
    (filter.fullPage !== false || !el.states?.includes("offscreen"));
  // What stood around a text that goes must not be read as one word.
  const kept = elements.flatMap((el, at): ReadonlyArray<ObservedElement> => {
    if (!isKept(el)) return [];
    const before = elements[at - 1];
    return [filter.read && el.text !== undefined && before && !isKept(before) ? { ...el, text: " " + el.text } : el];
  });
  // What the page showed between two halves of a secret can be gone now.
  const together = filter.read && kept.length < elements.length ? hideSplitSecrets(kept, masking) : { elements: kept, spent: false };
  const own = filter.read ? { ...limits, ...runs, maxElements: limits.maxElements < DEFAULT_OBSERVATION_LIMITS.maxElements ? limits.maxElements : MAX_DRAFT_ELEMENTS } : limits;
  const out = finalizeObservation({ ...draft, url, title, ...(dialog ? { dialog } : {}), ...(recentAlerts ? { recentAlerts } : {}), frames, elements: together.elements, omittedCap: (draft.omittedCap ?? 0) + edge.size }, masking, own);
  // Its own limit cuts a text the same way in every read, the shared budget does not.
  const alone = (text: string | undefined, max: number) => (text !== undefined && text.length > max ? text.slice(0, max) + TRUNCATION_MARKER : text);
  const cut = out.elements.findIndex((el, at) => {
    const uncut = together.elements[at];
    return el.backendNodeId !== uncut?.backendNodeId || el.name !== alone(uncut.name, limits.maxNameChars) || el.text !== alone(uncut.text, own.maxRunChars) ||
      el.href !== alone(uncut.href, limits.maxUrlChars) || JSON.stringify(el.field) !== JSON.stringify(uncut.field);
  });
  const isMain = filter.read && !filter.scope && kept.some((el) => el.flow?.region === "main");
  return { ...out, truncated: (filter.read === true && isCut) || out.truncated || whole.spent || together.spent, wholeElements: cut < 0 ? out.elements.length : cut, ...(isMain ? { part: "main" as const } : {}) };
}
