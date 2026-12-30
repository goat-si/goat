// Serialized into captureRedactionPage's isolated world (must be self-contained); notes post-read mutations for main to classify.
import type { CollectedField, CollectedText, PinchZoom } from "./captureRedactionTypes.ts";

export interface CaptureChangePage {
  readonly FIELDS: string;
  readonly OWNERS: string;
  readonly knownRoots: Set<ShadowRoot>;
  readonly shownElements: WeakSet<Element>;
  readonly shownOwners: WeakSet<Element>;
  readonly hiddenEmptyShown: WeakSet<Element>;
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
  readonly watchRoot: (root: ShadowRoot) => void;
}

export interface CaptureChanges {
  readonly note: (records: ReadonlyArray<MutationRecord>) => boolean;
  readonly noteRoot: (root: Node) => boolean;
  /** Sticky once true: stops judging mutations when anything is or was masked (copied passwords/codes evade text rules). */
  readonly hides: () => boolean;
  readonly setHides: () => void;
  readonly seeFields: (root: Document | ShadowRoot) => void;
  readonly begin: () => void;
  readonly early: (records: ReadonlyArray<MutationRecord>, reading: boolean) => ReadonlyArray<MutationRecord>;
  readonly couldTakeSecret: () => boolean;
  readonly holdsEarly: () => boolean;
  readonly settleEarly: () => ReadonlyArray<MutationRecord>;
  readonly dropEarly: () => ReadonlyArray<MutationRecord>;
  readonly earlyOut: () => Set<Element> | undefined;
  readonly frameScale: (owner: Element, box: { readonly width: number; readonly height: number }) => { readonly x: number; readonly y: number } | null;
  readonly checkSeenFields: (holdsValue: (el: Element) => boolean) => void;
  readonly readAgain: () => void;
  readonly changed: { readonly texts: CollectedText[]; readonly fields: CollectedField[] };
  readonly takenOut: Set<Element>;
  readonly valueIsNoted: (el: Element) => boolean;
  readonly onSelection: (event: Event) => void;
  readonly sharesOpaqueOrigin: () => boolean;
  readonly pinchZoom: () => { readonly pinch: PinchZoom } | undefined;
  readonly masksAnything: () => boolean;
}
export type CaptureChangeNotes = (page: CaptureChangePage) => CaptureChanges;

