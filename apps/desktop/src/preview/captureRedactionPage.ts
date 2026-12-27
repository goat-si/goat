// Capture and recording redaction runs in a CDP isolated world per frame.
// Only the host classifies secrets. Capture returns verified CSS rectangles
// for PNG masking, clipped to ancestors and the viewport or document.
// Never mutate page content, attributes or adopted stylesheets for masking.
// Live recording instead paints a closed-shadow overlay on each frame.

import type { CaptureChangeNotes } from "./captureRedactionChanges.ts";
import type { GeneratedTextReader } from "./captureRedactionGenerated.ts";
import type { AdoptResult, CollectedField, CollectedFrame, CollectedText, FrameDecision, FrameVerification, LiveCandidates, LiveDecision, LiveFieldCandidate, LiveTextCandidate, LiveTextGroupSegment, MaskGeometry, RedactionRect } from "./captureRedactionTypes.ts";
export type { AdoptResult, CollectedField, CollectedFrame, CollectedText, FrameDecision, FrameVerification, LiveCandidates, LiveDecision, LiveFieldCandidate, LiveTextCandidate, LiveTextGroupSegment, RedactionRect };

/** Installs the helper as globalThis[key] in the isolated world. Returns true once installed. */
export function captureRedactionPage(
  _showAttribute: string,
  _maskAttribute: string,
  key: string,
  live?: boolean,
  changes?: CaptureChangeNotes,
  documentSize?: { width: number; height: number; startsBeforeOrigin?: boolean },
  readGenerated?: GeneratedTextReader,
): boolean {
  const scope = globalThis as unknown as Record<string, unknown>;
  if (scope[key] !== undefined) return true;
  const isLive = live === true;
  const FIELDS = "input, textarea, select, [contenteditable]";
  const OWNERS = "iframe, frame, object, embed";
  const hiddenText =
    "color: transparent !important; -webkit-text-fill-color: transparent !important; text-shadow: none !important; " +
    "-webkit-text-stroke-width: 0 !important; caret-color: transparent !important; fill: transparent !important; stroke: none !important; " +
    "transition: none !important; animation: none !important; forced-color-adjust: none !important;";
  // Live recording main-world pending sheet hides newly created script shadow roots for the
  // single frame before adopt() brings them into the closed-ShadowRoot overlay.
  const pendingCss = ":host { " + hiddenText + " }\n*:not(#" + key + "p) { " + hiddenText + " }\n";
  const maskCss = "/* " + key + " */";
  const ruleTexts = (candidate: CSSStyleSheet): string[] => {
    try { return [...candidate.cssRules].map((rule) => (rule as CSSStyleRule).selectorText ?? ""); } catch { return []; }
  };
  const isOurs = (candidate: CSSStyleSheet) => ruleTexts(candidate).some((text) => text.includes(key));
  const isPending = (candidate: CSSStyleSheet) => ruleTexts(candidate).some((text) => text.includes("#" + key + "p"));

  const roots = new Set<Document | ShadowRoot>(), knownRoots = new Set<ShadowRoot>();
  const shownElements = new WeakSet<Element>();
  const hiddenEmptyShown = new WeakSet<Element>(), shownWhileEmpty = new WeakSet<Element>();
  /** The value each shown field had when it was shown: a different value masks it again. */
  const shownValues = new Map<Element, string>();
  const shownOwners = new WeakSet<Element>();
  const ownerByFrameId = new Map<string, Element>();
  const maskedTextNodes = new Set<Text>();
  const maskedElements = new Set<Element>();
  const changedFields = new WeakSet<Element>();
  let maskAllTextFlag = false, fields: Element[] = [], fieldValues: string[] = [], fieldSnapshots: string[] = [], fieldHiddenEmpty: boolean[] = [];
  let texts: Array<Text | Element> = [];
  let liveFields: Element[] = [], liveFieldSnapshots: string[] = [], liveFieldHiddenEmpty: boolean[] = [];
  let liveTexts: Element[] = [], liveTextSnapshots: string[] = [];
  /** Candidates main kept masked, by their snapshot then: offered again only once they change. */
  let declined = new WeakMap<Element, string>();
  let holdFrame = 0;

  let overlayHost: HTMLDivElement | null = null, overlayShadow: ShadowRoot | null = null, overlayLayer: HTMLDivElement | null = null;
  const overlayBoxes: HTMLDivElement[] = [];
  const knownTopLayer = new Set<Element>();
  let topLayerPromotionFailed = false, captureFrozen: MaskGeometry | null = null;
  let domMutatedSinceFreeze = false, animDriftedSinceFreeze = false, maskedAtFreeze = true, captureWatchFrame = 0;
  let phase: "installed" | "collected" | "decided" = "installed";
  // A screenshot tolerates small motion as long as every place a box was painted at is known (redactionDrift.ts paints
  // over them all). A style or class write is reported before the next paint and measured there. Every frame is measured
  // again after layout, before it is painted (paintWatch): a box that moved by then without a write is refused. A move the
  // page makes later still, in a second round of its own ResizeObserver callbacks, is seen only if the next frame has it.
  const MAX_DRIFT_PX = 64;
  type Edges = [number, number, number, number];
  let watch = { swept: [] as RedactionRect[], owners: {} as Record<string, { min: Edges; max: Edges }>,
    last: { rects: [] as RedactionRect[], childFrameRects: {} as Record<string, RedactionRect> } };
  let pausedAnimations: Array<{ readonly anim: Animation; readonly time: unknown }> = [];

  const isOverlayInTopLayer = (): boolean => {
    try { return overlayHost !== null && typeof overlayHost.matches === "function" && overlayHost.matches(":popover-open"); } catch { return false; }
  };
  const otherTopLayerElements = (): Element[] => {
    try {
      return typeof document.querySelectorAll === "function"
        ? Array.from(document.querySelectorAll(":modal, :popover-open")).filter((n) => n !== overlayHost)
        : [];
    } catch { return []; }
  };
  const ensureOverlayTopmost = (forceRepromote: boolean): boolean => {
    const others = otherTopLayerElements();
    for (const el of [...knownTopLayer]) if (!others.includes(el)) knownTopLayer.delete(el);
    const hasNew = others.some((el) => !knownTopLayer.has(el));
    if (!overlayHost) return others.length === 0;
    const el = overlayHost as HTMLDivElement & { showPopover?: () => void; hidePopover?: () => void };
    if (forceRepromote || hasNew || !isOverlayInTopLayer()) {
      if (typeof el.showPopover !== "function") { topLayerPromotionFailed = others.length > 0; return others.length === 0; }
      try {
        if (isOverlayInTopLayer() && typeof el.hidePopover === "function") el.hidePopover();
        el.showPopover();
        if (!isOverlayInTopLayer()) { topLayerPromotionFailed = true; return false; }
        knownTopLayer.clear(); for (const o of others) knownTopLayer.add(o);
        topLayerPromotionFailed = false;
      } catch { topLayerPromotionFailed = true; return false; }
    }
    return others.length === 0 || (isOverlayInTopLayer() && !topLayerPromotionFailed);
  };
  const freezeAnimations = (): void => {
    if (isLive || typeof document.getAnimations !== "function") return;
    try {
      for (const anim of document.getAnimations()) {
        if (anim.playState !== "running") continue;
        anim.pause();
        // A pause waits for the next frame and the time runs on until then; setting the time ends it here and now.
        anim.currentTime = anim.currentTime;
        pausedAnimations.push({ anim, time: anim.currentTime });
      }
    } catch { animDriftedSinceFreeze = true; }
  };
  /** Pauses the transitions and animations a style write just started; false when one was already running (and painted). */
  const pauseUnpainted = (): boolean => {
    if (typeof document.getAnimations !== "function") return true;
    try {
      if (document.getAnimations().some((anim) => anim.playState === "running" && !anim.pending && Number(anim.currentTime) !== 0)) return false;
      pausedAnimations = pausedAnimations.filter((entry) => entry.anim.playState !== "idle");
    } catch { return false; }
    freezeAnimations();
    return true;
  };
  /** Its first report of an element comes after the frame's scripts and layout, before the paint. */
  let paintWatch: ResizeObserver | null = null, paintWatched = true;
  const watchPaint = (): void => {
    if (typeof ResizeObserver !== "function" || !document.documentElement) return;
    if (!paintWatched) animDriftedSinceFreeze = true;
    paintWatched = false;
    paintWatch?.disconnect();
    paintWatch = new ResizeObserver(() => { paintWatched = true; lookAtFrozen(true); });
    paintWatch.observe(document.documentElement);
  };
  const lookAtFrozen = (beforePaint: boolean): void => {
    if (captureFrozen === null) return;
    revalidateShownFields();
    if (beforePaint) { if (!notes?.hides()) notes?.readAgain(); generated?.look(); }
    if (!nudging && !sampleMotion(collectMaskGeometry(), false)) animDriftedSinceFreeze = true;
  };
  const resumeAnimations = (): void => {
    if (captureWatchFrame !== 0 && typeof cancelAnimationFrame === "function") cancelAnimationFrame(captureWatchFrame);
    captureWatchFrame = 0;
    paintWatch?.disconnect();
    paintWatched = true;
    for (const entry of pausedAnimations) { try { entry.anim.play(); } catch { /* best-effort */ } }
    pausedAnimations = [];
  };
  let nudging = false;
  /** A frame's time forward or back, without crossing into another cycle: that would fire the page's animation events. */
  const nudgeOf = (anim: Animation, time: number): number => {
    const timing = anim.effect?.getComputedTiming?.();
    const start = timing?.delay ?? 0, cycle = Number(timing?.duration), end = Number(timing?.endTime ?? Infinity);
    if (time < start) return -17;
    const into = cycle > 0 ? (time - start + (timing?.iterationStart ?? 0) * cycle) % cycle : time - start;
    const ahead = Math.min(cycle > 0 ? cycle - into : Infinity, end - time);
    return ahead > 17 ? 17 : into > 17 ? -17 : ahead > into ? ahead / 2 : -into / 2;
  };
  const nudgePaused = (away: boolean): void => {
    nudging = away;
    for (const { anim, time } of pausedAnimations) {
      if (typeof time !== "number") continue;
      try { anim.currentTime = away ? time + nudgeOf(anim, time) : time; } catch { animDriftedSinceFreeze = true; }
    }
  };
  /** Resolves once the frozen page is on screen. The compositor may have run an animation past its paused time and keeps
   * showing that until the page paints another place: so each one is painted a frame away first, then put back. */
  const painted = (waitMs: number): Promise<boolean> => new Promise((done) => {
    let over = false;
    const finish = (): void => { if (!over) { over = true; nudgePaused(false); done(true); } };
    // One timer for all of it, as a hidden page runs one a second: a page that paints nothing does not hold this up.
    setTimeout(finish, waitMs);
    // Two frames: one may be under way.
    const afterPaint = (then: () => void): void => {
      if (typeof requestAnimationFrame === "function") requestAnimationFrame(() => requestAnimationFrame(() => { if (!over) then(); }));
    };
    if (pausedAnimations.length === 0) { afterPaint(finish); return; }
    nudgePaused(true);
    afterPaint(() => { nudgePaused(false); afterPaint(finish); });
  });
  /** Ends the freeze: the next check starts a new one. */
  const thaw = (): void => {
    resumeAnimations();
    captureFrozen = null; domMutatedSinceFreeze = false; animDriftedSinceFreeze = false;
  };
  const animationsClean = (): boolean => {
    if (typeof document.getAnimations !== "function") return true;
    try {
      for (const anim of document.getAnimations()) if (anim.playState === "running") return false;
      for (const e of pausedAnimations) if (e.anim.playState !== "paused" || e.anim.currentTime !== e.time) return false;
      return true;
    } catch { return false; }
  };

  const ensureOverlay = (): boolean => {
    if (!isLive) return true;
    const docEl = document.documentElement;
    if (!docEl || typeof document.createElement !== "function") return false;
    if (!overlayHost) {
      const host = document.createElement("div");
      if (typeof host.attachShadow !== "function") return false;
      if (typeof (host as { showPopover?: () => void }).showPopover === "function") host.setAttribute("popover", "manual");
      const shadow = host.attachShadow({ mode: "closed" });
      const style = document.createElement("style");
      style.textContent =
        ":host { all: initial !important; position: fixed !important; inset: 0 !important; " +
        "margin: 0 !important; padding: 0 !important; border: 0 !important; background: transparent !important; " +
        "width: 100vw !important; height: 100vh !important; pointer-events: none !important; " +
        "z-index: 2147483647 !important; overflow: hidden !important; contain: layout style paint !important; " +
        "display: block !important; visibility: visible !important; opacity: 1 !important; }\n" +
        ".b { position: fixed !important; background: #808080 !important; pointer-events: none !important; " +
        "box-sizing: border-box !important; margin: 0 !important; padding: 0 !important; border: 0 !important; }\n";
      const layer = document.createElement("div");
      shadow.appendChild(style);
      shadow.appendChild(layer);
      overlayHost = host; overlayShadow = shadow; overlayLayer = layer;
    }
    if (overlayHost.parentNode !== docEl) docEl.appendChild(overlayHost);
    return ensureOverlayTopmost(false) && overlayHost.isConnected && overlayHost.parentNode === docEl && overlayShadow !== null;
  };

  const isField = (node: unknown): node is HTMLInputElement | HTMLTextAreaElement | HTMLSelectElement =>
    node instanceof HTMLInputElement || node instanceof HTMLTextAreaElement || node instanceof HTMLSelectElement;
  const hasContentEditableAttr = (el: Element): boolean => {
    const a = el.getAttribute("contenteditable");
    if (a === null) return false;
    const v = a.trim().toLowerCase();
    return v === "" || v === "true" || v === "plaintext-only";
  };
  const isContentEditableEl = (el: Element): boolean =>
    (el as HTMLElement).isContentEditable === true || hasContentEditableAttr(el);
  const isContentEditableRoot = (el: Element): boolean =>
    isContentEditableEl(el) && !(el.parentElement && isContentEditableEl(el.parentElement));
  const fieldTypeOf = (el: Element): string | null =>
    isField(el) ? el.type : isContentEditableRoot(el) ? "contenteditable" : null;
  const readTextSecurity = (obj: unknown): string => {
    if (!obj || typeof obj !== "object") return "";
    const rec = obj as Record<string, unknown>;
    const raw = (typeof rec["getPropertyValue"] === "function" ? (rec["getPropertyValue"] as (k: string) => string)("-webkit-text-security") : "") ||
      rec["webkitTextSecurity"] || rec["-webkit-text-security"] || "";
    return String(raw).trim().toLowerCase();
  };
  const hasTextSecurityMask = (element: Element | null): boolean => {
    let cur: Element | null = element;
    for (let hops = 0; cur && hops < 64; hops += 1) {
      try {
        const v = typeof getComputedStyle === "function" ? readTextSecurity(getComputedStyle(cur)) : "";
        if (v === "none") return false;
        if (v) return true;
      } catch { /* fall through */ }
      try {
        const v = readTextSecurity((cur as HTMLElement).style);
        if (v === "none") return false;
        if (v) return true;
      } catch { /* ignore */ }
      cur = cur.parentElement ?? (cur.parentNode instanceof ShadowRoot ? cur.parentNode.host : null);
    }
    return false;
  };
  const INLINE_DISPLAYS = new Set(["inline", "inline-block", "inline-flex", "inline-grid", "inline-table", "contents", "ruby", "ruby-text", "ruby-base"]);
  const blockContainerOf = (node: Node): Node | null => {
    let cur: Element | null =
      node instanceof Element ? node : node.parentElement ?? (node.parentNode instanceof ShadowRoot ? node.parentNode.host : null);
    for (let hops = 0; cur && hops < 64; hops += 1) {
      let display = "";
      try { if (typeof getComputedStyle === "function") display = String(getComputedStyle(cur)?.display ?? "").trim().toLowerCase(); } catch { display = ""; }
      if (!INLINE_DISPLAYS.has(display)) return cur;
      cur = cur.parentElement ?? (cur.parentNode instanceof ShadowRoot ? cur.parentNode.host : null);
    }
    return node.parentNode;
  };
  const valueOf = (element: Element): string => {
    if (element instanceof HTMLSelectElement) {
      const drawn = element.multiple || element.size > 1 ? [...element.options] : [...element.selectedOptions];
      return drawn.map((option) => option.text).join("\n");
    }
    if (isField(element)) return element.value;
    if (isContentEditableRoot(element)) return element.textContent ?? "";
    return "";
  };
  const unshow = (element: Element) => {
    shownElements.delete(element); shownValues.delete(element); hiddenEmptyShown.delete(element); changedFields.add(element);
    if (!isLive) notes?.setHides();
  };
  const SKIPPED_PARENTS = new Set(["SCRIPT", "STYLE", "TEMPLATE", "TEXTAREA", "OPTION", "TITLE", "DESC", "METADATA"]);
  const isSkippedElement = (element: Element): boolean => {
    let cur: Element | null = element;
    while (cur) {
      if (cur === overlayHost) return true;
      if (SKIPPED_PARENTS.has(cur.tagName.toUpperCase())) return true;
      cur = cur.parentElement ?? null;
    }
    return false;
  };
  const maskSingleText = (node: Node) => {
    const parent = node.parentNode;
    const target = parent instanceof Element ? parent : parent instanceof ShadowRoot ? parent.host : null;
    if (!target || isSkippedElement(target)) return;
    if (node.nodeType === Node.TEXT_NODE) maskedTextNodes.add(node as Text);
    maskedElements.add(target);
  };
  const maskText = (node: Node, maskBlockSiblings = false) => {
    maskSingleText(node);
    if (maskBlockSiblings && isLive) {
      const block = blockContainerOf(node);
      if (block) eachText(block, (sibling) => { maskSingleText(sibling); });
    }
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
  /** The element's text and that of its shadow root. */
  const eachTextOf = (element: Element, visit: (text: Text) => void) => {
    eachText(element, visit);
    for (const root of roots) if (root instanceof ShadowRoot && root.host === element) eachText(root, visit);
  };
  const eachTextWithSep = (root: Node, visit: (text: Text, leadingSep: string, block: Node | null) => boolean | void) => {
    const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
    let prevBlock: Node | null = null, pendingSep: string[] = [];
    for (let node = walker.nextNode(); node; node = walker.nextNode()) {
      const parent = node.parentNode;
      if (parent instanceof Element && isSkippedElement(parent)) continue;
      const raw = node.nodeValue ?? "";
      const block = blockContainerOf(node);
      if (block !== prevBlock) { prevBlock = block; pendingSep = []; }
      if (raw.trim().length === 0) { pendingSep.push(raw); continue; }
      const sep = pendingSep.join("");
      pendingSep = [];
      if (visit(node as Text, sep, block) === false) return;
    }
  };

  const isNodeInsideSkipped = (node: Node | null): boolean => {
    const el = node instanceof Element ? node : node?.parentNode instanceof Element ? node.parentNode : null;
    return el !== null && isSkippedElement(el);
  };

  const maskChanges = (records: ReadonlyArray<MutationRecord>): void => {
    let dirty = false;
    for (const { type, target, addedNodes, attributeName } of records) {
      if (target === overlayHost) continue;
      if (type === "characterData") { maskText(target, true); dirty = true; }
      for (const added of type === "childList" ? addedNodes : []) {
        if (added === overlayHost) continue;
        if (added.nodeType === Node.TEXT_NODE) { maskText(added, true); dirty = true; }
        else if (added instanceof Element || added instanceof DocumentFragment) {
          dirty = true;
          eachText(added, (text) => { maskText(text, true); });
        }
      }
      if (type !== "attributes" || !(target instanceof Element)) continue;
      const wasShown = shownElements.has(target);
      if (wasShown) unshow(target);
      if (!isLive && attributeName === "contenteditable") eachText(target, (text) => { maskText(text); });
      if (wasShown || ["open", "popover", "style", "class", "hidden"].includes(attributeName ?? "")) dirty = true;
    }
    if (isLive) generated?.look(records.flatMap((record) => record.type === "childList" ? [...record.addedNodes] : [record.target]));
    if (isLive && dirty) syncOverlay();
  };
  /** Without notes only a style or class write is let through: it can only move or reveal what is masked. */
  const isRestyle = (record: MutationRecord): boolean =>
    record.target === overlayHost || isNodeInsideSkipped(record.target) ||
    (record.type === "attributes" && ["style", "class"].includes(record.attributeName ?? "") && !shownElements.has(record.target as Element));
  const onMutations = (records: ReadonlyArray<MutationRecord>): void => {
    const frozen = captureFrozen !== null, decided = phase === "decided";
    // Until main has decided, a change is masked or held back until it can be judged (notes.early).
    if (isLive || (!frozen && !(notes && decided))) { maskChanges(!isLive && notes && !decided ? notes.early(records, phase === "installed") : records); return; }
    if (decided) revalidateShownFields();
    // What is not judged is masked. While the page is frozen it may be in the pixels already: they are not used.
    const judged = notes && decided && !notes.hides() ? notes.note(records) : records.every(isRestyle);
    if (!judged) { notes?.setHides(); if (frozen) domMutatedSinceFreeze = true; maskChanges(records); }
    if (!frozen || domMutatedSinceFreeze) return;
    try { if (!sampleMotion(collectMaskGeometry(), true)) animDriftedSinceFreeze = true; } catch { domMutatedSinceFreeze = true; }
  };
  const observer = new MutationObserver(onMutations);
  const observed: MutationObserverInit = {
    subtree: true, childList: true, characterData: true, attributes: true, attributeOldValue: !isLive,
    attributeFilter: ["value", "type", "autocomplete", "name", "id", "aria-label", "placeholder", "title", "multiple", "size", "style", "class", "hidden", "open", "popover", "contenteditable"],
  };
  const onInput = (event: Event) => {
    const path = typeof event.composedPath === "function" ? event.composedPath() : [];
    const candidates = path.length > 0 ? path : event.target ? [event.target] : [];
    for (const node of candidates) {
      if (node instanceof Element && shownElements.has(node)) {
        if (!isLive && notes?.valueIsNoted(node)) break;
        unshow(node);
        if (isLive) syncOverlay();
        else if (captureFrozen !== null) domMutatedSinceFreeze = true;
        break;
      }
    }
  };
  const addRoot = (root: Document | ShadowRoot, noted?: boolean): boolean => {
    if (roots.has(root)) return true;
    if (!(root instanceof Document) && !(root instanceof ShadowRoot)) return false;
    roots.add(root);
    if (root instanceof ShadowRoot) knownRoots.add(root);
    observer.observe(root, observed);
    root.addEventListener("input", onInput, true);
    root.addEventListener("change", onInput, true); if (notes) root.addEventListener("selectionchange", notes.onSelection, true);
    if (phase === "installed") { notes?.seeFields(root); if (noted !== true && root !== document && notes?.holdsEarly()) notes.setHides(); }
    if (!isLive && phase !== "installed" && noted !== true) {
      // Found after the page was read. What it showed earlier is unknown: pixels of a frozen page are not used.
      if (!(notes && phase === "decided" && !notes.hides() && notes.noteRoot(root))) { notes?.setHides(); eachText(root, (text) => maskText(text)); }
      if (captureFrozen !== null) domMutatedSinceFreeze = true;
    }
    return true;
  };

  const dropPendingSheet = (root: Document | ShadowRoot): void => {
    if (Array.isArray(root.adoptedStyleSheets)) root.adoptedStyleSheets = root.adoptedStyleSheets.filter((adopted) => !isPending(adopted));
  };
  const leaveRoot = (root: Document | ShadowRoot): void => {
    root.removeEventListener("input", onInput, true);
    root.removeEventListener("change", onInput, true); if (notes) root.removeEventListener("selectionchange", notes.onSelection, true);
    if (isLive) dropPendingSheet(root);
    roots.delete(root);
  };
  const pruneDisconnectedRoots = () => {
    for (const root of [...roots]) if (root instanceof ShadowRoot && !root.host?.isConnected) leaveRoot(root);
    for (const text of [...maskedTextNodes]) if (!text.isConnected) maskedTextNodes.delete(text);
    for (const el of [...maskedElements]) if (!el.isConnected) maskedElements.delete(el);
  };

  const all = (selector: string): Element[] => {
    pruneDisconnectedRoots();
    return [...roots].flatMap((root) => [...root.querySelectorAll(selector)]).filter((el) => el !== overlayHost);
  };
  const allFields = (): Element[] => all(FIELDS).filter((el) => isField(el) || isContentEditableRoot(el));

  const viewportSize = (): { readonly width: number; readonly height: number } => {
    if (documentSize) return documentSize;
    const winW = typeof window !== "undefined" && typeof window.innerWidth === "number" && window.innerWidth > 0 ? window.innerWidth : 0;
    const winH = typeof window !== "undefined" && typeof window.innerHeight === "number" && window.innerHeight > 0 ? window.innerHeight : 0;
    const docW = document.documentElement?.clientWidth ?? 0;
    const docH = document.documentElement?.clientHeight ?? 0;
    return { width: winW > 0 ? winW : docW > 0 ? docW : 1280, height: winH > 0 ? winH : docH > 0 ? docH : 720 };
  };
  /** From the viewport to where the picture shows it. Chrome keeps the scroll offset for a picture of the whole document. */
  const pictureOffset = () => documentSize ? { x: window.scrollX, y: window.scrollY } : { x: 0, y: 0 };
  const isClipOverflow = (val: string | undefined): boolean =>
    val === "hidden" || val === "scroll" || val === "auto" || val === "clip";
  type Sides = { readonly left: number; readonly top: number; readonly right: number; readonly bottom: number };
  const isFiniteRect = (r: Sides): boolean => [r.left, r.top, r.right, r.bottom].every(Number.isFinite);
  const clipRectToAncestors = (raw: Sides, startElement: Element | null, vw: number, vh: number): RedactionRect | null => {
    if (!isFiniteRect(raw)) return null;
    const at = pictureOffset();
    let { left, top, right, bottom } = raw;
    left = Math.max(-at.x, left); top = Math.max(-at.y, top); right = Math.min(vw - at.x, right); bottom = Math.min(vh - at.y, bottom);
    if (right <= left || bottom <= top) return null;
    for (let cur: Element | null = startElement, hops = 0; cur && hops < 64; hops += 1) {
      cur = cur.parentElement ?? (cur.parentNode instanceof ShadowRoot ? cur.parentNode.host : null);
      if (!cur || cur === document.documentElement) break;
      try {
        const cs = getComputedStyle(cur);
        if ((isClipOverflow(cs.overflowX) || isClipOverflow(cs.overflowY) || isClipOverflow(cs.overflow)) && typeof cur.getBoundingClientRect === "function") {
          const cr = cur.getBoundingClientRect();
          if (isFiniteRect(cr)) {
            left = Math.max(left, cr.left); top = Math.max(top, cr.top); right = Math.min(right, cr.right); bottom = Math.min(bottom, cr.bottom);
            if (right <= left || bottom <= top) return null;
          }
        }
      } catch { /* Ignore non-stylable ancestors. */ }
    }
    return right > left && bottom > top ? { x: left + at.x, y: top + at.y, width: right - left, height: bottom - top } : null;
  };
  const elementRect = (el: Element, vw: number, vh: number): { readonly rect: RedactionRect | null; readonly failed: boolean } => {
    try {
      if (typeof el.getBoundingClientRect === "function") {
        const r = el.getBoundingClientRect();
        if (!isFiniteRect(r)) return { rect: null, failed: true };
        return { rect: clipRectToAncestors(r, el, vw, vh), failed: false };
      }
      if (typeof el.getClientRects === "function") {
        const r = el.getClientRects()?.[0];
        return { rect: r ? clipRectToAncestors(r, el, vw, vh) : null, failed: false };
      }
      return { rect: null, failed: false };
    } catch { return { rect: null, failed: true }; }
  };

  const textNodeRects = (text: Text, vw: number, vh: number): { readonly rects: RedactionRect[]; readonly failed: boolean } => {
    const parent = text.parentNode;
    const ownerEl = parent instanceof Element ? parent : parent instanceof ShadowRoot ? parent.host : null;
    if (!ownerEl || !ownerEl.isConnected || isSkippedElement(ownerEl)) return { rects: [], failed: false };
    try {
      if (typeof document.createRange === "function") {
        const range = document.createRange();
        range.selectNodeContents(text);
        const rawList = range.getClientRects();
        const out: RedactionRect[] = [];
        for (let i = 0; i < rawList.length; i += 1) {
          const r = rawList[i];
          if (!r) continue;
          if (!isFiniteRect(r)) return { rects: [], failed: true };
          const clipped = clipRectToAncestors(r, ownerEl, vw, vh);
          if (clipped) out.push(clipped);
        }
        return { rects: out, failed: false };
      }
      const { rect, failed } = elementRect(ownerEl, vw, vh);
      return { rects: rect ? [rect] : [], failed };
    } catch { return { rects: [], failed: true }; }
  };

  const collectMaskGeometry = (): MaskGeometry => {
    const vp = viewportSize(), offset = pictureOffset();
    const dpr = typeof window !== "undefined" && typeof window.devicePixelRatio === "number" && window.devicePixelRatio > 0 ? window.devicePixelRatio : 1;
    const rects: RedactionRect[] = [];
    const unplaceable = documentSize?.startsBeforeOrigin === true;
    let failures = unplaceable && masksAnything() ? 1 : 0, hiddenOwners = 0;

    const pushElement = (element: Element) => {
      const res = elementRect(element, vp.width, vp.height);
      if (res.failed) failures += 1;
      else if (res.rect) rects.push(res.rect);
    };
    for (const element of allFields()) if (element.isConnected && !shownElements.has(element)) pushElement(element);
    for (const element of all(OWNERS)) {
      if (!element.isConnected || shownOwners.has(element)) continue;
      hiddenOwners += 1;
      pushElement(element);
    }

    const visitedTexts = new Set<Text>();
    const pushText = (text: Text) => {
      if (visitedTexts.has(text)) return;
      visitedTexts.add(text);
      const res = textNodeRects(text, vp.width, vp.height);
      if (res.failed) failures += 1;
      else for (const r of res.rects) rects.push(r);
    };

    if (maskAllTextFlag) {
      for (const root of roots) eachText(root, (text) => pushText(text));
    } else {
      for (const text of maskedTextNodes) pushText(text);
      for (const el of maskedElements) {
        if (!el.isConnected || isSkippedElement(el)) continue;
        eachTextOf(el, pushText);
      }
    }

    for (const place of generated?.places() ?? []) {
      const rect = place && isFiniteRect(place.rect) ? clipRectToAncestors(place.rect, place.clippedBy, vp.width, vp.height) : undefined;
      if (rect === undefined) failures += 1; else if (rect) rects.push(rect);
    }

    const childFrameRects: Record<string, RedactionRect> = {}, childFrameScale: Record<string, { readonly x: number; readonly y: number } | null> = {};
    for (const [frameId, owner] of ownerByFrameId) {
      if (unplaceable || !owner.isConnected || !shownOwners.has(owner)) continue;
      try {
        if (typeof owner.getBoundingClientRect !== "function") continue;
        const r = owner.getBoundingClientRect();
        if (!isFiniteRect(r)) continue;
        let inset = [0, 0, 0, 0];
        try {
          const cs = getComputedStyle(owner), px = (value: string) => parseFloat(value) || 0;
          inset = [
            px(cs.borderLeftWidth) + px(cs.paddingLeft), px(cs.borderTopWidth) + px(cs.paddingTop),
            px(cs.borderRightWidth) + px(cs.paddingRight), px(cs.borderBottomWidth) + px(cs.paddingBottom),
          ];
        } catch { /* Use raw bounding box if computed style is unavailable. */ }
        const scale = notes ? notes.frameScale(owner, r) : { x: 1, y: 1 };
        childFrameScale[frameId] = scale;
        const [left = 0, top = 0, right = 0, bottom = 0] = inset.map((edge, i) => edge * (scale?.[i % 2 ? "y" : "x"] ?? 1));
        childFrameRects[frameId] = {
          x: r.left + left + offset.x, y: r.top + top + offset.y,
          width: Math.max(0, r.right - r.left - left - right), height: Math.max(0, r.bottom - r.top - top - bottom),
        };
      } catch { /* Leave missing so host fails closed if child has sensitive rects. */ }
    }

    return { rects, childFrameRects, childFrameScale, failures, hiddenOwners, viewportWidth: vp.width, viewportHeight: vp.height, dpr, scrollX: offset.x, scrollY: offset.y, ...(documentSize ? {} : notes?.pinchZoom()) };
  };

  const edgesOf = (r: RedactionRect): Edges => [r.x, r.y, r.x + r.width, r.y + r.height];
  const edgeDrift = (a: RedactionRect | undefined, b: RedactionRect): number => {
    const from = a && edgesOf(a);
    return from ? Math.max(...edgesOf(b).map((edge, i) => Math.abs(edge - (from[i] ?? Number.NaN)))) : Number.NaN;
  };
  /** How far each iframe's edges were from where they are now, at most: the boxes inside it were off by that much. */
  const ownerReach = (now: Record<string, RedactionRect>): Record<string, number> => {
    const reach: Record<string, number> = {};
    for (const [id, { min, max }] of Object.entries(watch.owners)) {
      const rect = now[id];
      if (rect) reach[id] = Math.max(...edgesOf(rect).flatMap((edge, i) => [edge - (min[i] ?? edge), (max[i] ?? edge) - edge]));
    }
    return reach;
  };
  const addToSweep = (geom: MaskGeometry): void => {
    for (const [i, rect] of geom.rects.entries()) {
      const swept = watch.swept[i] ?? rect, x = Math.min(swept.x, rect.x), y = Math.min(swept.y, rect.y);
      const right = Math.max(swept.x + swept.width, rect.x + rect.width), bottom = Math.max(swept.y + swept.height, rect.y + rect.height);
      watch.swept[i] = { x, y, width: right - x, height: bottom - y };
    }
    for (const [id, rect] of Object.entries(geom.childFrameRects)) {
      const owner = (watch.owners[id] ??= { min: edgesOf(rect), max: edgesOf(rect) });
      edgesOf(rect).forEach((edge, i) => { owner.min[i] = Math.min(owner.min[i] ?? edge, edge); owner.max[i] = Math.max(owner.max[i] ?? edge, edge); });
    }
  };
  const sameScale = (a?: { x: number; y: number } | null, b?: { x: number; y: number } | null) => a && b ? Math.hypot(a.x - b.x, a.y - b.y) <= 0.001 : !a === !b;
  /** One look at the frozen page, beforePaint: right after a write. False when a box is past the cap or moved unseen. */
  const sampleMotion = (geom: MaskGeometry, beforePaint: boolean): boolean => {
    const from = captureFrozen;
    if (
      from === null || geom.failures > 0 || Math.abs(from.dpr - geom.dpr) > 0.01 || from.scrollX !== geom.scrollX || from.scrollY !== geom.scrollY || JSON.stringify(from.pinch) !== JSON.stringify(geom.pinch) ||
      Math.abs(from.viewportWidth - geom.viewportWidth) > 0.5 || Math.abs(from.viewportHeight - geom.viewportHeight) > 0.5 ||
      from.rects.length !== geom.rects.length || from.hiddenOwners !== geom.hiddenOwners ||
      Object.keys(from.childFrameRects).length !== Object.keys(geom.childFrameRects).length
    ) return false;
    const allowed = (start: RedactionRect | undefined, last: RedactionRect | undefined, now: RedactionRect): boolean =>
      edgeDrift(start, now) <= MAX_DRIFT_PX && edgeDrift(last, now) <= (beforePaint ? Infinity : 0.5);
    if (!geom.rects.every((rect, i) => allowed(from.rects[i], watch.last.rects[i], rect))) return false;
    // An iframe that was turned, mirrored or scaled for a moment can have the same box as before.
    if (!Object.entries(geom.childFrameRects).every(([id, rect]) => sameScale(from.childFrameScale[id], geom.childFrameScale[id]) && allowed(from.childFrameRects[id], watch.last.childFrameRects[id], rect))) return false;
    addToSweep(geom);
    if (beforePaint) {
      watch.last = geom;
      if (!pauseUnpainted()) return false;
    }
    return animationsClean();
  };

  const isHiddenEmptyField = (el: Element, val: string): boolean => {
    if (val !== "" || !(el instanceof HTMLInputElement || el instanceof HTMLTextAreaElement) || typeof getComputedStyle !== "function") return false;
    try {
      const selfVis = String(getComputedStyle(el)?.visibility ?? "").trim().toLowerCase();
      if (selfVis === "hidden" || selfVis === "collapse") return true;
      for (let cur: Element | null = el, hops = 0; cur && hops < 64; hops += 1) {
        const cs = getComputedStyle(cur);
        if (String(cs?.display ?? "").trim().toLowerCase() === "none") return true;
        const op = String(cs?.opacity ?? "").trim();
        if (op !== "" && parseFloat(op) === 0) return true;
        cur = cur.parentElement ?? (cur.parentNode instanceof ShadowRoot ? cur.parentNode.host : null);
      }
      const vp = viewportSize();
      const box = elementRect(el, vp.width, vp.height);
      return !box.failed && box.rect === null;
    } catch { return false; }
  };
  const revalidateShownFields = () => {
    for (const [element, value] of [...shownValues]) {
      if (!shownElements.has(element)) continue;
      const cur = valueOf(element);
      if (cur !== value && !isLive && notes?.valueIsNoted(element)) { shownValues.set(element, cur); continue; }
      if (cur !== value || (hiddenEmptyShown.has(element) && !isHiddenEmptyField(element, cur))) {
        unshow(element);
        if (!isLive && captureFrozen !== null) domMutatedSinceFreeze = true;
      }
    }
  };
  const syncOverlay = (): boolean => {
    if (!isLive) return true;
    revalidateShownFields();
    if (!ensureOverlay() || !overlayLayer) return false;
    const { rects, failures } = collectMaskGeometry();
    if (failures > 0) return false;
    while (overlayBoxes.length < rects.length) {
      const box = Object.assign(document.createElement("div"), { className: "b" });
      overlayLayer.appendChild(box);
      overlayBoxes.push(box);
    }
    for (const [i, box] of overlayBoxes.entries()) {
      const r = rects[i];
      if (r) Object.assign(box.style, { left: r.x + "px", top: r.y + "px", width: r.width + "px", height: r.height + "px" });
      box.style.display = r ? "block" : "none";
    }
    return true;
  };

  const labelTextOf = (element: Element): string | null => {
    const parts: string[] = [];
    const add = (label: Element | null) => {
      const t = (label?.textContent ?? "").replace(/\s+/g, " ").trim();
      if (t) parts.push(t);
    };
    for (const label of Array.from((element as HTMLInputElement).labels ?? [])) add(label);
    const parentLabel = typeof element.closest === "function" ? element.closest("label") : null;
    if (parentLabel && !parts.includes((parentLabel.textContent ?? "").replace(/\s+/g, " ").trim())) add(parentLabel);
    return parts.length > 0 ? parts.join(" ") : null;
  };
  const fieldSnapshot = (element: Element): string =>
    [
      fieldTypeOf(element) ?? "", element.getAttribute("autocomplete") ?? "", element.getAttribute("name") ?? "", element.id,
      element.getAttribute("aria-label") ?? "", element.getAttribute("placeholder") ?? "", element.getAttribute("title") ?? "",
      labelTextOf(element) ?? "", hasTextSecurityMask(element) ? "1" : "0",
      isHiddenEmptyField(element, valueOf(element)) ? "1" : "0", valueOf(element),
    ].join("\u0000");
  /** What main decides about a field from. */
  const describeField = (element: Element, index: number, value: string, hiddenEmpty: boolean) => ({
    index, type: fieldTypeOf(element), autocomplete: element.getAttribute("autocomplete"),
    name: element.getAttribute("name"), id: element.id || null,
    ariaLabel: element.getAttribute("aria-label"), placeholder: element.getAttribute("placeholder"),
    title: element.getAttribute("title"), label: labelTextOf(element), value,
    ...(hasTextSecurityMask(element) ? { maskedByCss: true } : {}), ...(hiddenEmpty ? { hiddenEmpty: true } : {}),
  });
  const notes = changes?.({
    FIELDS, OWNERS, knownRoots, shownElements, shownOwners, hiddenEmptyShown, shownWhileEmpty, maskedTextNodes, maskedElements, maskAllText: () => maskAllTextFlag,
    all, allFields, isField, isContentEditableEl, isSkippedElement, isNodeInsideSkipped, hasTextSecurityMask, blockContainerOf, eachTextWithSep, watchRoot: (root) => { addRoot(root, true); }, valueOf,
    describeField: (element, index) => describeField(element, index, valueOf(element), hiddenEmptyShown.has(element)),
  });
  const generated = readGenerated?.({
    roots, inlineDisplays: INLINE_DISPLAYS, isSkippedElement, blockContainerOf, judges: () => !isLive && notes !== undefined && !notes.hides(),
    onMask: (drawnWith) => { for (const text of drawnWith) maskText(text); if (!isLive) { notes?.setHides(); if (captureFrozen !== null) domMutatedSinceFreeze = true; } },
  });
  const masksAnything = (): boolean => (notes?.masksAnything() ?? true) || generated?.masksAnything() === true;
  const textsUnder = (element: Element): string[] => {
    const found: string[] = [];
    eachTextOf(element, (text) => { found.push(text.nodeValue ?? ""); });
    return found;
  };
  const liveTextSnapshot = (element: Element): { readonly found: string[]; readonly groupTexts?: LiveTextGroupSegment[]; readonly snapshot: string } => {
    const found = textsUnder(element);
    const block = blockContainerOf(element) ?? element;
    const segs: LiveTextGroupSegment[] = [];
    eachTextWithSep(block, (text, leadingSep) => {
      const own = typeof element.contains === "function" ? element.contains(text) : text.parentNode === element;
      segs.push({ text: text.nodeValue ?? "", ...(leadingSep ? { leadingSep } : {}), ...(own ? { own: true } : {}) });
    });
    const groupTexts = generated?.runIn(block, element) ?? (segs.length >= 2 ? segs : undefined);
    const groupSnap = groupTexts ? groupTexts.map((s) => (s.leadingSep ?? "") + s.text).join("\u0001") : "";
    const snapshot = (hasTextSecurityMask(element) ? "1\u0000" : "0\u0000") + found.join("\u0000") + "\u0002" + groupSnap;
    return { found, ...(groupTexts ? { groupTexts } : {}), snapshot };
  };
  const onViewportEvent = (event: Event) => {
    if (isLive) syncOverlay();
    else if (captureFrozen !== null) {
      // CDP temporarily expands the surface during a document clip. Verify
      // the mask geometry on both resize events. A scroll still voids it.
      if (documentSize && event.type === "resize") {
        try { lookAtFrozen(true); } catch { animDriftedSinceFreeze = true; }
      } else animDriftedSinceFreeze = true;
    }
  };
  const onTopLayerEvent = () => { if (isLive) syncOverlay(); };
  if (typeof window !== "undefined" && typeof window.addEventListener === "function") {
    window.addEventListener("scroll", onViewportEvent, true);
    window.addEventListener("resize", onViewportEvent, true);
  }
  if (isLive && typeof document.addEventListener === "function") {
    document.addEventListener("beforetoggle", onTopLayerEvent, true);
    document.addEventListener("toggle", onTopLayerEvent, true);
  }

  const trackOwner = (element: unknown, frameId?: string): element is Element => {
    if (!(element instanceof Element) || !element.matches(OWNERS)) return false;
    if (typeof frameId === "string" && frameId.length > 0) ownerByFrameId.set(frameId, element);
    return true;
  };
  const hold = () => {
    if (!isLive || holdFrame !== 0) return;
    const tick = () => {
      holdFrame = requestAnimationFrame(tick);
      revalidateShownFields();
      syncOverlay();
    };
    holdFrame = requestAnimationFrame(tick);
  };

  addRoot(document); notes?.begin();
  if (isLive) { ensureOverlay(); syncOverlay(); hold(); }
  scope[key] = {
    addRoot,
    adopt: (root: unknown): AdoptResult => {
      if (!(root instanceof Document) && !(root instanceof ShadowRoot)) return "failed";
      if (roots.has(root)) return "kept";
      const hooked = Array.isArray(root.adoptedStyleSheets) && root.adoptedStyleSheets.some(isOurs);
      addRoot(root);
      eachText(root, (text) => maskText(text));
      dropPendingSheet(root);
      if (isLive) syncOverlay();
      return hooked ? "added" : "bare";
    },
    sheets: (): { readonly mask: string; readonly pending: string } => ({ mask: maskCss, pending: pendingCss }),
    liveCandidates: (budget: number): LiveCandidates => {
      liveFields = []; liveFieldSnapshots = []; liveFieldHiddenEmpty = []; liveTexts = []; liveTextSnapshots = [];
      const encoder = new TextEncoder();
      let used = 0;
      const fieldCandidates: LiveFieldCandidate[] = [];
      for (const element of allFields()) {
        if (shownElements.has(element)) continue;
        const snapshot = fieldSnapshot(element);
        if (declined.get(element) === snapshot) continue;
        const value = valueOf(element);
        used += encoder.encode(value).length;
        if (used > budget) break;
        const hiddenEmpty = isHiddenEmptyField(element, value);
        fieldCandidates.push(describeField(element, liveFields.length, value, hiddenEmpty));
        liveFields.push(element); liveFieldSnapshots.push(snapshot); liveFieldHiddenEmpty.push(hiddenEmpty);
      }
      const textCandidates: LiveTextCandidate[] = [];
      for (const element of maskedElements) {
        if (used > budget) break;
        if (!element.isConnected) continue;
        const { found, groupTexts, snapshot } = liveTextSnapshot(element);
        if (declined.get(element) === snapshot) continue;
        used += encoder.encode(snapshot).length;
        if (used > budget) break;
        const maskedByCss = hasTextSecurityMask(element);
        textCandidates.push({
          index: liveTexts.length, texts: found, ...(groupTexts ? { groupTexts } : {}), ...(maskedByCss ? { maskedByCss: true } : {}),
        });
        liveTexts.push(element); liveTextSnapshots.push(snapshot);
      }
      return { fields: fieldCandidates, texts: [...textCandidates, ...(generated?.candidates(liveTexts.length, budget) ?? [])] };
    },
    clear: (decision: LiveDecision): boolean => {
      const show = new Set(decision.show), unmask = new Set(decision.unmask);
      liveFields.forEach((element, index) => { const snapshot = fieldSnapshot(element);
        if (snapshot !== liveFieldSnapshots[index] || shownElements.has(element)) return;
        if (!show.has(index)) { declined.set(element, snapshot); return; }
        declined.delete(element);
        if (liveFieldHiddenEmpty[index] === true) {
          if (!isHiddenEmptyField(element, valueOf(element))) return;
          hiddenEmptyShown.add(element);
        } else { hiddenEmptyShown.delete(element); }
        shownElements.add(element);
        shownValues.set(element, valueOf(element));
      });
      liveTexts.forEach((element, index) => {
        const { snapshot } = liveTextSnapshot(element);
        if (snapshot !== liveTextSnapshots[index] || !maskedElements.has(element)) return;
        if (!unmask.has(index)) { declined.set(element, snapshot); return; }
        declined.delete(element);
        maskedElements.delete(element);
        eachText(element, (text) => { maskedTextNodes.delete(text); });
      });
      generated?.clear(unmask);
      liveFields = []; liveTexts = [];
      if (isLive) syncOverlay();
      return true;
    },
    collect: (budget: number): CollectedFrame => {
      fields = allFields();
      fieldValues = fields.map(valueOf); fieldSnapshots = isLive ? [] : fields.map(fieldSnapshot);
      fieldHiddenEmpty = fields.map((el, i) => isHiddenEmptyField(el, fieldValues[i] ?? ""));
      texts = [];
      if (!isLive) { onMutations(observer.takeRecords?.() ?? []); phase = "collected"; }
      const collected: CollectedText[] = [];
      const encoder = new TextEncoder();
      let used = 0, overflow = false, groupId = 0, prevBlock: Node | null = null;
      for (const root of roots) {
        prevBlock = null;
        eachTextWithSep(root, (text, leadingSep, block) => {
          const value = text.nodeValue ?? "";
          const size = encoder.encode(value).length + leadingSep.length;
          if (used + size > budget) { overflow = true; return false; }
          used += size;
          if (block !== prevBlock) { groupId += 1; prevBlock = block; }
          const parentEl = text.parentElement ?? (text.parentNode instanceof ShadowRoot ? text.parentNode.host : null);
          const maskedByCss = hasTextSecurityMask(parentEl);
          collected.push({
            index: texts.length, text: value, groupId, ...(leadingSep ? { leadingSep } : {}), ...(maskedByCss ? { maskedByCss: true } : {}),
          });
          texts.push(text);
          return true;
        });
        if (overflow) break;
      }
      for (const { item, node } of generated?.readAll() ?? []) {
        used += encoder.encode(item.text).length;
        if (used > budget) { overflow = true; break; }
        collected.push({ ...item, index: texts.length }); texts.push(node);
      }
      let sharesOpaqueOrigin = false;
      if (globalThis.origin === "null") {
        // Two serialized "null" origins alone do not establish document access.
        try { sharesOpaqueOrigin = !!globalThis.top?.document && !!globalThis.parent.document; } catch { /* foreign */ }
      }
      return {
        ...(sharesOpaqueOrigin ? { sharesOpaqueOrigin } : {}),
        fields: fields.map((element, index) => describeField(element, index, fieldValues[index] ?? "", fieldHiddenEmpty[index] === true)),
        texts: collected, used, overflow, origin: globalThis.origin,
      };
    },
    apply: (decision: FrameDecision, remask = false): boolean => {
      captureFrozen = null; domMutatedSinceFreeze = false; phase = "decided";
      const plain = new Set(decision.plain ?? []);
      if (remask) {
        const showSet = new Set(decision.show);
        fields.forEach((element, index) => {
          if (!showSet.has(index)) { shownElements.delete(element); shownValues.delete(element); hiddenEmptyShown.delete(element); }
        });
        declined = new WeakMap();
      }
      for (const index of decision.show) {
        const element = fields[index];
        if (!element || changedFields.has(element) || valueOf(element) !== fieldValues[index]) continue;
        if (!isLive && fieldSnapshot(element) !== fieldSnapshots[index]) continue;
        if (fieldHiddenEmpty[index] === true && !plain.has(index)) {
          if (!isHiddenEmptyField(element, valueOf(element))) continue;
          hiddenEmptyShown.add(element);
        } else { hiddenEmptyShown.delete(element); }
        shownElements.add(element); if (decision.whileEmpty?.includes(index)) shownWhileEmpty.add(element);
        shownValues.set(element, fieldValues[index] ?? "");
      }
      const hosts = new Set<Element>();
      for (const index of decision.mask) { const node = texts[index]; if (node instanceof Element) hosts.add(node); else if (node) maskText(node); }
      generated?.decide(hosts, decision.maskAllText);
      // A masked field that is gone by now may come back as plain text.
      if (decision.mask.length > 0 || fields.some((el, index) => !el.isConnected && !decision.show.includes(index))) notes?.setHides();
      if (decision.maskAllText) {
        maskAllTextFlag = true;
        for (const root of roots) eachText(root, (text) => maskText(text));
      }
      notes?.checkSeenFields((el) => shownElements.has(el) && valueOf(el) !== "");
      if (notes) maskChanges(notes.settleEarly());
      if (isLive) { ensureOverlayTopmost(true); syncOverlay(); } else thaw();
      return true;
    },
    trackOwner,
    showOwner: (element: unknown, frameId?: string): boolean => {
      if (!trackOwner(element, frameId)) return false;
      thaw();
      shownOwners.add(element);
      if (isLive) { ensureOverlayTopmost(true); syncOverlay(); }
      return true;
    },
    verify: (): FrameVerification => {
      const pending = observer.takeRecords?.() ?? [];
      if (pending.length > 0) onMutations(pending);
      pruneDisconnectedRoots();
      revalidateShownFields();
      if (!isLive && phase === "decided" && !notes?.hides()) notes?.readAgain();
      generated?.look();
      if (!isLive && captureFrozen === null) freezeAnimations();
      const geom = collectMaskGeometry();
      let failures = geom.failures, drifted = false;
      if (!isLive) {
        if (captureFrozen === null) {
          domMutatedSinceFreeze = false; animDriftedSinceFreeze = false;
          captureFrozen = geom; maskedAtFreeze = masksAnything();
          watch = { swept: [...geom.rects], owners: {}, last: geom };
          addToSweep(geom);
          if (typeof requestAnimationFrame === "function" && captureWatchFrame === 0) {
            const watchTick = () => {
              if (captureFrozen === null) { captureWatchFrame = 0; return; }
              lookAtFrozen(typeof ResizeObserver !== "function");
              watchPaint();
              captureWatchFrame = requestAnimationFrame(watchTick);
            };
            captureWatchFrame = requestAnimationFrame(watchTick);
          }
        } else {
          drifted = animDriftedSinceFreeze || (failures === 0 && !sampleMotion(geom, false));
          if (domMutatedSinceFreeze || (drifted && (maskedAtFreeze || masksAnything()))) failures += 1;
        }
      } else {
        if (!syncOverlay() || !overlayHost || !overlayHost.isConnected) failures += 1;
        else {
          const others = otherTopLayerElements();
          if (
            geom.rects.length > 0 && others.length > 0 &&
            (!isOverlayInTopLayer() || topLayerPromotionFailed || others.some((el) => !knownTopLayer.has(el)))
          ) failures += 1;
          try {
            const cs = getComputedStyle(overlayHost);
            if (cs.display === "none" || cs.visibility === "hidden" || cs.opacity === "0") failures += 1;
          } catch { failures += 1; }
        }
      }
      return {
        ok: failures === 0, forced: 0, failures, rects: geom.rects, childFrameRects: geom.childFrameRects,
        dpr: geom.dpr, viewportWidth: geom.viewportWidth, viewportHeight: geom.viewportHeight,
        hiddenOwners: geom.hiddenOwners,
        ...(isLive ? {} : {
          sweptRects: watch.swept, childFrameDrift: ownerReach(geom.childFrameRects), drifted, masked: maskedAtFreeze || masksAnything(), hides: notes?.hides() ?? true, couldTakeSecret: notes?.couldTakeSecret() ?? true,
          ...(notes && (notes.changed.texts.length || notes.changed.fields.length || generated?.changed().length)
            ? { changed: { fields: notes.changed.fields, texts: [...notes.changed.texts, ...(generated?.changed() ?? [])].map((text, index) => ({ ...text, index })) } } : {}),
          ...(notes?.takenOut.size ? { takenOut: notes.takenOut.size } : {}), ...(notes?.earlyOut() ? { early: notes.earlyOut()?.size ?? 0 } : {}),
          childFrameScale: geom.childFrameScale, ...(geom.pinch ? { pinch: geom.pinch } : {}),
        }),
      };
    },
    painted,
    /** The elements verify() counted, once: those taken out since the decision, or before it (early). */
    takeOut: (early?: boolean): Element[] => { const from = early ? notes?.earlyOut() : notes?.takenOut, taken = [...(from ?? [])]; from?.clear(); return taken; },
    maskEarly: (): boolean => { maskChanges(notes?.dropEarly() ?? []); thaw(); return true; },
    cleanup: (): boolean => {
      if (holdFrame !== 0) cancelAnimationFrame(holdFrame);
      holdFrame = 0; thaw();
      knownTopLayer.clear(); topLayerPromotionFailed = false;
      if (typeof window !== "undefined" && typeof window.removeEventListener === "function") {
        window.removeEventListener("scroll", onViewportEvent, true); window.removeEventListener("resize", onViewportEvent, true);
      }
      if (isLive && typeof document.removeEventListener === "function") {
        document.removeEventListener("beforetoggle", onTopLayerEvent, true); document.removeEventListener("toggle", onTopLayerEvent, true);
      }
      observer.disconnect();
      for (const root of [...roots]) leaveRoot(root);
      if (overlayHost && overlayHost.parentNode) overlayHost.parentNode.removeChild(overlayHost);
      overlayHost = null; overlayShadow = null; overlayLayer = null; overlayBoxes.length = 0;
      ownerByFrameId.clear(); maskedTextNodes.clear(); maskedElements.clear(); shownValues.clear();
      delete scope[key];
      return true;
    },
  };
  return true;
}
