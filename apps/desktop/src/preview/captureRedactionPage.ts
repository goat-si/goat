// GOAT 2 (new, lane P3-B plan 2a Revision A2 steps 2, 3, 5, 6 and 7): the part of capture-time redaction that runs
// inside one frame, in a CDP isolated world created by CaptureRedaction.ts. The page's own scripts never see it
// (isolated world), and it decides nothing about secrets: main reads what it collects, decides with
// @goat2/secret-redaction and tells it which fields to show and which elements to mask.
//
// The function is sent to the page as source (Function.prototype.toString), so it uses nothing from outside its
// own body. Mask by default: one constructed stylesheet, adopted by the document and every shadow root main hands
// it, hides the value of every input, textarea and select and every frame-hosting element, except elements that
// carry the per-capture random "show" attribute; text the ruleset flags gets the per-capture "mask" attribute.
//
// Live mode (lane P3-B plan 2b, Revision A1/A2, used by RecordingRedaction.ts for the whole of a recording): the
// helper also starts a requestAnimationFrame loop that puts the mask sheet back on every known root before each
// paint, adopts shadow roots found later with all their text masked (adopt), and offers main the masked fields and
// texts as clear-only candidates (liveCandidates / clear): main can only take masks off, the page can only add them.
// New shadow roots made by script carry the main-world "pending" sheet (recordingMainWorld.ts) until adopted here.

export interface CollectedField {
  readonly index: number;
  readonly type: string | null;
  readonly autocomplete: string | null;
  readonly name: string | null;
  readonly id: string | null;
  readonly ariaLabel?: string | null;
  readonly placeholder?: string | null;
  readonly title?: string | null;
  readonly label?: string | null;
  readonly value: string;
}

export interface CollectedText {
  readonly index: number;
  readonly text: string;
}

export interface CollectedFrame {
  readonly fields: ReadonlyArray<CollectedField>;
  readonly texts: ReadonlyArray<CollectedText>;
  /** UTF-8 bytes of text collected. */
  readonly used: number;
  /** The text budget ran out: every text-bearing element must be masked. */
  readonly overflow: boolean;
}

export interface FrameDecision {
  readonly show: ReadonlyArray<number>;
  readonly mask: ReadonlyArray<number>;
  readonly maskAllText: boolean;
}

export interface FrameVerification {
  readonly ok: boolean;
  /** Elements whose stylesheet mask did not hold and got an inline !important mask. */
  readonly forced: number;
  /** Elements still not masked after the inline mask: the capture must be refused. */
  readonly failures: number;
}

export type LiveFieldCandidate = CollectedField;

export interface LiveTextCandidate {
  readonly index: number;
  /** Every text node the masked element would show again, each checked on its own. */
  readonly texts: ReadonlyArray<string>;
}

export interface LiveCandidates {
  readonly fields: ReadonlyArray<LiveFieldCandidate>;
  readonly texts: ReadonlyArray<LiveTextCandidate>;
}

/** Main's clear-only answer: the candidate fields to show and the candidate elements to unmask. */
export interface LiveDecision {
  readonly show: ReadonlyArray<number>;
  readonly unmask: ReadonlyArray<number>;
}

/** adopt(): the root was already known, newly adopted with a mask from its creation, or found bare (never masked). */
export type AdoptResult = "kept" | "added" | "bare" | "failed";