export const captureRedactionChanges: CaptureChangeNotes = function captureRedactionChanges(page) {
  const { knownRoots, shownElements, maskedElements, isField, isContentEditableEl, blockContainerOf } = page;
  const MAX_CHANGED_CHARS = 256 * 1024;
  const changed = { texts: [] as CollectedText[], fields: [] as CollectedField[] };
  const seen = new Set<string>(), takenOut = new Set<Element>();
  const filled = new Set<Element>();
  const noted = new Set<Node>();
  const described = new Map<Element, string>();
  let used = 0, group = 0, judged = true, hidden = false;
  const MAX_EARLY = 20_000, MAX_TAKEN_OUT = 2_048, MAX_LOOKED_AT = 20_000;
  let held: MutationRecord[] = [], kept: MutationRecord[] | null = null, keptTexts = 0, deciding = true;
  let repeated = false, reading = false;
  const keptOut = new Set<Element>();
  const elsewhere = new Map<Element, { filled: boolean; readonly called: string }>();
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
  const noteLabel = (label: Element): void => {
    for (const field of [(label as HTMLLabelElement).control, ...label.querySelectorAll(page.FIELDS)])
      if (field && (isField(field) || isContentEditableEl(field))) {
        if (deciding && !holdsNoText(field) && !drawsNothing(field)) judged = false;
        noteField(field);
      }
  };
  const noteRuns = (scope: Node, only: Node | null): void => {
    let run: Run = [], runBlock: Node | null = null, seenRun: Run = [], seenBlock: Node | null = null;
    page.eachTextWithSep(scope, (text, leadingSep, block) => {
      const parent = parentAcross(text), seenText = parent?.checkVisibility() !== false;
      if (block !== runBlock) { noteRun(run); run = []; runBlock = block; }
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
    const root = node.getRootNode(), inside = block.getRootNode() === root, scope = inside ? block : root;
    if (blocks.has(scope)) return;
    blocks.add(scope);
    noted.add(scope);
    noteRuns(scope, inside ? block : null);
  };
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
  // Reject cross-frame elements whose instanceof checks differ from this realm.
  const isOwn = (node: Node): boolean => node.nodeType !== Node.ELEMENT_NODE || node instanceof Element;
  const noteTakenOut = (removed: Element): void => {
    const trees: Array<Element | ShadowRoot> = [removed];
    for (const tree of trees)
      for (const el of elementsIn(tree)) {
        if (el.tagName.includes("-") || el.matches(CAN_HOST)) takenOut.add(el);
        for (const root of knownRoots) if (root.host === el) trees.push(root);
      }
  };
  const noteAdded = (added: Element): boolean => {
    const trees: Array<Element | ShadowRoot> = [added];
    for (const tree of trees) {
      if (holdsFieldOrOwner(tree)) return false;
      for (const el of elementsIn(tree)) {
        if (!isOwn(el)) return false;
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
    if (!restyled) noteRun([{ text: element.getAttribute(name) ?? "" }]);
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
  const noteChange = (record: MutationRecord, blocks: Set<Node>): boolean => {
    const target = record.target;
    if (!(target instanceof Element || target instanceof CharacterData || target instanceof ShadowRoot)) return false;
    if (record.type === "attributes") return noteAttribute(target as Element, record.attributeName ?? "", blocks);
    for (const removed of record.removedNodes) if (removed instanceof Element) noteTakenOut(removed);
    if (![...record.removedNodes, ...record.addedNodes].every((node) => isOwn(node) && !holdsFieldOrOwner(node))) return false;
    if (!target.isConnected) return false;
    for (const added of record.addedNodes)
      if (added instanceof Element && added.isConnected && !page.isSkippedElement(added) && !noteAdded(added)) return false;
    return noteTextAround(target, blocks);
  };
  // Named form controls shadow DOM methods on HTMLFormElement; fail closed if detected.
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
  const lookForDots = (): void => {
    try { disguised ||= [document, ...knownRoots].some((root) => (root === document || (root as ShadowRoot).host.isConnected) && drawnAsDots(root)); } catch { disguised = true; }
  };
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
  const mayHaveDrawnDots = (records: ReadonlyArray<MutationRecord>, matter: ReadonlyArray<MutationRecord>): boolean => {
    if (matter.every((record) => record.type === "attributes")) return false;
    if (records.some((record) => record.attributeName === "style" && /text-security|\\/i.test(record.oldValue ?? ""))) return true;
    const drawn = sheetsDrawDots();
    return drawn === "yes" || (drawn === "maybe" && records.some((record) => record.type === "attributes" && record.attributeName !== "style"));
  };
  const couldTakeSecret = (): boolean => page.allFields().some((el) => page.hiddenEmptyShown.has(el) || page.shownWhileEmpty.has(el) || (!shownElements.has(el) && !holdsNoText(el)));
  const seeFields = (root: Document | ShadowRoot): void => {
    for (const el of root.querySelectorAll(page.FIELDS)) if (!drawsNothing(el) && !holdsNoText(el) && page.valueOf(el) !== "") filled.add(el);
  };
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
  // Detects fields set-copied-cleared in one turn via HTML dirty-value flag in an inert document copy.
  const empties = new Map<Element, boolean>();
  const blank = typeof DOMParser === "function" ? new DOMParser().parseFromString("", "text/html") : undefined;
  const hadValueSet = (el: Element): boolean => {
    if (!blank) return false;
    const copy = blank.importNode(el, false) as HTMLInputElement;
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
      try { for (const el of page.allFields()) if (!drawsNothing(el) && !holdsNoText(el) && page.valueOf(el) !== "") filled.add(el); } catch { return giveUp(); }
      if (reading) lookElsewhere(false);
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
