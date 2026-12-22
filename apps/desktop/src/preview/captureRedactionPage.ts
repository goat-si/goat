// GOAT 2 (B033 zero-DOM-mutation capture & recording redaction): the part of redaction that runs
// inside one frame, in a CDP isolated world created by CaptureRedaction.ts / RecordingRedaction.ts.
// The page's own scripts never see it (isolated world), and it decides nothing about secrets: main
// reads what it collects, decides with @goat2/secret-redaction and tells it which fields to show
// and which text nodes to mask.
//
// Zero-DOM-mutation invariant (B033): NEVER call setAttribute, removeAttribute, or style.setProperty
// on any node inside <body> or [contenteditable], and NEVER mutate document/shadow adoptedStyleSheets
// for capture-time masking.
// - Capture mode (live !== true): tracks shown/masked elements purely in JS Sets/WeakSets and
//   returns viewport/overflow-clipped CSS DOMRects + DPR + child iframe offsets so host-side code
//   paints opaque #808080 boxes directly onto the captured PNG buffer (fail-closed).
// - Live recording mode (live === true): tracks flagged elements/text ranges in JS Sets/WeakSets
//   and renders opaque #808080 boxes inside a single fixed, pointer-events:none, closed-ShadowRoot
//   overlay attached to document.documentElement, synced on rAF/scroll/resize.

import type { AdoptResult, CollectedField, CollectedFrame, CollectedText, FrameDecision, FrameVerification, LiveCandidates, LiveDecision, LiveFieldCandidate, LiveTextCandidate, LiveTextGroupSegment, RedactionRect } from "./captureRedactionTypes.ts";
export type { AdoptResult, CollectedField, CollectedFrame, CollectedText, FrameDecision, FrameVerification, LiveCandidates, LiveDecision, LiveFieldCandidate, LiveTextCandidate, LiveTextGroupSegment, RedactionRect };