/** Installs the helper as globalThis[key] in the isolated world. Returns true once installed. */
export function captureRedactionPage(showAttribute: string, maskAttribute: string, key: string, live?: boolean): boolean {
  const scope = globalThis as unknown as Record<string, unknown>;
  if (scope[key] !== undefined) return true;
  const FIELDS = "input, textarea, select";
  const OWNERS = "iframe, frame, object, embed";
  // Three id selectors raise the rules above ordinary page rules (also !important ones); the verification below
  // catches whatever still wins.
  const pad = ":not(#" + key + "a):not(#" + key + "b):not(#" + key + "c)";
  const hiddenText =
    "color: transparent !important; -webkit-text-fill-color: transparent !important; text-shadow: none !important; " +
    "-webkit-text-stroke-width: 0 !important; caret-color: transparent !important; fill: transparent !important; stroke: none !important; " +
    "transition: none !important; animation: none !important; forced-color-adjust: none !important;";
  const field = ":is(" + FIELDS + "):not([" + showAttribute + "])" + pad;
  const masked = "[" + maskAttribute + "]" + pad;
  const css =
    field + ", " + masked + ", " + field + "::selection, " + masked + "::selection, " + field + "::first-line, " +
    masked + "::first-line { " + hiddenText + " }\n" +
    field + " { background: #808080 !important; }\n" +
    ":is(" + OWNERS + "):not([" + showAttribute + "])" + pad +
    " { visibility: hidden !important; transition: none !important; animation: none !important; forced-color-adjust: none !important; }\n";
  const sheet = new CSSStyleSheet();
  sheet.replaceSync(css);
  // Live mode: what a script-made shadow root carries from its creation until adopt() masked its text (the main-world
  // hook builds the same sheet from this text). The "#<key>p" id marks it.
  const pendingCss = ":host { " + hiddenText + " }\n*:not(#" + key + "p) { " + hiddenText + " }\n";
  const ruleTexts = (candidate: CSSStyleSheet): string[] => {
    try {
      return [...candidate.cssRules].map((rule) => (rule as CSSStyleRule).selectorText ?? "");
    } catch {
      return [];
    }
  };
  const isOurs = (candidate: CSSStyleSheet) => candidate === sheet || ruleTexts(candidate).some((text) => text.includes(key));
  const isPending = (candidate: CSSStyleSheet) => ruleTexts(candidate).some((text) => text.includes("#" + key + "p"));

  const roots = new Set<Document | ShadowRoot>();
  const shownElements = new Set<Element>();
  /** The value each shown field had when it was shown: a different value masks it again. */
  const shownValues = new Map<Element, string>();
  const maskedElements = new Set<Element>();
  const changedFields = new Set<Element>();
  const inlineMasks = new Map<
    HTMLElement | SVGElement,
    /** The style attribute's exact text before the first inline mask (null: there was none). */
    string | null
  >();
  let fields: Element[] = [];
  let fieldValues: string[] = [];
  let texts: Text[] = [];
  let liveFields: Element[] = [];
  let liveFieldSnapshots: string[] = [];
  let liveTexts: Element[] = [];
  let liveTextSnapshots: string[] = [];
  /** Candidates main kept masked, by their snapshot then: offered again only once they change. */
  const declined = new WeakMap<Element, string>();
  let holdFrame = 0;

  const isField = (node: unknown): node is HTMLInputElement | HTMLTextAreaElement | HTMLSelectElement =>
    node instanceof HTMLInputElement || node instanceof HTMLTextAreaElement || node instanceof HTMLSelectElement;
  const valueOf = (element: Element): string => {
    if (element instanceof HTMLSelectElement) {
      // A list box draws every option; a drop-down draws the selected one.
      const drawn = element.multiple || element.size > 1 ? [...element.options] : [...element.selectedOptions];
      return drawn.map((option) => option.text).join("\n");
    }
    return isField(element) ? element.value : "";
  };
  const unshow = (element: Element) => {
    element.removeAttribute(showAttribute);
    shownElements.delete(element);
    shownValues.delete(element);
    changedFields.add(element);
  };
  const SKIPPED_PARENTS = new Set([
    "SCRIPT",
    "STYLE",
    "NOSCRIPT",
    "TEMPLATE",
    "TEXTAREA",
    "OPTION",
    "TITLE",
    "DESC",
    "METADATA",
  ]);
  const isSkippedElement = (element: Element): boolean => {
    let cur: Element | null = element;
    while (cur) {
      if (SKIPPED_PARENTS.has(cur.tagName.toUpperCase())) return true;
      cur = cur.parentElement ?? null;
    }
    return false;
  };
  const maskText = (node: Node) => {
    const parent = node.parentNode;
    const target = parent instanceof Element ? parent : parent instanceof ShadowRoot ? parent.host : null;
    if (!target || isSkippedElement(target)) return;
    target.setAttribute(maskAttribute, "");
    maskedElements.add(target);
  };
  const eachText = (root: Node, visit: (text: Text) => boolean | void) => {
    const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
    for (let node = walker.nextNode(); node; node = walker.nextNode()) {
      const parent = node.parentNode;
      if (parent instanceof Element && isSkippedElement(parent)) continue;
      if ((node.nodeValue ?? "").trim().length === 0) continue;
      if (visit(node as Text) === false) return;
    }
  };

  const observer = new MutationObserver((records) => {
    for (const record of records) {
      if (record.type === "characterData") maskText(record.target);
      else if (record.type === "childList") {
        for (const added of record.addedNodes) {
          if (added.nodeType === Node.TEXT_NODE) maskText(added);
          else if (added instanceof Element || added instanceof DocumentFragment) eachText(added, (text) => maskText(text));
        }
      } else if (record.type === "attributes" && record.target instanceof Element) {
        const element = record.target;
        if (record.attributeName === maskAttribute) {
          if (maskedElements.has(element) && !element.hasAttribute(maskAttribute)) element.setAttribute(maskAttribute, "");
        } else if (record.attributeName !== showAttribute && element.hasAttribute(showAttribute)) {
          unshow(element);
        }
      }
    }
  });
  const observed: MutationObserverInit = {
    subtree: true,
    childList: true,
    characterData: true,
    attributes: true,
    attributeFilter: [maskAttribute, "value", "type", "autocomplete", "name", "id", "aria-label", "placeholder", "title", "multiple", "size"],
  };
  const onInput = (event: Event) => {
    const target = event.composedPath()[0];
    if (target instanceof Element && target.hasAttribute(showAttribute)) unshow(target);
  };
  const addRoot = (root: Document | ShadowRoot): boolean => {
    if (roots.has(root)) return true;
    if (!(root instanceof Document) && !(root instanceof ShadowRoot)) return false;
    roots.add(root);
    root.adoptedStyleSheets = [...root.adoptedStyleSheets, sheet];
    observer.observe(root, observed);
    root.addEventListener("input", onInput, true);
    root.addEventListener("change", onInput, true);
    return true;
  };

  const pruneDisconnectedRoots = () => {
    for (const root of [...roots]) {
      if (root instanceof ShadowRoot && (!root.host || !root.host.isConnected)) {
        root.removeEventListener("input", onInput, true);
        root.removeEventListener("change", onInput, true);
        root.adoptedStyleSheets = root.adoptedStyleSheets.filter((adopted) => adopted !== sheet && !isPending(adopted));
        roots.delete(root);
      }
    }
  };
  const isNonRenderedFlatTree = (element: Element): boolean => {
    const style = getComputedStyle(element);
    if (style.display !== "") return false;
    if (typeof element.getClientRects !== "function") return false;
    return element.getClientRects().length === 0;
  };
  const TEXT_PROPERTIES: ReadonlyArray<readonly [string, string]> = [
    ["color", "transparent"],
    ["-webkit-text-fill-color", "transparent"],
    ["text-shadow", "none"],
    ["-webkit-text-stroke-width", "0px"],
    ["caret-color", "transparent"],
    ["fill", "transparent"],
    ["stroke", "none"],
    ["transition", "none"],
    ["animation", "none"],
    ["forced-color-adjust", "none"],
  ];
  const OWNER_PROPERTIES: ReadonlyArray<readonly [string, string]> = [
    ["visibility", "hidden"],
    ["transition", "none"],
    ["animation", "none"],
    ["forced-color-adjust", "none"],
  ];
  const textHidden = (element: Element) => {
    const style = getComputedStyle(element);
    if (
      typeof SVGElement !== "undefined" &&
      element instanceof SVGElement &&
      element.tagName.toUpperCase() !== "FOREIGNOBJECT"
    ) {
      const fill = style.getPropertyValue("fill") || (style as CSSStyleDeclaration & { fill?: string }).fill || "";
      const stroke = style.getPropertyValue("stroke") || (style as CSSStyleDeclaration & { stroke?: string }).stroke || "";
      const fillOk = fill === "rgba(0, 0, 0, 0)" || fill === "transparent" || fill === "none";
      const strokeOk = stroke === "none" || stroke === "rgba(0, 0, 0, 0)" || stroke === "transparent" || stroke === "";
      return fillOk && strokeOk;
    }
    return (
      style.getPropertyValue("-webkit-text-fill-color") === "rgba(0, 0, 0, 0)" &&
      style.textShadow === "none" &&
      style.getPropertyValue("-webkit-text-stroke-width") === "0px"
    );
  };
  const ownerHidden = (element: Element) => getComputedStyle(element).visibility === "hidden";
  const forceInline = (element: Element, properties: ReadonlyArray<readonly [string, string]>) => {
    const isStylable = element instanceof HTMLElement || (typeof SVGElement !== "undefined" && element instanceof SVGElement);
    if (!isStylable) return;
    if (!inlineMasks.has(element)) inlineMasks.set(element, element.getAttribute("style"));
    // CSSOM, so a page CSP that blocks inline style attributes does not block it.
    for (const [name, value] of properties) element.style.setProperty(name, value, "important");
  };
  const all = (selector: string): Element[] => {
    pruneDisconnectedRoots();
    return [...roots].flatMap((root) => [...root.querySelectorAll(selector)]);
  };
  const labelTextOf = (element: Element): string | null => {
    const parts: string[] = [];
    const labels = (element as HTMLInputElement).labels;
    if (labels && labels.length > 0) {
      for (const lbl of Array.from(labels)) {
        const t = (lbl.textContent ?? "").replace(/\s+/g, " ").trim();
        if (t) parts.push(t);
      }
    }
    const parentLabel = typeof element.closest === "function" ? element.closest("label") : null;
    if (parentLabel) {
      const t = (parentLabel.textContent ?? "").replace(/\s+/g, " ").trim();
      if (t && !parts.includes(t)) parts.push(t);
    }
    return parts.length > 0 ? parts.join(" ") : null;
  };
  const fieldSnapshot = (element: Element): string =>
    [
      isField(element) ? element.type : "",
      element.getAttribute("autocomplete") ?? "",
      element.getAttribute("name") ?? "",
      element.id,
      element.getAttribute("aria-label") ?? "",
      element.getAttribute("placeholder") ?? "",
      element.getAttribute("title") ?? "",
      labelTextOf(element) ?? "",
      valueOf(element),
    ].join("\u0000");
  const textsUnder = (element: Element): string[] => {
    const found: string[] = [];
    eachText(element, (text) => {
      found.push(text.nodeValue ?? "");
    });
    // A masked shadow host also hides its shadow tree's text (it inherits the mask).
    for (const root of roots)
      if (root instanceof ShadowRoot && root.host === element)
        eachText(root, (text) => {
          found.push(text.nodeValue ?? "");
        });
    return found;
  };
  // Live mode: before each paint, every known root carries the mask sheet again (a page that emptied its
  // adoptedStyleSheets in place loses it until the next frame at most; the periodic verification is the backstop).
  const hold = () => {
    if (holdFrame !== 0) return;
    const tick = () => {
      holdFrame = requestAnimationFrame(tick);
      for (const root of roots) {
        const adopted = root.adoptedStyleSheets;
        if (!adopted.includes(sheet)) root.adoptedStyleSheets = [...adopted, sheet];
      }
      // A script can set .value on a field already shown (no mutation, no input event): re-mask it before this paint
      // (review P2 on ee587ff), as verify() does for screenshots right before capturePage.
      for (const [element, value] of shownValues)
        if (element.hasAttribute(showAttribute) && valueOf(element) !== value) unshow(element);
    };
    holdFrame = requestAnimationFrame(tick);
  };

  addRoot(document);
  if (live === true) hold();
  scope[key] = {
    addRoot,
    adopt: (root: unknown): AdoptResult => {
      if (!(root instanceof Document) && !(root instanceof ShadowRoot)) return "failed";
      if (roots.has(root)) return "kept";
      const hooked = root.adoptedStyleSheets.some(isOurs);
      addRoot(root);
      // Found after the start: its text is masked until main clears it, then the pending sheet comes off.
      eachText(root, (text) => maskText(text));
      root.adoptedStyleSheets = root.adoptedStyleSheets.filter((adopted) => !isPending(adopted));
      return hooked ? "added" : "bare";
    },
    sheets: (): { readonly mask: string; readonly pending: string } => ({ mask: css, pending: pendingCss }),
    liveCandidates: (budget: number): LiveCandidates => {
      liveFields = [];
      liveFieldSnapshots = [];
      liveTexts = [];
      liveTextSnapshots = [];
      const encoder = new TextEncoder();
      let used = 0;
      const fieldCandidates: LiveFieldCandidate[] = [];
      for (const element of all(FIELDS)) {
        if (element.hasAttribute(showAttribute)) continue;
        const snapshot = fieldSnapshot(element);
        if (declined.get(element) === snapshot) continue;
        const value = valueOf(element);
        used += encoder.encode(value).length;
        if (used > budget) break;
        fieldCandidates.push({
          index: liveFields.length,
          type: isField(element) ? element.type : null,
          autocomplete: element.getAttribute("autocomplete"),
          name: element.getAttribute("name"),
          id: element.id || null,
          ariaLabel: element.getAttribute("aria-label"),
          placeholder: element.getAttribute("placeholder"),
          title: element.getAttribute("title"),
          label: labelTextOf(element),
          value,
        });
        liveFields.push(element);
        liveFieldSnapshots.push(snapshot);
      }
      const textCandidates: LiveTextCandidate[] = [];
      for (const element of maskedElements) {
        if (used > budget) break;
        if (!element.isConnected) continue;
        const found = textsUnder(element);
        const snapshot = found.join("\u0000");
        if (declined.get(element) === snapshot) continue;
        used += encoder.encode(snapshot).length;
        if (used > budget) break;
        textCandidates.push({ index: liveTexts.length, texts: found });
        liveTexts.push(element);
        liveTextSnapshots.push(snapshot);
      }
      return { fields: fieldCandidates, texts: textCandidates };
    },
    clear: (decision: LiveDecision): boolean => {
      const show = new Set(decision.show);
      const unmask = new Set(decision.unmask);
      liveFields.forEach((element, index) => {
        const snapshot = fieldSnapshot(element);
        // Changed since main read it: it stays masked and is offered again next round.
        if (snapshot !== liveFieldSnapshots[index] || element.hasAttribute(showAttribute)) return;
        if (!show.has(index)) {
          declined.set(element, snapshot);
          return;
        }
        declined.delete(element);
        element.setAttribute(showAttribute, "");
        shownElements.add(element);
        shownValues.set(element, valueOf(element));
      });
      liveTexts.forEach((element, index) => {
        const snapshot = textsUnder(element).join("\u0000");
        if (snapshot !== liveTextSnapshots[index] || !maskedElements.has(element)) return;
        if (!unmask.has(index)) {
          declined.set(element, snapshot);
          return;
        }
        declined.delete(element);
        maskedElements.delete(element);
        element.removeAttribute(maskAttribute);
      });
      liveFields = [];
      liveTexts = [];
      return true;
    },
    collect: (budget: number): CollectedFrame => {
      fields = all(FIELDS);
      fieldValues = fields.map(valueOf);
      texts = [];
      const collected: CollectedText[] = [];
      const encoder = new TextEncoder();
      let used = 0;
      let overflow = false;
      for (const root of roots) {
        eachText(root, (text) => {
          const value = text.nodeValue ?? "";
          const size = encoder.encode(value).length;
          if (used + size > budget) {
            overflow = true;
            return false;
          }
          used += size;
          collected.push({ index: texts.length, text: value });
          texts.push(text);
          return true;
        });
        if (overflow) break;
      }
      return {
        fields: fields.map((element, index) => ({
          index,
          type: isField(element) ? element.type : null,
          autocomplete: element.getAttribute("autocomplete"),
          name: element.getAttribute("name"),
          id: element.id || null,
          ariaLabel: element.getAttribute("aria-label"),
          placeholder: element.getAttribute("placeholder"),
          title: element.getAttribute("title"),
          label: labelTextOf(element),
          value: fieldValues[index] ?? "",
        })),
        texts: collected,
        used,
        overflow,
      };
    },
    apply: (decision: FrameDecision): boolean => {
      for (const index of decision.show) {
        const element = fields[index];
        // A field that changed since it was read stays masked.
        if (!element || changedFields.has(element) || valueOf(element) !== fieldValues[index]) continue;
        element.setAttribute(showAttribute, "");
        shownElements.add(element);
        shownValues.set(element, fieldValues[index] ?? "");
      }
      for (const index of decision.mask) {
        const text = texts[index];
        if (text) maskText(text);
      }
      if (decision.maskAllText) for (const root of roots) eachText(root, (text) => maskText(text));
      return true;
    },
    showOwner: (element: unknown): boolean => {
      if (!(element instanceof Element) || !element.matches(OWNERS)) return false;
      element.setAttribute(showAttribute, "");
      shownElements.add(element);
      return true;
    },
    verify: (): FrameVerification => {
      pruneDisconnectedRoots();
      let forced = 0;
      let failures = 0;
      for (const [element, value] of [...shownValues])
        if (element.hasAttribute(showAttribute) && valueOf(element) !== value) unshow(element);
      const check = (
        element: Element,
        hidden: (element: Element) => boolean,
        properties: ReadonlyArray<readonly [string, string]>,
      ) => {
        if (!element.isConnected || isNonRenderedFlatTree(element)) return;
        if (hidden(element)) return;
        forced += 1;
        forceInline(element, properties);
        if (!hidden(element)) failures += 1;
      };
      for (const element of all(FIELDS)) if (!element.hasAttribute(showAttribute)) check(element, textHidden, TEXT_PROPERTIES);
      for (const element of new Set([...all("[" + maskAttribute + "]"), ...maskedElements]))
        if (element.isConnected && !isSkippedElement(element)) check(element, textHidden, TEXT_PROPERTIES);
      for (const element of all(OWNERS)) if (!element.hasAttribute(showAttribute)) check(element, ownerHidden, OWNER_PROPERTIES);
      return { ok: failures === 0, forced, failures };
    },
    cleanup: (): boolean => {
      if (holdFrame !== 0) cancelAnimationFrame(holdFrame);
      holdFrame = 0;
      observer.disconnect();
      for (const root of roots) {
        root.removeEventListener("input", onInput, true);
        root.removeEventListener("change", onInput, true);
        root.adoptedStyleSheets = root.adoptedStyleSheets.filter((adopted) => adopted !== sheet && !isPending(adopted));
      }
      const marked = new Set([
        ...all("[" + showAttribute + "], [" + maskAttribute + "]"),
        ...shownElements,
        ...maskedElements,
      ]);
      for (const element of marked) {
        element.removeAttribute(showAttribute);
        element.removeAttribute(maskAttribute);
      }
      // The attribute's own text comes back (CSSOM would re-serialize it).
      for (const [element, styleText] of inlineMasks) {
        if (styleText === null) element.removeAttribute("style");
        else element.setAttribute("style", styleText);
      }
      inlineMasks.clear();
      shownValues.clear();
      roots.clear();
      delete scope[key];
      return true;
    },
  };
  return true;
}
