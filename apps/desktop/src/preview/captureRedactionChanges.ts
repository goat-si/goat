// The part of a screenshot's in-page helper (captureRedactionPage.ts) that notes what a page changed after it was read
// (#7091). The helper runs from its own source text in the page, so this is passed to it as source too and uses nothing
// but its argument. It decides nothing about secrets: main judges the notes with the rules of the first pass
// (captureRedactionDecide.ts changesAreHarmless). A note is taken in the mutation callback, before the change is painted.
import type { CollectedField, CollectedText } from "./captureRedactionTypes.ts";

/** What the notes need from the helper. */
export interface CaptureChangePage {
  readonly FIELDS: string;
  readonly OWNERS: string;
  readonly roots: ReadonlySet<Document | ShadowRoot>;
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
  readonly describeField: (element: Element, index: number) => CollectedField;
}

export interface CaptureChanges {
  /** Notes what the records changed. False when one of them cannot be judged. decided: which fields are shown is known. */
  readonly note: (records: ReadonlyArray<MutationRecord>, decided: boolean) => boolean;
  /** Notes the text of a shadow root found after the page was read. */
  readonly noteRoot: (root: Node) => void;
  /** Every text run and shown field that changed, all of them since the page was read. A thaw keeps them. */
  readonly changed: { readonly texts: CollectedText[]; readonly fields: CollectedField[] };
  /** Elements taken out since the last call that may have shown a shadow root: main looks into them. */
  readonly takenOut: Set<Element>;
  /** A field that holds no text: a new value shows nothing that could be a secret. */
  readonly holdsNoText: (el: Element) => boolean;
  /** Whether anything in this frame is masked, rendered or not: only then does it matter that the page moved. */
  readonly masksAnything: () => boolean;
}
export type CaptureChangeNotes = (page: CaptureChangePage) => CaptureChanges;

export const captureRedactionChanges: CaptureChangeNotes = function captureRedactionChanges(page) {
  const { roots, shownElements, maskedElements, isField, isContentEditableEl, blockContainerOf } = page;
  const MAX_CHANGED_CHARS = 256 * 1024;
  const changed = { texts: [] as CollectedText[], fields: [] as CollectedField[] };
  const seen = new Set<string>(), takenOut = new Set<Element>();
  /** Blocks whose text changed: a style or class write may join their runs with others. */
  const noted = new Set<Node>();
  let used = 0, group = 0, judged = true, decided = false;
  type Run = Array<Omit<CollectedText, "index" | "groupId">>;

  const parentAcross = (node: Node): Element | null =>
    node.parentElement ?? (node.parentNode instanceof ShadowRoot ? node.parentNode.host : null);
  const holdsNoText = (el: Element): boolean =>
    el instanceof HTMLInputElement && ["range", "radio", "checkbox", "color"].includes(el.type);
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
  const noteField = (element: Element): void => {
    if (!decided) { judged = false; return; }
    if (!shownElements.has(element)) return;
    const field = page.describeField(element, changed.fields.length);
    if (noteOnce(JSON.stringify({ ...field, index: 0 }))) changed.fields.push(field);
  };
  /** A label describes the fields it belongs to. */
  const noteLabel = (label: Element): void => {
    for (const field of [(label as HTMLLabelElement).control, ...label.querySelectorAll(page.FIELDS)]) if (field) noteField(field);
  };
  /** Notes the inline runs under a node, or only those of one block. */
  const noteRuns = (scope: Node, only: Node | null): void => {
    let run: Run = [], runBlock: Node | null = null;
    page.eachTextWithSep(scope, (text, leadingSep, block) => {
      if (block !== runBlock) { noteRun(run); run = []; runBlock = block; }
      if (only !== null && block !== only) return;
      run.push({ text: text.nodeValue ?? "", ...(leadingSep ? { leadingSep } : {}), ...(page.hasTextSecurityMask(parentAcross(text)) ? { maskedByCss: true } : {}) });
    });
    noteRun(run);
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
    node instanceof Element && (node.matches(FIELDS_OR_OWNERS) || node.querySelector(FIELDS_OR_OWNERS) !== null);
  const elementsIn = (node: Element | ShadowRoot): Element[] => [...(node instanceof Element ? [node] : []), ...node.querySelectorAll("*")];
  /** Each element that can have a shadow root, one by one: the page may take them apart before main looks. */
  const noteTakenOut = (removed: Element): void => {
    const trees: Array<Element | ShadowRoot> = [removed];
    for (const tree of trees)
      for (const el of elementsIn(tree)) {
        if (el.tagName.includes("-") || el.matches(CAN_HOST)) takenOut.add(el);
        for (const root of roots) if (root instanceof ShadowRoot && root.host === el) trees.push(root);
      }
  };
  const noteAttribute = (element: Element, name: string, blocks: Set<Node>): boolean => {
    if (name === "contenteditable") return false;
    if (["placeholder", "title", "aria-label"].includes(name)) noteRun([{ text: element.getAttribute(name) ?? "" }]);
    if (name === "style" || name === "class") {
      if ([...noted].some((block) => block.contains(element) || element.contains(block))) {
        noteRuns(element, null);
        noteBlockOf(element, blocks);
      }
    } else if (isContentEditableEl(element) || (decided && isField(element) && !shownElements.has(element))) return false;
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
    if ([...record.removedNodes, ...record.addedNodes].some(holdsFieldOrOwner)) return false;
    if (!target.isConnected) return true;
    for (const added of record.addedNodes) {
      if (!(added instanceof Element) || !added.isConnected || page.isSkippedElement(added)) continue;
      for (const el of elementsIn(added)) if (el.tagName === "LABEL") noteLabel(el);
      noteRuns(added, null);
    }
    return noteTextAround(target, blocks);
  };
  return {
    changed, takenOut, holdsNoText,
    note: (records, fieldsDecided) => {
      const blocks = new Set<Node>();
      judged = true;
      decided = fieldsDecided;
      for (const record of records)
        if (!page.isNodeInsideSkipped(record.target) && !noteChange(record, blocks)) judged = false;
      return judged;
    },
    noteRoot: (root) => { noteRuns(root, null); },
    masksAnything: () =>
      page.maskAllText() || page.maskedTextNodes.size > 0 || maskedElements.size > 0 ||
      page.allFields().some((el) => !shownElements.has(el) || page.hiddenEmptyShown.has(el)) || page.all(page.OWNERS).some((el) => !page.shownOwners.has(el)),
  };
};