/** Installs the helper as globalThis[key] in the isolated world. Returns true once installed. */
export function captureRedactionPage(
  _showAttribute: string,
  _maskAttribute: string,
  key: string,
  live?: boolean,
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
    try {
      return [...candidate.cssRules].map((rule) => (rule as CSSStyleRule).selectorText ?? "");
    } catch {
      return [];
    }
  };
  const isOurs = (candidate: CSSStyleSheet) => ruleTexts(candidate).some((text) => text.includes(key));
  const isPending = (candidate: CSSStyleSheet) => ruleTexts(candidate).some((text) => text.includes("#" + key + "p"));

  const roots = new Set<Document | ShadowRoot>();
  const shownElements = new WeakSet<Element>();
  const hiddenEmptyShown = new WeakSet<Element>();
  /** The value each shown field had when it was shown: a different value masks it again. */
  const shownValues = new Map<Element, string>();
  const shownOwners = new WeakSet<Element>();
  const ownerByFrameId = new Map<string, Element>();
  const maskedTextNodes = new Set<Text>();
  const maskedElements = new Set<Element>();
  const changedFields = new WeakSet<Element>();
  let maskAllTextFlag = false;
  let fields: Element[] = [];
  let fieldValues: string[] = [];
  let fieldHiddenEmpty: boolean[] = [];
  let texts: Text[] = [];
  let liveFields: Element[] = [];
  let liveFieldSnapshots: string[] = [];
  let liveFieldHiddenEmpty: boolean[] = [];
  let liveTexts: Element[] = [];
  let liveTextSnapshots: string[] = [];
  /** Candidates main kept masked, by their snapshot then: offered again only once they change. */
  let declined = new WeakMap<Element, string>();
  let holdFrame = 0;

  let overlayHost: HTMLDivElement | null = null;
  let overlayShadow: ShadowRoot | null = null;
  let overlayLayer: HTMLDivElement | null = null;
  const overlayBoxes: HTMLDivElement[] = [];
  const knownTopLayer = new Set<Element>();
  let topLayerPromotionFailed = false;
  let captureFrozen: ReturnType<typeof collectMaskGeometry> | null = null;
  let domMutatedSinceFreeze = false;
  let animDriftedSinceFreeze = false;
  let captureWatchFrame = 0;
  // A screenshot tolerates small motion (redactionDrift.ts paints over everywhere a box was): every frame samples the
  // boxes, and motion counts as seen only while the samples come often enough to have missed nothing.
  const MAX_DRIFT_PX = 64, MAX_SAMPLE_GAP_MS = 100;
  let watch = { samples: 0, at: 0, moving: false, swept: [] as RedactionRect[], ownerDrift: {} as Record<string, number>,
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
        knownTopLayer.clear();
        for (const o of others) knownTopLayer.add(o);
        topLayerPromotionFailed = false;
      } catch { topLayerPromotionFailed = true; return false; }
    }
    return others.length === 0 || (isOverlayInTopLayer() && !topLayerPromotionFailed);
  };
  const freezeAnimations = (): void => {
    if (isLive || typeof document.getAnimations !== "function") return;
    try {
      for (const anim of document.getAnimations()) {
        if (anim.playState === "running") { anim.pause(); pausedAnimations.push({ anim, time: anim.currentTime }); }
      }
    } catch { animDriftedSinceFreeze = true; }
  };
  const resumeAnimations = (): void => {
    if (captureWatchFrame !== 0 && typeof cancelAnimationFrame === "function") cancelAnimationFrame(captureWatchFrame);
    captureWatchFrame = 0;
    for (const entry of pausedAnimations) { try { entry.anim.play(); } catch { /* best-effort */ } }
    pausedAnimations = [];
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
      if (typeof (host as { showPopover?: () => void }).showPopover === "function") {
        host.setAttribute("popover", "manual");
      }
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
      overlayHost = host;
      overlayShadow = shadow;
      overlayLayer = layer;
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
  };
  const SKIPPED_PARENTS = new Set(["SCRIPT", "STYLE", "NOSCRIPT", "TEMPLATE", "TEXTAREA", "OPTION", "TITLE", "DESC", "METADATA"]);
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
  const eachTextWithSep = (root: Node, visit: (text: Text, leadingSep: string, block: Node | null) => boolean | void) => {
    const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
    let prevBlock: Node | null = null;
    let pendingSep: string[] = [];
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
    if (!node) return false;
    const el = node instanceof Element ? node : node.parentNode instanceof Element ? node.parentNode : null;
    return el !== null && isSkippedElement(el);
  };

  /** A style or class write can only move what is masked already; any other change could show something new. */
  const noteFrozenMutation = (record: MutationRecord): void => {
    if (isNodeInsideSkipped(record.target)) return;
    const restyled = record.type === "attributes" && (record.attributeName === "style" || record.attributeName === "class");
    if (restyled && !shownElements.has(record.target as Element)) watch.moving = true;
    else domMutatedSinceFreeze = true;
  };
  const observer = new MutationObserver((records) => {
    let dirty = false;
    for (const record of records) {
      if (record.target === overlayHost) continue;
      if (!isLive && captureFrozen !== null) noteFrozenMutation(record);
      if (record.type === "characterData") {
        maskText(record.target, true);
        dirty = true;
      } else if (record.type === "childList") {
        for (const added of record.addedNodes) {
          if (added === overlayHost) continue;
          if (!isLive && captureFrozen !== null && !isNodeInsideSkipped(added)) {
            domMutatedSinceFreeze = true;
          }
          if (added.nodeType === Node.TEXT_NODE) {
            maskText(added, true);
            dirty = true;
          } else if (added instanceof Element || added instanceof DocumentFragment) {
            dirty = true;
            eachText(added, (text) => { maskText(text, true); });
          }
        }
      } else if (record.type === "attributes" && record.target instanceof Element) {
        const element = record.target;
        const wasShown = shownElements.has(element);
        if (wasShown) unshow(element);
        if (wasShown || record.attributeName === "open" || record.attributeName === "popover" || record.attributeName === "style" || record.attributeName === "class" || record.attributeName === "hidden") {
          dirty = true;
        }
      }
    }
    if (isLive && dirty) syncOverlay();
  });
  const observed: MutationObserverInit = {
    subtree: true,
    childList: true,
    characterData: true,
    attributes: true,
    attributeFilter: ["value", "type", "autocomplete", "name", "id", "aria-label", "placeholder", "title", "multiple", "size", "style", "class", "hidden", "open", "popover", "contenteditable"],
  };
  const onInput = (event: Event) => {
    const path = typeof event.composedPath === "function" ? event.composedPath() : [];
    const candidates = path.length > 0 ? path : event.target ? [event.target] : [];
    for (const node of candidates) {
      if (node instanceof Element && shownElements.has(node)) {
        unshow(node);
        if (isLive) syncOverlay();
        break;
      }
    }
  };
  const addRoot = (root: Document | ShadowRoot): boolean => {
    if (roots.has(root)) return true;
    if (!(root instanceof Document) && !(root instanceof ShadowRoot)) return false;
    roots.add(root);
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
        if (isLive && Array.isArray(root.adoptedStyleSheets)) {
          root.adoptedStyleSheets = root.adoptedStyleSheets.filter((adopted) => !isPending(adopted));
        }
        roots.delete(root);
      }
    }
    for (const text of [...maskedTextNodes]) {
      if (!text.isConnected) maskedTextNodes.delete(text);
    }
    for (const el of [...maskedElements]) {
      if (!el.isConnected) maskedElements.delete(el);
    }
  };

  const all = (selector: string): Element[] => {
    pruneDisconnectedRoots();
    return [...roots].flatMap((root) => [...root.querySelectorAll(selector)]).filter((el) => el !== overlayHost);
  };
  const allFields = (): Element[] => all(FIELDS).filter((el) => isField(el) || isContentEditableRoot(el));

  const viewportSize = (): { readonly width: number; readonly height: number } => {
    const winW = typeof window !== "undefined" && typeof window.innerWidth === "number" && window.innerWidth > 0 ? window.innerWidth : 0;
    const winH = typeof window !== "undefined" && typeof window.innerHeight === "number" && window.innerHeight > 0 ? window.innerHeight : 0;
    const docW = document.documentElement?.clientWidth ?? 0;
    const docH = document.documentElement?.clientHeight ?? 0;
    return { width: winW > 0 ? winW : docW > 0 ? docW : 1280, height: winH > 0 ? winH : docH > 0 ? docH : 720 };
  };
  const isClipOverflow = (val: string | undefined): boolean =>
    val === "hidden" || val === "scroll" || val === "auto" || val === "clip";
  const clipRectToAncestors = (
    raw: { readonly left: number; readonly top: number; readonly right: number; readonly bottom: number },
    startElement: Element | null, vw: number, vh: number,
  ): RedactionRect | null => {
    let { left, top, right, bottom } = raw;
    if (!Number.isFinite(left) || !Number.isFinite(top) || !Number.isFinite(right) || !Number.isFinite(bottom)) return null;
    left = Math.max(0, left); top = Math.max(0, top); right = Math.min(vw, right); bottom = Math.min(vh, bottom);
    if (right <= left || bottom <= top) return null;
    for (let cur: Element | null = startElement, hops = 0; cur && hops < 64; hops += 1) {
      cur = cur.parentElement ?? (cur.parentNode instanceof ShadowRoot ? cur.parentNode.host : null);
      if (!cur || cur === document.documentElement) break;
      try {
        const cs = getComputedStyle(cur);
        if ((isClipOverflow(cs.overflowX) || isClipOverflow(cs.overflowY) || isClipOverflow(cs.overflow)) && typeof cur.getBoundingClientRect === "function") {
          const cr = cur.getBoundingClientRect();
          if (Number.isFinite(cr.left) && Number.isFinite(cr.top) && Number.isFinite(cr.right) && Number.isFinite(cr.bottom)) {
            left = Math.max(left, cr.left); top = Math.max(top, cr.top); right = Math.min(right, cr.right); bottom = Math.min(bottom, cr.bottom);
            if (right <= left || bottom <= top) return null;
          }
        }
      } catch { /* Ignore non-stylable ancestors. */ }
    }
    return right > left && bottom > top ? { x: left, y: top, width: right - left, height: bottom - top } : null;
  };
  const elementRect = (el: Element, vw: number, vh: number): { readonly rect: RedactionRect | null; readonly failed: boolean } => {
    try {
      if (typeof el.getBoundingClientRect === "function") {
        const r = el.getBoundingClientRect();
        if (!Number.isFinite(r.left) || !Number.isFinite(r.top) || !Number.isFinite(r.right) || !Number.isFinite(r.bottom)) return { rect: null, failed: true };
        return { rect: clipRectToAncestors(r, el, vw, vh), failed: false };
      }
      if (typeof el.getClientRects === "function") {
        const r = el.getClientRects()?.[0];
        return { rect: r ? clipRectToAncestors(r, el, vw, vh) : null, failed: false };
      }
      return { rect: null, failed: false };
    } catch { return { rect: null, failed: true }; }
  };

  const textNodeRects = (
    text: Text,
    vw: number,
    vh: number,
  ): { readonly rects: RedactionRect[]; readonly failed: boolean } => {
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
          if (!Number.isFinite(r.left) || !Number.isFinite(r.top) || !Number.isFinite(r.right) || !Number.isFinite(r.bottom)) {
            return { rects: [], failed: true };
          }
          const clipped = clipRectToAncestors(r, ownerEl, vw, vh);
          if (clipped) out.push(clipped);
        }
        return { rects: out, failed: false };
      }
      const res = elementRect(ownerEl, vw, vh);
      return { rects: res.rect ? [res.rect] : [], failed: res.failed };
    } catch {
      return { rects: [], failed: true };
    }
  };

  const collectMaskGeometry = (): {
    readonly rects: RedactionRect[];
    readonly childFrameRects: Record<string, RedactionRect>;
    readonly failures: number;
    readonly viewportWidth: number;
    readonly viewportHeight: number;
    readonly dpr: number;
  } => {
    const vp = viewportSize();
    const dpr =
      typeof window !== "undefined" && typeof window.devicePixelRatio === "number" && window.devicePixelRatio > 0
        ? window.devicePixelRatio
        : 1;
    const rects: RedactionRect[] = [];
    let failures = 0;

    for (const element of allFields()) {
      if (!element.isConnected || shownElements.has(element)) continue;
      const res = elementRect(element, vp.width, vp.height);
      if (res.failed) failures += 1;
      else if (res.rect) rects.push(res.rect);
    }

    for (const element of all(OWNERS)) {
      if (!element.isConnected || shownOwners.has(element)) continue;
      const res = elementRect(element, vp.width, vp.height);
      if (res.failed) failures += 1;
      else if (res.rect) rects.push(res.rect);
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
        eachText(el, (text) => pushText(text));
        for (const root of roots) {
          if (root instanceof ShadowRoot && root.host === el) {
            eachText(root, (text) => pushText(text));
          }
        }
      }
    }

    const childFrameRects: Record<string, RedactionRect> = {};
    for (const [frameId, owner] of ownerByFrameId) {
      if (!owner.isConnected || !shownOwners.has(owner)) continue;
      try {
        if (typeof owner.getBoundingClientRect !== "function") continue;
        const r = owner.getBoundingClientRect();
        if (!Number.isFinite(r.left) || !Number.isFinite(r.top) || !Number.isFinite(r.right) || !Number.isFinite(r.bottom)) {
          continue;
        }
        let bl = 0;
        let bt = 0;
        let br = 0;
        let bb = 0;
        try {
          const cs = getComputedStyle(owner);
          bl = (parseFloat(cs.borderLeftWidth) || 0) + (parseFloat(cs.paddingLeft) || 0);
          bt = (parseFloat(cs.borderTopWidth) || 0) + (parseFloat(cs.paddingTop) || 0);
          br = (parseFloat(cs.borderRightWidth) || 0) + (parseFloat(cs.paddingRight) || 0);
          bb = (parseFloat(cs.borderBottomWidth) || 0) + (parseFloat(cs.paddingBottom) || 0);
        } catch {
          // Use raw bounding box if computed style is unavailable.
        }
        const x = r.left + bl;
        const y = r.top + bt;
        const width = Math.max(0, r.right - r.left - bl - br);
        const height = Math.max(0, r.bottom - r.top - bt - bb);
        childFrameRects[frameId] = { x, y, width, height };
      } catch {
        // Leave missing so host fails closed if child has sensitive rects.
      }
    }

    return { rects, childFrameRects, failures, viewportWidth: vp.width, viewportHeight: vp.height, dpr };
  };

  const clock = (): number => (typeof performance === "object" ? performance.now() : Number.NaN);
  const edgeDrift = (a: RedactionRect | undefined, b: RedactionRect): number =>
    a === undefined ? Number.NaN : Math.max(
      Math.abs(a.x - b.x), Math.abs(a.y - b.y), Math.abs(a.x + a.width - b.x - b.width), Math.abs(a.y + a.height - b.y - b.height));
  /** One look at the frozen page: false when a box moved further than MAX_DRIFT_PX or moved while nobody looked. */
  const sampleMotion = (geom: ReturnType<typeof collectMaskGeometry>): boolean => {
    const from = captureFrozen;
    if (
      from === null || geom.failures > 0 || Math.abs(from.dpr - geom.dpr) > 0.01 ||
      Math.abs(from.viewportWidth - geom.viewportWidth) > 0.5 || Math.abs(from.viewportHeight - geom.viewportHeight) > 0.5 ||
      from.rects.length !== geom.rects.length ||
      Object.keys(from.childFrameRects).length !== Object.keys(geom.childFrameRects).length
    ) return false;
    let moved = watch.moving;
    for (const [i, rect] of geom.rects.entries()) {
      if (!(edgeDrift(from.rects[i], rect) <= MAX_DRIFT_PX)) return false;
      // Grown by the last step: the box may have overshot between two looks.
      const step = edgeDrift(watch.last.rects[i], rect), swept = watch.swept[i] ?? rect;
      if (step > 0.5) moved = true;
      const x = Math.min(swept.x, rect.x - step), y = Math.min(swept.y, rect.y - step);
      const right = Math.max(swept.x + swept.width, rect.x + rect.width + step), bottom = Math.max(swept.y + swept.height, rect.y + rect.height + step);
      watch.swept[i] = { x, y, width: right - x, height: bottom - y };
    }
    for (const [id, rect] of Object.entries(geom.childFrameRects)) {
      const drift = edgeDrift(from.childFrameRects[id], rect), step = edgeDrift(watch.last.childFrameRects[id], rect);
      if (!(drift <= MAX_DRIFT_PX)) return false;
      if (step > 0.5) moved = true;
      watch.ownerDrift[id] = Math.max(watch.ownerDrift[id] ?? 0, drift + step);
    }
    if (!animationsClean()) {
      moved = true;
      pausedAnimations = pausedAnimations.filter((e) => e.anim.playState === "paused").map((e) => ({ anim: e.anim, time: e.anim.currentTime }));
      freezeAnimations();
    }
    const at = clock(), seen = !moved || (watch.samples > 0 && at - watch.at <= MAX_SAMPLE_GAP_MS);
    watch.at = at; watch.last = geom; watch.moving = false;
    return seen;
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
      const box = document.createElement("div");
      box.className = "b";
      overlayLayer.appendChild(box);
      overlayBoxes.push(box);
    }
    for (let i = 0; i < rects.length; i += 1) {
      const r = rects[i];
      const box = overlayBoxes[i];
      if (!r || !box) continue;
      box.style.left = r.x + "px";
      box.style.top = r.y + "px";
      box.style.width = r.width + "px";
      box.style.height = r.height + "px";
      box.style.display = "block";
    }
    for (let i = rects.length; i < overlayBoxes.length; i += 1) {
      const box = overlayBoxes[i];
      if (box) box.style.display = "none";
    }
    return true;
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
      fieldTypeOf(element) ?? "",
      element.getAttribute("autocomplete") ?? "",
      element.getAttribute("name") ?? "",
      element.id,
      element.getAttribute("aria-label") ?? "",
      element.getAttribute("placeholder") ?? "",
      element.getAttribute("title") ?? "",
      labelTextOf(element) ?? "",
      hasTextSecurityMask(element) ? "1" : "0",
      isHiddenEmptyField(element, valueOf(element)) ? "1" : "0",
      valueOf(element),
    ].join("\u0000");
  const textsUnder = (element: Element): string[] => {
    const found: string[] = [];
    eachText(element, (text) => { found.push(text.nodeValue ?? ""); });
    for (const root of roots)
      if (root instanceof ShadowRoot && root.host === element)
        eachText(root, (text) => { found.push(text.nodeValue ?? ""); });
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
    const groupTexts = segs.length >= 2 ? segs : undefined;
    const groupSnap = groupTexts ? groupTexts.map((s) => (s.leadingSep ?? "") + s.text).join("\u0001") : "";
    const snapshot = (hasTextSecurityMask(element) ? "1\u0000" : "0\u0000") + found.join("\u0000") + "\u0002" + groupSnap;
    return { found, ...(groupTexts ? { groupTexts } : {}), snapshot };
  };
  const onViewportEvent = () => {
    if (isLive) syncOverlay();
    else watch.moving = true;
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

  const hold = () => {
    if (!isLive || holdFrame !== 0) return;
    const tick = () => {
      holdFrame = requestAnimationFrame(tick);
      revalidateShownFields();
      syncOverlay();
    };
    holdFrame = requestAnimationFrame(tick);
  };

  addRoot(document);
  if (isLive) {
    ensureOverlay();
    syncOverlay();
    hold();
  }
  scope[key] = {
    addRoot,
    adopt: (root: unknown): AdoptResult => {
      if (!(root instanceof Document) && !(root instanceof ShadowRoot)) return "failed";
      if (roots.has(root)) return "kept";
      const hooked = Array.isArray(root.adoptedStyleSheets) && root.adoptedStyleSheets.some(isOurs);
      addRoot(root);
      eachText(root, (text) => maskText(text));
      if (Array.isArray(root.adoptedStyleSheets)) {
        root.adoptedStyleSheets = root.adoptedStyleSheets.filter((adopted) => !isPending(adopted));
      }
      if (isLive) syncOverlay();
      return hooked ? "added" : "bare";
    },
    sheets: (): { readonly mask: string; readonly pending: string } => ({ mask: maskCss, pending: pendingCss }),
    liveCandidates: (budget: number): LiveCandidates => {
      liveFields = [];
      liveFieldSnapshots = [];
      liveFieldHiddenEmpty = [];
      liveTexts = [];
      liveTextSnapshots = [];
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
        const maskedByCss = hasTextSecurityMask(element);
        const hiddenEmpty = isHiddenEmptyField(element, value);
        fieldCandidates.push({
          index: liveFields.length,
          type: fieldTypeOf(element),
          autocomplete: element.getAttribute("autocomplete"),
          name: element.getAttribute("name"),
          id: element.id || null,
          ariaLabel: element.getAttribute("aria-label"),
          placeholder: element.getAttribute("placeholder"),
          title: element.getAttribute("title"),
          label: labelTextOf(element),
          value,
          ...(maskedByCss ? { maskedByCss: true } : {}),
          ...(hiddenEmpty ? { hiddenEmpty: true } : {}),
        });
        liveFields.push(element);
        liveFieldSnapshots.push(snapshot);
        liveFieldHiddenEmpty.push(hiddenEmpty);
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
          index: liveTexts.length,
          texts: found,
          ...(groupTexts ? { groupTexts } : {}),
          ...(maskedByCss ? { maskedByCss: true } : {}),
        });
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
      liveFields = [];
      liveTexts = [];
      if (isLive) syncOverlay();
      return true;
    },
    collect: (budget: number): CollectedFrame => {
      fields = allFields();
      fieldValues = fields.map(valueOf);
      fieldHiddenEmpty = fields.map((el, i) => isHiddenEmptyField(el, fieldValues[i] ?? ""));
      texts = [];
      const collected: CollectedText[] = [];
      const encoder = new TextEncoder();
      let used = 0;
      let overflow = false;
      let groupId = 0;
      let prevBlock: Node | null = null;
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
            index: texts.length, text: value, groupId,
            ...(leadingSep ? { leadingSep } : {}),
            ...(maskedByCss ? { maskedByCss: true } : {}),
          });
          texts.push(text);
          return true;
        });
        if (overflow) break;
      }
      return {
        fields: fields.map((element, index) => {
          const maskedByCss = hasTextSecurityMask(element);
          return {
            index, type: fieldTypeOf(element), autocomplete: element.getAttribute("autocomplete"),
            name: element.getAttribute("name"), id: element.id || null,
            ariaLabel: element.getAttribute("aria-label"), placeholder: element.getAttribute("placeholder"),
            title: element.getAttribute("title"), label: labelTextOf(element),
            value: fieldValues[index] ?? "", ...(maskedByCss ? { maskedByCss: true } : {}),
            ...(fieldHiddenEmpty[index] ? { hiddenEmpty: true } : {}),
          };
        }),
        texts: collected, used, overflow,
      };
    },
    apply: (decision: FrameDecision, remask = false): boolean => {
      captureFrozen = null; domMutatedSinceFreeze = false;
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
        if (fieldHiddenEmpty[index] === true) {
          if (!isHiddenEmptyField(element, valueOf(element))) continue;
          hiddenEmptyShown.add(element);
        } else { hiddenEmptyShown.delete(element); }
        shownElements.add(element);
        shownValues.set(element, fieldValues[index] ?? "");
      }
      for (const index of decision.mask) { const text = texts[index]; if (text) maskText(text); }
      if (decision.maskAllText) {
        maskAllTextFlag = true;
        for (const root of roots) eachText(root, (text) => maskText(text));
      }
      if (isLive) { ensureOverlayTopmost(true); syncOverlay(); } else {
        resumeAnimations(); captureFrozen = null; domMutatedSinceFreeze = false;
        animDriftedSinceFreeze = false;
      }
      return true;
    },
    trackOwner: (element: unknown, frameId?: string): boolean => {
      if (!(element instanceof Element) || !element.matches(OWNERS)) return false;
      if (typeof frameId === "string" && frameId.length > 0) ownerByFrameId.set(frameId, element);
      return true;
    },
    showOwner: (element: unknown, frameId?: string): boolean => {
      if (!(element instanceof Element) || !element.matches(OWNERS)) return false;
      resumeAnimations();
      captureFrozen = null;
      domMutatedSinceFreeze = false;
      animDriftedSinceFreeze = false;
      shownOwners.add(element);
      if (typeof frameId === "string" && frameId.length > 0) ownerByFrameId.set(frameId, element);
      if (isLive) { ensureOverlayTopmost(true); syncOverlay(); }
      return true;
    },
    verify: (): FrameVerification => {
      if (typeof observer.takeRecords === "function") {
        const pending = observer.takeRecords();
        if (pending.length > 0 && !isLive && captureFrozen !== null) {
          for (const rec of pending) if (rec.target !== overlayHost) noteFrozenMutation(rec);
        }
      }
      pruneDisconnectedRoots();
      revalidateShownFields();
      if (!isLive && captureFrozen === null) freezeAnimations();
      const geom = collectMaskGeometry();
      let failures = geom.failures;
      if (!isLive) {
        if (captureFrozen === null) {
          domMutatedSinceFreeze = false;
          animDriftedSinceFreeze = false;
          captureFrozen = geom;
          watch = { samples: 0, at: clock(), moving: false, swept: [...geom.rects], ownerDrift: {}, last: geom };
          if (typeof requestAnimationFrame === "function" && captureWatchFrame === 0) {
            const watchTick = () => {
              if (captureFrozen === null) { captureWatchFrame = 0; return; }
              watch.samples += 1;
              if (!sampleMotion(collectMaskGeometry())) animDriftedSinceFreeze = true;
              captureWatchFrame = requestAnimationFrame(watchTick);
            };
            captureWatchFrame = requestAnimationFrame(watchTick);
          }
        } else if (domMutatedSinceFreeze || animDriftedSinceFreeze || (failures === 0 && !sampleMotion(geom))) {
          failures += 1;
        }
      } else {
        if (!syncOverlay() || !overlayHost || !overlayHost.isConnected) {
          failures += 1;
        } else {
          const others = otherTopLayerElements();
          if (
            geom.rects.length > 0 && others.length > 0 &&
            (!isOverlayInTopLayer() || topLayerPromotionFailed || others.some((el) => !knownTopLayer.has(el)))
          ) {
            failures += 1;
          }
          try {
            const cs = getComputedStyle(overlayHost);
            if (cs.display === "none" || cs.visibility === "hidden" || cs.opacity === "0") failures += 1;
          } catch { failures += 1; }
        }
      }
      return {
        ok: failures === 0, forced: 0, failures, rects: geom.rects, childFrameRects: geom.childFrameRects,
        dpr: geom.dpr, viewportWidth: geom.viewportWidth, viewportHeight: geom.viewportHeight,
        ...(isLive ? {} : { sweptRects: watch.swept, childFrameDrift: watch.ownerDrift }),
      };
    },
    cleanup: (): boolean => {
      if (holdFrame !== 0) cancelAnimationFrame(holdFrame);
      holdFrame = 0; resumeAnimations();
      captureFrozen = null; domMutatedSinceFreeze = false; animDriftedSinceFreeze = false;
      knownTopLayer.clear(); topLayerPromotionFailed = false;
      if (typeof window !== "undefined" && typeof window.removeEventListener === "function") {
        window.removeEventListener("scroll", onViewportEvent, true); window.removeEventListener("resize", onViewportEvent, true);
      }
      if (isLive && typeof document.removeEventListener === "function") {
        document.removeEventListener("beforetoggle", onTopLayerEvent, true); document.removeEventListener("toggle", onTopLayerEvent, true);
      }
      observer.disconnect();
      for (const root of roots) {
        root.removeEventListener("input", onInput, true); root.removeEventListener("change", onInput, true);
        if (isLive && Array.isArray(root.adoptedStyleSheets)) root.adoptedStyleSheets = root.adoptedStyleSheets.filter((a) => !isPending(a));
      }
      if (overlayHost && overlayHost.parentNode) overlayHost.parentNode.removeChild(overlayHost);
      overlayHost = null; overlayShadow = null; overlayLayer = null; overlayBoxes.length = 0;
      ownerByFrameId.clear(); maskedTextNodes.clear(); maskedElements.clear(); shownValues.clear(); roots.clear();
      delete scope[key];
      return true;
    },
  };
  return true;
}
