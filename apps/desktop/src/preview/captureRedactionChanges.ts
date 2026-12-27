// The part of a screenshot's in-page helper (captureRedactionPage.ts) that notes what a page changed after it was read
// (#7091). The helper runs from its own source text in the page, so this is passed to it as source too and uses nothing
// but its argument. It decides nothing about secrets: main judges the notes with the rules of the first pass
// (captureRedactionDecide.ts changesAreHarmless). A note is taken in the mutation callback, before the change is painted.
import type { CollectedField, CollectedText, PinchZoom } from "./captureRedactionTypes.ts";

/** What the notes need from the helper. */
export interface CaptureChangePage {
  readonly FIELDS: string;
  readonly OWNERS: string;
  /** Every shadow root found so far, also those whose host is out of the page. */
  readonly knownRoots: Set<ShadowRoot>;
  readonly shownElements: WeakSet<Element>;
  readonly shownOwners: WeakSet<Element>;
  readonly hiddenEmptyShown: WeakSet<Element>;
  /** Fields main shows only because they are empty (FrameDecision.whileEmpty). */
  readonly shownWhileEmpty: WeakSet<Element>;
  readonly maskedTextNodes: ReadonlySet<Text>;
  readonly maskedElements: ReadonlySet<Element>;
  readonly maskAllText: () => boolean;
  readonly all: (selector: string) => Element[];
  readonly allFields: () => Element[];
  readonly isField: (node: unknown) => boolean;
  readonly isContentEditableEl: (el: Element) => boolean;
  readonly isSkippedElement: (el: Element) => boolean;
  readonly isNodeInsideSkipped: (node: Node | null) => boolean;
  readonly hasTextSecurityMask: (el: Element | null) => boolean;
  readonly blockContainerOf: (node: Node) => Node | null;
  readonly eachTextWithSep: (root: Node, visit: (text: Text, leadingSep: string, block: Node | null) => boolean | void) => void;
  readonly valueOf: (element: Element) => string;
  readonly describeField: (element: Element, index: number) => CollectedField;
  /** Reads a shadow root from now on. */
  readonly watchRoot: (root: ShadowRoot) => void;
}

export interface CaptureChanges {
  /** Notes what the records changed. False when one of them cannot be judged. */
  readonly note: (records: ReadonlyArray<MutationRecord>) => boolean;
  /** Notes the text of a shadow root found after the page was read. False when it is too much to judge. */
  readonly noteRoot: (root: Node) => boolean;
  /**
   * Whether the page hides something it could show as plain text, or did so at any time since the helper was installed:
   * masked text, a masked field that may hold a value, or a change that could not be judged. Then nothing is judged any
   * more and every change is treated as it was before there were notes. No rule finds a password or a short code that was
   * copied. Lasts once it is true.
   */
  readonly hides: () => boolean;
  readonly setHides: () => void;
  /** Remembers the fields under a root that hold a value when the helper first sees them. */
  readonly seeFields: (root: Document | ShadowRoot) => void;
  /** Reads the open shadow roots under the document from now on and looks into the page's other frames. */
  readonly begin: () => void;
  /**
   * Takes changes from before main's decision and answers the ones to mask now. The others are held back: they count as
   * harmless only if nothing was hidden up to the decision, here (settleEarly) or in another frame (dropEarly).
   * reading: main has not asked for the page yet, so a frame or a closed shadow root may not have been read.
   */
  readonly early: (records: ReadonlyArray<MutationRecord>, reading: boolean) => ReadonlyArray<MutationRecord>;
  /**
   * Whether a field that is not drawn holds a secret, such as a form token, or a field is empty and could take one. A
   * value can be set, copied and cleared in one step, which leaves no trace: changes from before the decision are not harmless then.
   */
  readonly couldTakeSecret: () => boolean;
  /** Whether changes are held back. A closed shadow root found after them may have hidden what they show. */
  readonly holdsEarly: () => boolean;
  /** Main has decided about this frame: answers the held changes when they must be masked after all, else notes their text. */
  readonly settleEarly: () => ReadonlyArray<MutationRecord>;
  /** Main found something hidden elsewhere: hides, and answers the held changes to mask. */
  readonly dropEarly: () => ReadonlyArray<MutationRecord>;
  /** The elements taken out before the decision, while its changes are held as harmless; else undefined. */
  readonly earlyOut: () => Set<Element> | undefined;
  /** CSS pixels of this page per CSS pixel inside an iframe. Null when the iframe may be turned, skewed or in 3D. */
  readonly frameScale: (owner: Element, box: { readonly width: number; readonly height: number }) => { readonly x: number; readonly y: number } | null;
  /** Main has decided: a field that held a value and is not shown with one now was hidden or emptied since. */
  readonly checkSeenFields: (holdsValue: (el: Element) => boolean) => void;
  /**
   * Reads the noted blocks and the shown fields again. A stylesheet, an attribute nothing watches or a state such as a
   * checkbox can join their text or make it hidden, and a label can start to describe a field.
   */
  readonly readAgain: () => void;
  /** Every text run and shown field that changed since the helper was installed. A thaw keeps them. */
  readonly changed: { readonly texts: CollectedText[]; readonly fields: CollectedField[] };
  /** Elements taken out since the last call that may have shown a shadow root: main looks into them. */
  readonly takenOut: Set<Element>;
  /** A field whose new value needs no second look: it holds no text, or it is an attribute, which was noted. */
  readonly valueIsNoted: (el: Element) => boolean;
  /** A field's selection moved, as it does when a script sets a value. */
  readonly onSelection: (event: Event) => void;
  readonly sharesOpaqueOrigin: () => boolean;
  /** Where the visual viewport is, while the page is pinch zoomed. */
  readonly pinchZoom: () => { readonly pinch: PinchZoom } | undefined;
  /** Whether anything in this frame is masked, rendered or not: only then does it matter that the page moved. */
  readonly masksAnything: () => boolean;
}
export type CaptureChangeNotes = (page: CaptureChangePage) => CaptureChanges;

