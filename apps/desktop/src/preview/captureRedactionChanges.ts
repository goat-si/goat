// The part of a screenshot's in-page helper (captureRedactionPage.ts) that notes what a page changed after it was read
// (#7091). The helper runs from its own source text in the page, so this is passed to it as source too and uses nothing
// but its argument. It decides nothing about secrets: main judges the notes with the rules of the first pass
// (captureRedactionDecide.ts changesAreHarmless). A note is taken in the mutation callback, before the change is painted.
import type { CollectedField, CollectedText } from "./captureRedactionTypes.ts";

/** What the notes need from the helper. */
export interface CaptureChangePage {
  readonly FIELDS: string;
  readonly OWNERS: string;
  /** Every shadow root found so far, also those whose host is out of the page. */
  readonly knownRoots: Set<ShadowRoot>;
  readonly shownElements: WeakSet<Element>;
  readonly shownOwners: WeakSet<Element>;
  readonly hiddenEmptyShown: WeakSet<Element>;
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
  /** Main has decided: a field that held a value and is not shown with one now was hidden or emptied since. */
  readonly checkSeenFields: (holdsValue: (el: Element) => boolean) => void;
  /**
   * Reads the noted blocks and the shown fields again. A stylesheet, an attribute nothing watches or a state such as a
   * checkbox can join their text or make it hidden, and a label can start to describe a field.
   */
  readonly readAgain: () => void;
  /** Whether a change before main's decision may have shown or taken away something hidden. */
  readonly mattersEarly: (record: MutationRecord) => boolean;
  /** Every text run and shown field that changed since the helper was installed. A thaw keeps them. */
  readonly changed: { readonly texts: CollectedText[]; readonly fields: CollectedField[] };
  /** Elements taken out since the last call that may have shown a shadow root: main looks into them. */
  readonly takenOut: Set<Element>;
  /** A field whose new value needs no second look: it holds no text, or it is an attribute, which was noted. */
  readonly valueIsNoted: (el: Element) => boolean;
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
  type Run = Array<Omit<CollectedText, "index" | "groupId">>;

  const parentAcross = (node: Node): Element | null =>
    node.parentElement ?? (node.parentNode instanceof ShadowRoot ? node.parentNode.host : null);
  const valueIsNoted = (el: Element): boolean =>
    el instanceof HTMLInputElement && ["range", "radio", "checkbox", "color", "submit", "button", "reset"].includes(el.type);
  const noteOnce = (key: string): boolean => {
    if (seen.has(key)) return false;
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
      if (field && (isField(field) || isContentEditableEl(field))) noteField(field);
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
    if (name === "contenteditable") return false;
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
  return {
    changed, takenOut, valueIsNoted,
    hides: () => (hidden ||=
      page.maskAllText() || page.maskedTextNodes.size > 0 || maskedElements.size > 0 || page.allFields().some((el) => !shownElements.has(el) && !drawsNothing(el) && !holdsNoText(el))),
    setHides: () => { hidden = true; },
    seeFields: (root) => { for (const el of root.querySelectorAll(page.FIELDS)) if (!drawsNothing(el) && !holdsNoText(el) && page.valueOf(el) !== "") filled.add(el); },
    checkSeenFields: (holdsValue) => {
      for (const el of filled) if (!el.isConnected || !holdsValue(el)) hidden = true;
      for (const el of page.allFields()) described.set(el, describe(el));
    },
    readAgain: () => {
      try {
        judged = true;
        const blocks = new Set<Node>();
        for (const block of [...noted]) if (block.isConnected) { noteRuns(block, null); noteBlockOf(block, blocks); }
        for (const [el, before] of described) if (shownElements.has(el) && describe(el) !== before) noteField(el);
        if (!judged) hidden = true;
      } catch { hidden = true; }
    },
    mattersEarly: (record) =>
      !page.isNodeInsideSkipped(record.target) &&
      (record.type !== "attributes" || (["style", "class"].includes(record.attributeName ?? "") ? false : isField(record.target) && !holdsNoText(record.target as Element)) || record.attributeName === "contenteditable"),
    note: (records) => {
      const blocks = new Set<Node>();
      judged = true;
      try {
        if (formHidesMethods()) return false;
        for (const record of records)
          if (!page.isNodeInsideSkipped(record.target) && !noteChange(record, blocks)) judged = false;
      } catch { return false; }
      return judged;
    },
    noteRoot: (root) => {
      judged = true;
      try { noted.add(root); noteRuns(root, null); } catch { return false; }
      return judged;
    },
    masksAnything: () =>
      page.maskAllText() || page.maskedTextNodes.size > 0 || maskedElements.size > 0 ||
      page.allFields().some((el) => (!shownElements.has(el) || page.hiddenEmptyShown.has(el)) && !drawsNothing(el)) || page.all(page.OWNERS).some((el) => !page.shownOwners.has(el)),
  };
};
