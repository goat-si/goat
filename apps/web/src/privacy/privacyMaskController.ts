// Non-destructive CSS Custom Highlight (`CSS.highlights`) controller for Screen-Share Privacy Mask mode.
// Zero React hooks: attaches via mountPrivacyMask(), lazily loads privacyMaskPatterns.ts ONLY when enabled
// (0 bytes in the entry bundle while OFF), uses StaticRange + WeakMap<Text> cache + rAF coalescing,
// walks light DOM + open shadow roots (with clean shadow stylesheet teardown), and no-ops cleanly
// in environments without CSS.highlights (jsdom / older browsers).
// Note: browser CSS Custom Highlights apply to DOM Text nodes only (not replaced <input>/<textarea> values).
import { getPrivacyMaskEnabled, subscribePrivacyMask } from "./privacyMaskStore.ts";
import type { PrivacyMaskSpan } from "./privacyMaskPatterns.ts";

export const PRIVACY_MASK_HIGHLIGHT_NAME = "goat-privacy-mask";
const MAX_HIGHLIGHT_RANGES = 2_000;
const SHADOW_STYLE_ATTR = "data-goat-privacy-mask-shadow";
const SHADOW_HIGHLIGHT_CSS = `::highlight(${PRIVACY_MASK_HIGHLIGHT_NAME}) { color: transparent; background-color: var(--goat2-privacy-mask-bg, rgba(13, 13, 13, 0.88)); text-decoration-color: transparent; text-shadow: none; }`;

const SKIPPED_TAGS = new Set(["SCRIPT", "STYLE", "NOSCRIPT", "TEMPLATE", "TEXTAREA", "INPUT", "SELECT", "OPTION"]);

type PatternScanner = (text: string) => ReadonlyArray<PrivacyMaskSpan>;
type CachedNodeScan = {
  readonly text: string;
  readonly spans: ReadonlyArray<PrivacyMaskSpan>;
};

let cachedScanner: PatternScanner | null = null;
let scannerPromise: Promise<PatternScanner> | null = null;
const nodeScanCache = new WeakMap<Text, CachedNodeScan>();

function loadScanner(): Promise<PatternScanner> {
  if (cachedScanner) return Promise.resolve(cachedScanner);
  if (!scannerPromise) {
    scannerPromise = import("./privacyMaskPatterns.ts").then(
      (mod) => {
        cachedScanner = mod.findPrivacyMaskSpans;
        return mod.findPrivacyMaskSpans;
      },
      (error: unknown) => {
        scannerPromise = null;
        throw error;
      },
    );
  }
  return scannerPromise;
}

export function isCssHighlightSupported(): boolean {
  return (
    typeof CSS !== "undefined" &&
    "highlights" in CSS &&
    CSS.highlights !== undefined &&
    typeof Highlight !== "undefined"
  );
}

function shouldSkipElement(element: Element): boolean {
  const tag = element.tagName.toUpperCase();
  if (SKIPPED_TAGS.has(tag)) return true;
  if (element.getAttribute("data-privacy-mask-ignore") === "true") return true;
  if (element.getAttribute("aria-hidden") === "true" && tag === "SVG") return true;
  return false;
}

function createHighlightRange(node: Text, start: number, end: number): AbstractRange | null {
  if (start < 0 || end <= start || end > node.data.length) return null;
  if (typeof StaticRange === "function") {
    try {
      return new StaticRange({
        startContainer: node,
        startOffset: start,
        endContainer: node,
        endOffset: end,
      });
    } catch {
      // Fallback to live Range below if StaticRange rejects a detached node.
    }
  }
  const doc = node.ownerDocument;
  if (!doc) return null;
  const range = doc.createRange();
  range.setStart(node, start);
  range.setEnd(node, end);
  return range;
}

function scanTextNode(node: Text, scanner: PatternScanner): ReadonlyArray<PrivacyMaskSpan> {
  const data = node.data;
  if (data.length < 4) return [];
  const cached = nodeScanCache.get(node);
  if (cached && cached.text === data) {
    return cached.spans;
  }
  const spans = scanner(data);
  nodeScanCache.set(node, { text: data, spans });
  return spans;
}

function injectShadowStyle(shadowRoot: ShadowRoot, trackedRoots: Set<ShadowRoot>): void {
  if (trackedRoots.has(shadowRoot)) return;
  trackedRoots.add(shadowRoot);
  if (shadowRoot.querySelector(`style[${SHADOW_STYLE_ATTR}="true"]`)) return;
  const doc = shadowRoot.ownerDocument;
  if (!doc) return;
  const styleEl = doc.createElement("style");
  styleEl.setAttribute(SHADOW_STYLE_ATTR, "true");
  styleEl.textContent = SHADOW_HIGHLIGHT_CSS;
  shadowRoot.appendChild(styleEl);
}

function cleanupShadowStyles(trackedRoots: Set<ShadowRoot>): void {
  for (const shadowRoot of trackedRoots) {
    const styles = shadowRoot.querySelectorAll(`style[${SHADOW_STYLE_ATTR}="true"]`);
    for (const styleEl of styles) {
      styleEl.remove();
    }
  }
  trackedRoots.clear();
}

