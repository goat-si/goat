// Overlay scrollbars (docs/lanes/goat2_ts_overlay_scrollbars.md). app.css keeps every scroll container's thumb
// transparent until the pointer is over the container (:hover) or the container is scrolling. This module supplies the
// "is scrolling" half, which CSS cannot see: one capture listener on the document marks the element that scrolled with
// data-goat2-scrolling and clears the mark SCROLLBAR_HIDE_DELAY_MS after its last scroll event, so wheel, trackpad,
// thumb drags, keyboard scrolling and scrollIntoView all show the thumb and it fades shortly after they stop. It also
// marks scroll containers (data-goat2-scroll-area) the first time the pointer enters them or they scroll, which is
// where app.css puts the fade transition, so no other element's transition list changes.
// GOAT 1 (index.css:2168-2203 @ 916b5ccc1b2) draws an always-on 6px thumb and hides it at rest only for lists that
// opt into its scrollbar-on-hover utility; it has no scroll-time reveal.

export const SCROLLING_ATTRIBUTE = "data-goat2-scrolling";
export const SCROLL_AREA_ATTRIBUTE = "data-goat2-scroll-area";
/** How long the thumb stays after the last scroll event before it fades (macOS overlay scrollbars wait about as long). */
export const SCROLLBAR_HIDE_DELAY_MS = 800;

const SCROLLING_OVERFLOW = new Set(["auto", "scroll", "overlay"]);

/** Installs the document listeners once; returns a function that removes them and every mark it set. */
export function installOverlayScrollbars(doc: Document = document, hideDelayMs = SCROLLBAR_HIDE_DELAY_MS): () => void {
  const view = doc.defaultView;
  if (!view) return () => {};
  const hideTimers = new Map<Element, number>();
  // Last class/style seen per element: overflow is read again only after one of them changed.
  const checked = new WeakMap<Element, string>();

  const markScrollArea = (el: Element) => {
    if (!el.hasAttribute(SCROLL_AREA_ATTRIBUTE)) el.setAttribute(SCROLL_AREA_ATTRIBUTE, "");
  };
  // Walks up from the entered element, reading computed overflow (no layout) only for elements it has not seen with
  // the same class and style attributes, so a container that becomes scrollable later is still found.
  const onPointerOver = (event: Event) => {
    for (let el = event.target instanceof view.Element ? event.target : null; el; el = el.parentElement) {
      if (el.hasAttribute(SCROLL_AREA_ATTRIBUTE)) continue;
      const key = `${el.getAttribute("class") ?? ""}|${el.getAttribute("style") ?? ""}`;
      if (checked.get(el) === key) continue;
      checked.set(el, key);
      const style = view.getComputedStyle(el);
      if (SCROLLING_OVERFLOW.has(style.overflowY) || SCROLLING_OVERFLOW.has(style.overflowX)) markScrollArea(el);
    }
  };
  const onScroll = (event: Event) => {
    const target = event.target === doc ? doc.scrollingElement : event.target;
    if (!(target instanceof view.Element)) return;
    markScrollArea(target);
    if (!target.hasAttribute(SCROLLING_ATTRIBUTE)) target.setAttribute(SCROLLING_ATTRIBUTE, "");
    const pending = hideTimers.get(target);
    if (pending !== undefined) view.clearTimeout(pending);
    hideTimers.set(target, view.setTimeout(() => {
      hideTimers.delete(target);
      target.removeAttribute(SCROLLING_ATTRIBUTE);
    }, hideDelayMs));
  };

  const options = { capture: true, passive: true } as const;
  doc.addEventListener("pointerover", onPointerOver, options);
  doc.addEventListener("scroll", onScroll, options);
  return () => {
    doc.removeEventListener("pointerover", onPointerOver, options);
    doc.removeEventListener("scroll", onScroll, options);
    for (const [el, timer] of hideTimers) {
      view.clearTimeout(timer);
      el.removeAttribute(SCROLLING_ATTRIBUTE);
    }
    hideTimers.clear();
    for (const el of doc.querySelectorAll(`[${SCROLL_AREA_ATTRIBUTE}]`)) el.removeAttribute(SCROLL_AREA_ATTRIBUTE);
  };
}
