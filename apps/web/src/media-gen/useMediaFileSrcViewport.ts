// Media Studio: "is this element near the viewport?" for many tiles through one IntersectionObserver per scroll root
// (the gallery's .ms-canvas scroller, else the viewport). The root matters: with the implicit root, rootMargin cannot
// reach past an ancestor scroller's clip. Callers get enter/leave callbacks; nothing here uses React effects.

/** How far ahead of the visible area a tile starts loading (about one screen on a laptop). */
export const MEDIA_NEAR_VIEWPORT_MARGIN = "600px 0px";

type NearListener = (near: boolean) => void;

interface RootObserver {
  readonly observer: IntersectionObserver;
  readonly listeners: Map<Element, NearListener>;
}

const VIEWPORT_ROOT = {};
const byRoot = new WeakMap<object, RootObserver>();

function rootFor(element: Element): Element | null {
  return element.closest(".ms-canvas");
}

function observerFor(root: Element | null): RootObserver | null {
  if (typeof IntersectionObserver === "undefined") return null;
  const slot = root ?? VIEWPORT_ROOT;
  const existing = byRoot.get(slot);
  if (existing) return existing;
  const listeners = new Map<Element, NearListener>();
  const observer = new IntersectionObserver(
    (records) => {
      for (const record of records) listeners.get(record.target)?.(record.isIntersecting);
    },
    { root, rootMargin: MEDIA_NEAR_VIEWPORT_MARGIN },
  );
  const created: RootObserver = { observer, listeners };
  byRoot.set(slot, created);
  return created;
}

/**
 * Calls `listener(true)` when the element comes within the margin of its scroll root and `listener(false)` when it
 * leaves. Without IntersectionObserver (old engines) it reports near at once. Returns the unobserve function.
 */
export function observeNearViewport(element: Element, listener: NearListener): () => void {
  const entry = observerFor(rootFor(element));
  if (!entry) {
    listener(true);
    return () => undefined;
  }
  entry.listeners.set(element, listener);
  entry.observer.observe(element);
  return () => {
    entry.listeners.delete(element);
    entry.observer.unobserve(element);
  };
}