function collectRangesInSubtree(
  root: Node,
  scanner: PatternScanner,
  out: AbstractRange[],
  trackedShadowRoots: Set<ShadowRoot>,
): void {
  if (out.length >= MAX_HIGHLIGHT_RANGES) return;
  const doc = root.ownerDocument ?? (root instanceof Document ? root : null);
  if (!doc) return;

  const stack: Node[] = [root];
  while (stack.length > 0 && out.length < MAX_HIGHLIGHT_RANGES) {
    const current = stack.pop();
    if (!current) continue;

    if (current.nodeType === Node.TEXT_NODE) {
      const textNode = current as Text;
      const spans = scanTextNode(textNode, scanner);
      for (const span of spans) {
        if (out.length >= MAX_HIGHLIGHT_RANGES) break;
        const range = createHighlightRange(textNode, span.start, span.end);
        if (range) out.push(range);
      }
      continue;
    }

    if (current.nodeType === Node.ELEMENT_NODE) {
      const el = current as Element;
      if (shouldSkipElement(el)) continue;
      if (el.shadowRoot && el.shadowRoot.mode === "open") {
        injectShadowStyle(el.shadowRoot, trackedShadowRoots);
        stack.push(el.shadowRoot);
      }
    }

    const children = current.childNodes;
    for (let i = children.length - 1; i >= 0; i -= 1) {
      const child = children[i];
      if (child) stack.push(child);
    }
  }
}

function clearCssHighlight(trackedShadowRoots: Set<ShadowRoot>): void {
  if (typeof document !== "undefined") {
    delete document.documentElement.dataset.privacyMask;
  }
  cleanupShadowStyles(trackedShadowRoots);
  if (isCssHighlightSupported()) {
    CSS.highlights.delete(PRIVACY_MASK_HIGHLIGHT_NAME);
  }
}

/**
 * Mounts the app-wide Privacy Mask controller (non-React, 0 useEffect).
 * Reacts to preference toggles, cross-tab storage updates, and DOM mutations via rAF coalescing.
 */
export function mountPrivacyMask(root?: Element | null): () => void {
  if (typeof document === "undefined") return () => {};

  let disposed = false;
  let generation = 0;
  let rafId: number | null = null;
  let observer: MutationObserver | null = null;
  const observedShadows = new Set<ShadowRoot>();
  const trackedShadowRoots = new Set<ShadowRoot>();

  const cancelScheduled = () => {
    if (rafId !== null && typeof cancelAnimationFrame === "function") {
      cancelAnimationFrame(rafId);
      rafId = null;
    }
  };

  const stopObserver = () => {
    cancelScheduled();
    if (observer) {
      observer.disconnect();
      observer = null;
    }
    observedShadows.clear();
  };

  const attachShadowObservers = () => {
    for (const shadowRoot of [...trackedShadowRoots]) {
      if (!shadowRoot.host.isConnected) {
        trackedShadowRoots.delete(shadowRoot);
        observedShadows.delete(shadowRoot);
      }
    }
    if (!observer) return;
    for (const shadowRoot of trackedShadowRoots) {
      if (observedShadows.has(shadowRoot)) continue;
      observedShadows.add(shadowRoot);
      observer.observe(shadowRoot, { childList: true, characterData: true, subtree: true });
    }
  };

  const runScan = (expectedGen: number) => {
    if (disposed || expectedGen !== generation || !getPrivacyMaskEnabled()) return;
    const target = root ?? document.body;
    if (!target) return;

    document.documentElement.dataset.privacyMask = "true";
    if (!isCssHighlightSupported()) return;

    void loadScanner().then((scanner) => {
      if (disposed || expectedGen !== generation || !getPrivacyMaskEnabled()) return;
      const ranges: AbstractRange[] = [];
      collectRangesInSubtree(target, scanner, ranges, trackedShadowRoots);
      attachShadowObservers();
      if (ranges.length === 0) {
        CSS.highlights.delete(PRIVACY_MASK_HIGHLIGHT_NAME);
      } else {
        CSS.highlights.set(PRIVACY_MASK_HIGHLIGHT_NAME, new Highlight(...ranges));
      }
    });
  };

  const scheduleScan = () => {
    if (disposed || !getPrivacyMaskEnabled() || rafId !== null) return;
    const expectedGen = generation;
    if (typeof requestAnimationFrame === "function") {
      rafId = requestAnimationFrame(() => {
        rafId = null;
        runScan(expectedGen);
      });
    } else {
      runScan(expectedGen);
    }
  };

  const syncMode = () => {
    generation += 1;
    const currentGen = generation;
    if (!getPrivacyMaskEnabled()) {
      stopObserver();
      clearCssHighlight(trackedShadowRoots);
      return;
    }

    document.documentElement.dataset.privacyMask = "true";
    if (!isCssHighlightSupported()) return;

    const target = root ?? document.body;
    if (target && !observer && typeof MutationObserver !== "undefined") {
      observer = new MutationObserver((records) => {
        // Ignore our own shadow stylesheet injections to prevent observer loops.
        let relevant = false;
        for (const record of records) {
          if (record.type === "characterData") {
            relevant = true;
            break;
          }
          for (const node of record.addedNodes) {
            if (node instanceof Element && node.getAttribute(SHADOW_STYLE_ATTR) === "true") continue;
            relevant = true;
            break;
          }
          if (relevant) break;
          for (const node of record.removedNodes) {
            if (node instanceof Element && node.getAttribute(SHADOW_STYLE_ATTR) === "true") continue;
            relevant = true;
            break;
          }
          if (relevant) break;
        }
        if (relevant) scheduleScan();
      });
      observer.observe(target, { childList: true, characterData: true, subtree: true });
    }
    runScan(currentGen);
  };

  syncMode();
  const unsubscribe = subscribePrivacyMask(syncMode);

  return () => {
    disposed = true;
    generation += 1;
    unsubscribe();
    stopObserver();
    clearCssHighlight(trackedShadowRoots);
  };
}