export const captureRedactionChanges: CaptureChangeNotes = function captureRedactionChanges(page) {
  const { knownRoots, shownElements, maskedElements, isField, isContentEditableEl, blockContainerOf } = page;
  const MAX_CHANGED_CHARS = 256 * 1024;
  const changed = { texts: [] as CollectedText[], fields: [] as CollectedField[] };
  const seen = new Set<string>(), takenOut = new Set<Element>();
  /** Fields that held a value when the helper first saw them. */
  const filled = new Set<Element>();
  /** Blocks whose text changed: a style or class write may join their runs with others. */
  const noted = new Set<Node>();
  /** How each field was described when main decided. */
  const described = new Map<Element, string>();
  let used = 0, group = 0, judged = true, hidden = false;
  const MAX_EARLY = 20_000, MAX_TAKEN_OUT = 2_048, MAX_LOOKED_AT = 20_000;
  /** Changes from before the decision: held until main decides, then kept while they count as harmless. */
  let held: MutationRecord[] = [], kept: MutationRecord[] | null = null, keptTexts = 0, deciding = true;
  /** A change since the decision showed a text that is only noted with the kept ones. */
  let repeated = false, reading = false;
  const keptOut = new Set<Element>();
  /** Fields of other frames, whether they held a value, and what they were called: their own helper may come too late. */
  const elsewhere = new Map<Element, { filled: boolean; readonly called: string }>();
  /** Text was drawn as dots, or a frame could not be looked into, when the helper was installed or since. */
  let disguised = false, unread = false;
  type Run = Array<Omit<CollectedText, "index" | "groupId">>;

  const parentAcross = (node: Node): Element | null =>
    node.parentElement ?? (node.parentNode instanceof ShadowRoot ? node.parentNode.host : null);
  const valueIsNoted = (el: Element): boolean =>
    el instanceof HTMLInputElement && ["range", "radio", "checkbox", "color", "submit", "button", "reset"].includes(el.type);
  const noteOnce = (key: string): boolean => {
    if (seen.has(key)) { if (kept !== null && !reading) repeated = true; return false; }
    used += key.length;
    if (used > MAX_CHANGED_CHARS) { judged = false; return false; }
    seen.add(key);
    return true;
  };
  const noteRun = (run: Run): void => {
    if (run.length === 0 || !noteOnce(JSON.stringify(run))) return;
    group += 1;
    for (const item of run) changed.texts.push({ ...item, index: changed.texts.length, groupId: group });
  };
  const describe = (element: Element): string => JSON.stringify(page.describeField(element, 0));
  const noteField = (element: Element): void => {
    if (!shownElements.has(element)) return;
    const field = page.describeField(element, changed.fields.length);
    if (noteOnce(JSON.stringify({ ...field, index: 0 }))) changed.fields.push(field);
  };
  /** A label describes the fields it belongs to. Its control may also be an output, a meter or a button: those are no fields. */
  const noteLabel = (label: Element): void => {
    for (const field of [(label as HTMLLabelElement).control, ...label.querySelectorAll(page.FIELDS)])
      if (field && (isField(field) || isContentEditableEl(field))) {
        // Before the decision the label may have said that the field is a secret one.
        if (deciding && !holdsNoText(field) && !drawsNothing(field)) judged = false;
        noteField(field);
      }
  };
  /** Notes the inline runs under a node, or only those of one block: with their hidden parts and as they are seen. */
  const noteRuns = (scope: Node, only: Node | null): void => {
    let run: Run = [], runBlock: Node | null = null, seenRun: Run = [], seenBlock: Node | null = null;
    page.eachTextWithSep(scope, (text, leadingSep, block) => {
      const parent = parentAcross(text), seenText = parent?.checkVisibility() !== false;
      if (block !== runBlock) { noteRun(run); run = []; runBlock = block; }
      // Hidden text between two others does not part them.
      if (seenText && block !== seenBlock) { noteRun(seenRun); seenRun = []; seenBlock = block; }
      if (only !== null && block !== only) return;
      const item = { text: text.nodeValue ?? "", ...(leadingSep ? { leadingSep } : {}), ...(page.hasTextSecurityMask(parent) ? { maskedByCss: true } : {}) };
      run.push(item);
      if (seenText) seenRun.push(item);
    });
    noteRun(run);
    noteRun(seenRun);
  };
  const noteBlockOf = (node: Node, blocks: Set<Node>): void => {
    const block = blockContainerOf(node) ?? node;
    // The block of text in a shadow root may be outside it: then the whole root is read.
    const root = node.getRootNode(), inside = block.getRootNode() === root, scope = inside ? block : root;
    if (blocks.has(scope)) return;
    blocks.add(scope);
    noted.add(scope);
    noteRuns(scope, inside ? block : null);
  };
  /** Notes the text around a changed node. False inside something masked or editable: that change is not judged. */
  const noteTextAround = (node: Node, blocks: Set<Node>): boolean => {
    if (page.maskAllText()) return false;
    for (let cur = node instanceof Element ? node : node instanceof ShadowRoot ? node.host : parentAcross(node); cur; cur = parentAcross(cur)) {
      if (maskedElements.has(cur) || isField(cur) || isContentEditableEl(cur)) return false;
      if (cur.tagName === "LABEL") noteLabel(cur);
    }
    noteBlockOf(node, blocks);
    return true;
  };
  const FIELDS_OR_OWNERS = page.FIELDS + ", " + page.OWNERS;
  const CAN_HOST = "article, aside, blockquote, body, div, footer, h1, h2, h3, h4, h5, h6, header, main, nav, p, section, span";
  const holdsFieldOrOwner = (node: Node): boolean =>
    (node instanceof Element && (node.matches(FIELDS_OR_OWNERS) || node.querySelector(FIELDS_OR_OWNERS) !== null)) ||
    (node instanceof ShadowRoot && node.querySelector(FIELDS_OR_OWNERS) !== null);
  const elementsIn = (node: Element | ShadowRoot): Element[] => [...(node instanceof Element ? [node] : []), ...node.querySelectorAll("*")];
  /** A node of this page's own kind. One that came from another frame is not: the checks here would pass it over. */
  const isOwn = (node: Node): boolean => node.nodeType !== Node.ELEMENT_NODE || node instanceof Element;
  /** Each element that can have a shadow root, one by one: the page may take them apart before main looks. */
  const noteTakenOut = (removed: Element): void => {
    const trees: Array<Element | ShadowRoot> = [removed];
    for (const tree of trees)
      for (const el of elementsIn(tree)) {
        if (el.tagName.includes("-") || el.matches(CAN_HOST)) takenOut.add(el);
        for (const root of knownRoots) if (root.host === el) trees.push(root);
      }
  };
  /** Notes an added subtree with its open shadow roots. */
  const noteAdded = (added: Element): boolean => {
    const trees: Array<Element | ShadowRoot> = [added];
    for (const tree of trees) {
      if (holdsFieldOrOwner(tree)) return false;
      for (const el of elementsIn(tree)) {
        if (!isOwn(el)) return false;
        // A root that was read may have changed while its host was out of the page.
        if ([...knownRoots].some((root) => root.host === el)) return false;
        if (el.tagName === "LABEL") noteLabel(el);
        if (el.shadowRoot) { page.watchRoot(el.shadowRoot); trees.push(el.shadowRoot); }
      }
      noted.add(tree);
      noteRuns(tree, null);
    }
    return true;
  };
  const noteAttribute = (element: Element, name: string, blocks: Set<Node>): boolean => {
    if (name === "contenteditable" || (name === "value" && empties.has(element))) return false;
    const restyled = name === "style" || name === "class";
    // A stylesheet can show an attribute.
    if (!restyled) noteRun([{ text: element.getAttribute(name) ?? "" }]);
    // An element that is not displayed is no part of its block: the text beside it is read from its parent.
    const beside = parentAcross(element) ?? element;
    if (name === "hidden" || name === "open" || name === "popover") noteBlockOf(beside, blocks);
    if (restyled) {
      if ([...noted].some((block) => block.contains(element) || element.contains(block))) {
        noteRuns(element, null);
        noteBlockOf(beside, blocks);
      }
    } else if (isContentEditableEl(element) || (isField(element) && !shownElements.has(element))) return false;
    if (isField(element) || isContentEditableEl(element)) noteField(element);
    return true;
  };
  /** One change of the page: false when it cannot be judged. A replaced document has lost the listeners too. */
  const noteChange = (record: MutationRecord, blocks: Set<Node>): boolean => {
    const target = record.target;
    if (!(target instanceof Element || target instanceof CharacterData || target instanceof ShadowRoot)) return false;
    if (record.type === "attributes") return noteAttribute(target as Element, record.attributeName ?? "", blocks);
    for (const removed of record.removedNodes) if (removed instanceof Element) noteTakenOut(removed);
    // A field or a frame needs masks, which only a new capture makes.
    if (![...record.removedNodes, ...record.addedNodes].every((node) => isOwn(node) && !holdsFieldOrOwner(node))) return false;
    // Text that changes out of the page is not seen now, but it may be put back.
    if (!target.isConnected) return false;
    for (const added of record.addedNodes)
      if (added instanceof Element && added.isConnected && !page.isSkippedElement(added) && !noteAdded(added)) return false;
    return noteTextAround(target, blocks);
  };
  /** A form's named inputs hide its DOM methods, for this code too: nothing read through such a form can be trusted. */
  const HIDEABLE = ["getRootNode", "contains", "matches", "closest", "querySelector", "querySelectorAll", "getAttribute", "checkVisibility", "parentElement", "parentNode", "isConnected", "tagName", "nodeType", "shadowRoot"];
  const formHidesMethods = (): boolean =>
    page.all("form").some((form) => HIDEABLE.some((name) => {
      const value = (form as unknown as Record<string, unknown>)[name];
      return value instanceof Element ? name !== "parentElement" && name !== "parentNode" || form.contains(value) : value instanceof NodeList;
    }));
  const holdsNoText = (el: Element): boolean =>
    el instanceof HTMLInputElement && ["range", "radio", "checkbox", "color"].includes(el.type);
  const drawsNothing = (el: Element): boolean => el instanceof HTMLInputElement && el.type === "hidden";
  const drawnAsDots = (root: Document | ShadowRoot): boolean => {
    const doc = root.ownerDocument ?? (root as Document), view = doc.defaultView;
    if (!view) return true;
    const walker = doc.createTreeWalker(root, NodeFilter.SHOW_TEXT);
    let looked = 0;
    for (let node = walker.nextNode(); node; node = walker.nextNode()) {
      if ((node.nodeValue ?? "").trim() === "") continue;
      const parent = node.parentElement ?? (node.parentNode as ShadowRoot | null)?.host;
      if ((looked += 1) > MAX_LOOKED_AT) return true;
      const security = parent ? view.getComputedStyle(parent).getPropertyValue("-webkit-text-security") : "none";
      if (security !== "" && security !== "none") return true;
    }
    return false;
  };
  /** Text may be drawn as dots only for a few frames: looked at again with every early change. */
  const lookForDots = (): void => {
    try { disguised ||= [document, ...knownRoots].some((root) => (root === document || (root as ShadowRoot).host.isConnected) && drawnAsDots(root)); } catch { disguised = true; }
  };
  /** Whether a stylesheet draws text as dots: "maybe" when one cannot be read. */
  const sheetsDrawDots = (): "no" | "maybe" | "yes" => {
    let answer: "no" | "maybe" = "no";
    const look = (sheet: CSSStyleSheet | null): boolean => {
      try {
        if (!sheet) throw new Error("not loaded");
        return [...sheet.cssRules].some((rule) => (rule instanceof CSSImportRule ? look(rule.styleSheet) : rule.cssText.includes("text-security")));
      } catch { answer = "maybe"; return false; }
    };
    const found = [document, ...knownRoots].some((root) => [...root.styleSheets, ...root.adoptedStyleSheets].some(look));
    return found ? "yes" : answer;
  };
  /** Text that was drawn as dots only within one step: its style is plain again when the change is noted. */
  const mayHaveDrawnDots = (records: ReadonlyArray<MutationRecord>, matter: ReadonlyArray<MutationRecord>): boolean => {
    if (matter.every((record) => record.type === "attributes")) return false;
    // As the page wrote it: in any case, or with escapes.
    if (records.some((record) => record.attributeName === "style" && /text-security|\\/i.test(record.oldValue ?? ""))) return true;
    const drawn = sheetsDrawDots();
    return drawn === "yes" || (drawn === "maybe" && records.some((record) => record.type === "attributes" && record.attributeName !== "style"));
  };
  const couldTakeSecret = (): boolean => page.allFields().some((el) => page.hiddenEmptyShown.has(el) || page.shownWhileEmpty.has(el) || (!shownElements.has(el) && !holdsNoText(el)));
  const seeFields = (root: Document | ShadowRoot): void => {
    for (const el of root.querySelectorAll(page.FIELDS)) if (!drawsNothing(el) && !holdsNoText(el) && page.valueOf(el) !== "") filled.add(el);
  };
  /** Elements of another frame are not instances of this frame's classes. */
  const holdsValueElsewhere = (el: Element): boolean =>
    !["range", "radio", "checkbox", "color"].includes((el as HTMLInputElement).type) &&
    String((el as HTMLInputElement).value ?? el.textContent ?? "") !== "";
  const calledElsewhere = (el: Element): string =>
    JSON.stringify([...["type", "autocomplete", "name", "id", "aria-label", "placeholder", "title"].map((name) => el.getAttribute(name)), ...[...((el as HTMLInputElement).labels ?? [])].map((label) => label.textContent)]);
  const seeElsewhere = (el: Element): void => {
    const known = elsewhere.get(el), filled = holdsValueElsewhere(el);
    if (!known) elsewhere.set(el, { filled, called: calledElsewhere(el) });
    else known.filled ||= filled;
  };
  const lookElsewhere = (first: boolean): void => {
    const lookIn = (view: Window): void => {
      // Throws for a page of another site.
      const doc = view.document;
      if (view !== window) {
        const trees: Array<Document | ShadowRoot> = [doc];
        for (const tree of trees) {
          for (const el of tree.querySelectorAll(page.FIELDS)) seeElsewhere(el);
          if (!first) continue;
          if (drawnAsDots(tree)) unread = true;
          for (const el of tree.querySelectorAll("*")) if (el.shadowRoot) trees.push(el.shadowRoot);
        }
      }
      for (let i = 0; i < view.frames.length; i += 1) { const child = view.frames[i]; if (child) lookIn(child); }
    };
    try { if (window.top) lookIn(window.top); else unread = true; } catch { unread = true; }
  };
  const forget = (): void => {
    changed.texts.length = 0; changed.fields.length = 0;
    seen.clear(); used = 0;
  };
  const note = (records: ReadonlyArray<MutationRecord>): boolean => {
    const blocks = new Set<Node>();
    judged = true;
    try {
      if (formHidesMethods()) return false;
      for (const record of records)
        if (!page.isNodeInsideSkipped(record.target) && !noteChange(record, blocks)) judged = false;
    } catch { return false; }
    return judged;
  };
  const readAgain = (): void => {
    reading = true;
    try {
      judged = true;
      const blocks = new Set<Node>();
      for (const block of [...noted]) if (block.isConnected) { noteRuns(block, null); noteBlockOf(block, blocks); }
      for (const [el, before] of described) if (shownElements.has(el) && describe(el) !== before) noteField(el);
      if (!judged) hidden = true;
    } catch { hidden = true; }
    reading = false;
  };
  /**
   * Fields main shows only because they are empty, such as the password of a closed dialog, and whether a value had been
   * set in each before. One can be set, copied to text and cleared within one step, which no mutation tells. It leaves
   * two traces: the field no longer follows its value attribute, and its selection moved.
   */
  const empties = new Map<Element, boolean>();
  /** Not from the document, whose own names a form in the page can hide. */
  const blank = typeof DOMParser === "function" ? new DOMParser().parseFromString("", "text/html") : undefined;
  /** Read from a copy in a document without scripts: the page sees nothing of it. */
  const hadValueSet = (el: Element): boolean => {
    if (!blank) return false;
    const copy = blank.importNode(el, false) as HTMLInputElement;
    // A number or date field would refuse the word.
    copy.setAttribute("type", "text");
    copy.defaultValue = "goat";
    return copy.value !== "goat";
  };
  const tookValue = (): boolean => {
    try { return [...empties].some(([el, before]) => !before && hadValueSet(el)); } catch { return true; }
  };
  const hides = (): boolean => (hidden ||= tookValue() ||
    page.maskAllText() || page.maskedTextNodes.size > 0 || maskedElements.size > 0 || page.allFields().some((el) => !shownElements.has(el) && !drawsNothing(el) && !holdsNoText(el)));
  const mattersEarly = (record: MutationRecord): boolean =>
    !page.isNodeInsideSkipped(record.target) &&
    (record.type !== "attributes" || (["style", "class"].includes(record.attributeName ?? "") ? false : isField(record.target) && !holdsNoText(record.target as Element)) || record.attributeName === "contenteditable");
  /** Hides for good: nothing is judged any more, so nothing noted is needed. Answers the held changes. */
  const giveUp = (): MutationRecord[] => {
    const records = held;
    held = []; hidden = true;
    forget(); noted.clear(); takenOut.clear();
    return records;
  };
  return {
    changed, takenOut, valueIsNoted, hides, note, readAgain, couldTakeSecret,
    setHides: () => { hidden = true; },
    seeFields: (root) => {
      seeFields(root);
      try { if (!disguised && drawnAsDots(root)) disguised = true; } catch { disguised = true; }
    },
    begin: () => {
      try {
        const trees: Array<Document | ShadowRoot> = [document];
        for (const tree of trees) for (const el of tree.querySelectorAll("*")) if (el.shadowRoot) { page.watchRoot(el.shadowRoot); trees.push(el.shadowRoot); }
      } catch { unread = true; }
      lookElsewhere(true);
    },
    early: (records, reading) => {
      if (hidden) return [...giveUp(), ...records];
      lookForDots();
      const matter = records.filter(mattersEarly);
      if (matter.length === 0) return [];
      for (const record of matter) held.push(record);
      // A field may hold a value only until the page's next step.
      try { for (const el of page.allFields()) if (!drawsNothing(el) && !holdsNoText(el) && page.valueOf(el) !== "") filled.add(el); } catch { return giveUp(); }
      if (reading) lookElsewhere(false);
      // An element that came and went in one step: how it was drawn is not known.
      if (matter.some(({ addedNodes }) => [...addedNodes].some((node) => node.nodeType === Node.ELEMENT_NODE && !node.isConnected))) return giveUp();
      try { if (mayHaveDrawnDots(records, matter)) return giveUp(); } catch { return giveUp(); }
      if (held.length > MAX_EARLY || disguised || (reading && unread)) return giveUp();
      const before = changed.texts.length;
      if (!note(matter) || changed.texts.slice(before).some((text) => text.maskedByCss === true)) return giveUp();
      return [];
    },
    holdsEarly: () => held.length > 0,
    settleEarly: () => {
      deciding = false;
      const gone = ([el, was]: readonly [Element, { readonly filled: boolean; readonly called: string }]): boolean =>
        !el.isConnected || !el.ownerDocument.defaultView || (was.filled && !holdsValueElsewhere(el)) || calledElsewhere(el) !== was.called;
      if (held.length === 0) { hides(); return []; }
      if (hides() || couldTakeSecret() || takenOut.size > MAX_TAKEN_OUT || [...elsewhere].some(gone)) return giveUp();
      // What was shown and is gone again is in no picture: only the text of now counts.
      forget();
      for (const block of [...noted]) if (!block.isConnected) noted.delete(block);
      readAgain();
      if (hidden) return giveUp();
      for (const el of takenOut) keptOut.add(el);
      takenOut.clear();
      kept = held; held = []; keptTexts = changed.texts.length;
      return [];
    },
    dropEarly: () => {
      const records = kept ?? [];
      kept = null; hidden = true;
      // The masks cover only the early changes. What a later one repeated stays noted, so the capture is refused.
      if (!repeated) changed.texts.splice(0, keptTexts);
      keptOut.clear();
      return records;
    },
    earlyOut: () => (kept === null ? undefined : keptOut),
    frameScale: (owner, box) => {
      try {
        // An iframe in the slot of a closed component is drawn by elements that cannot be reached from it.
        const drawnIn = (el: Element): Element | null => {
          const parent = el.parentElement;
          if (parent && !el.assignedSlot && [...knownRoots].some((root) => root.host === parent && root.mode === "closed")) throw new Error("closed");
          return el.assignedSlot ?? parentAcross(el);
        };
        for (let cur: Element | null = owner; cur; cur = drawnIn(cur)) {
          const style = getComputedStyle(cur);
          const set = (value: string | undefined): value is string => value !== undefined && value !== "" && value !== "none";
          if (set(style.rotate) || set(style.offsetPath)) return null;
          if (set(style.translate) && style.translate.split(" ").length > 2) return null;
          if (set(style.scale) && (style.scale.split(" ").length > 2 || style.scale.split(" ").some((part) => !(parseFloat(part) > 0)))) return null;
          if (!set(style.transform)) continue;
          const m = new DOMMatrix(style.transform);
          if (!m.is2D || Math.abs(m.b) > 1e-6 || Math.abs(m.c) > 1e-6 || !(m.a > 0) || !(m.d > 0)) return null;
        }
        const style = getComputedStyle(owner), px = (value: string) => parseFloat(value) || 0;
        const whole = style.boxSizing === "border-box";
        const width = px(style.width) + (whole ? 0 : px(style.borderLeftWidth) + px(style.paddingLeft) + px(style.paddingRight) + px(style.borderRightWidth));
        const height = px(style.height) + (whole ? 0 : px(style.borderTopWidth) + px(style.paddingTop) + px(style.paddingBottom) + px(style.borderBottomWidth));
        const { offsetWidth, offsetHeight } = owner as HTMLElement;
        if (!(width > 0) || !(height > 0) || Math.abs(width - offsetWidth) > 1 || Math.abs(height - offsetHeight) > 1) return null;
        const x = box.width / width, y = box.height / height;
        return x > 0 && y > 0 && Number.isFinite(x) && Number.isFinite(y) ? { x, y } : null;
      } catch { return null; }
    },
    checkSeenFields: (holdsValue) => {
      for (const el of filled) if (!el.isConnected || !holdsValue(el)) hidden = true;
      for (const el of page.allFields()) {
        described.set(el, describe(el));
        if (isField(el) && (page.hiddenEmptyShown.has(el) || page.shownWhileEmpty.has(el))) empties.set(el, hadValueSet(el));
      }
    },
    noteRoot: (root) => {
      judged = true;
      try { noted.add(root); noteRuns(root, null); } catch { return false; }
      return judged;
    },
    onSelection: (event) => {
      // For a field in a shadow root the browser names only the document.
      const unnamed = event.target === document && [...empties.keys()].some((el) => el.getRootNode() !== document);
      if (unnamed || event.composedPath().some((node) => empties.has(node as Element))) hidden = true;
    },
    // Equal serialized "null" origins alone cannot prove document access.
    sharesOpaqueOrigin: () => {
      if (globalThis.origin !== "null") return false;
      try { return !!globalThis.top?.document && !!globalThis.parent.document; } catch { return false; }
    },
    pinchZoom: () => {
      const view = typeof visualViewport === "undefined" ? null : visualViewport;
      if (!view || (Math.abs(view.scale - 1) < 1e-4 && view.offsetLeft === 0 && view.offsetTop === 0)) return undefined;
      return { pinch: { x: view.offsetLeft, y: view.offsetTop, scale: view.scale } };
    },
    masksAnything: () =>
      page.maskAllText() || page.maskedTextNodes.size > 0 || maskedElements.size > 0 ||
      page.allFields().some((el) => (!shownElements.has(el) || page.hiddenEmptyShown.has(el)) && !drawsNothing(el)) || page.all(page.OWNERS).some((el) => !page.shownOwners.has(el)),
  };
};
