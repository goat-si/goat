// Scrollbars show on hover or while scrolling (docs/lanes/goat2_ts_overlay_scrollbars.md, owner 2026-12-05). app.css
// hides the bars the app already draws while a scroll container carries neither mark this module sets:
// - data-goat2-scroll-hover on every scroll container that holds the pointer (the container and its scrolling
//   ancestors). An attribute rather than CSS :hover because Chromium does not repaint a ::-webkit-scrollbar-thumb
//   when only :hover changes (GOAT 1 index.css:2193-2196 @ 916b5ccc1b2), and only scroll containers get it, so moving
//   over rows restyles nothing.
// - data-goat2-scrolling on the element that scrolled, until SCROLLBAR_HIDE_DELAY_MS after its last scroll event, so
//   wheel, trackpad, thumb drags, keyboard scrolling and scrollIntoView show the bar even with the pointer elsewhere.
//   The terminal scrolls its canvas without scroll events; its scrollback keys (v1 terminal/ghostty/surface.ts:1014-1036)
//   mark the terminal's mount the same way.

export const SCROLL_HOVER_ATTRIBUTE = "data-goat2-scroll-hover";
export const SCROLLING_ATTRIBUTE = "data-goat2-scrolling";
/** How long the bar stays after the last scroll event (macOS overlay scrollbars wait about as long). */
export const SCROLLBAR_HIDE_DELAY_MS = 800;

const SCROLLING_OVERFLOW = new Set(["auto", "scroll", "overlay"]);
const TERMINAL_INPUT_CLASS = "goat-ghostty-input";

/** The terminal's scrollback keys: Shift+PageUp/PageDown, Shift+primary modifier+Home/End. */
function isTerminalScrollKey(event: KeyboardEvent): boolean {
  if (!event.shiftKey || event.altKey) return false;
  if (event.key === "PageUp" || event.key === "PageDown") return !event.ctrlKey && !event.metaKey;
  return (event.key === "Home" || event.key === "End") && (event.ctrlKey || event.metaKey);
}

/** Installs the document listeners once; returns a function that removes them and every mark it set. */
export function installOverlayScrollbars(doc: Document = document, hideDelayMs = SCROLLBAR_HIDE_DELAY_MS): () => void {
  const view = doc.defaultView;
  if (!view) return () => {};
  const hideTimers = new Map<Element, number>();
  // Per element: whether it scrolls, and the class/style it had when that was read. Overflow is read again (computed
  // style only, no layout) after either attribute changed.
  const overflowCache = new WeakMap<Element, { key: string; scrolls: boolean }>();
  let hovered: Element[] = [];

  const scrolls = (el: Element): boolean => {
    const key = `${el.getAttribute("class") ?? ""}|${el.getAttribute("style") ?? ""}`;
    const cached = overflowCache.get(el);
    if (cached?.key === key) return cached.scrolls;
    const style = view.getComputedStyle(el);
    const result = SCROLLING_OVERFLOW.has(style.overflowY) || SCROLLING_OVERFLOW.has(style.overflowX);
    overflowCache.set(el, { key, scrolls: result });
    return result;
  };
  const setHovered = (next: Element[]) => {
    for (const el of hovered) if (!next.includes(el)) el.removeAttribute(SCROLL_HOVER_ATTRIBUTE);
    for (const el of next) if (!el.hasAttribute(SCROLL_HOVER_ATTRIBUTE)) el.setAttribute(SCROLL_HOVER_ATTRIBUTE, "");
    hovered = next;
  };
  const onPointerOver = (event: Event) => {
    const next: Element[] = [];
    for (let el = event.target instanceof view.Element ? event.target : null; el; el = el.parentElement) {
      if (scrolls(el)) next.push(el);
    }
    setHovered(next);
  };
  // The pointer left the window (relatedTarget null): nothing holds it any more.
  const onPointerOut = (event: Event) => {
    if ((event as PointerEvent).relatedTarget === null) setHovered([]);
  };
  const markScrolling = (target: Element) => {
    if (!target.hasAttribute(SCROLLING_ATTRIBUTE)) target.setAttribute(SCROLLING_ATTRIBUTE, "");
    const pending = hideTimers.get(target);
    if (pending !== undefined) view.clearTimeout(pending);
    hideTimers.set(target, view.setTimeout(() => {
      hideTimers.delete(target);
      target.removeAttribute(SCROLLING_ATTRIBUTE);
    }, hideDelayMs));
  };
  const onScroll = (event: Event) => {
    const target = event.target === doc ? doc.scrollingElement : event.target;
    if (target instanceof view.Element) markScrolling(target);
  };
  const onKeyDown = (event: Event) => {
    const target = event.target;
    if (!(target instanceof view.Element) || !target.classList.contains(TERMINAL_INPUT_CLASS)) return;
    if (isTerminalScrollKey(event as KeyboardEvent) && target.parentElement) markScrolling(target.parentElement);
  };

  const options = { capture: true, passive: true } as const;
  doc.addEventListener("pointerover", onPointerOver, options);
  doc.addEventListener("pointerout", onPointerOut, options);
  doc.addEventListener("scroll", onScroll, options);
  doc.addEventListener("keydown", onKeyDown, options);
  return () => {
    doc.removeEventListener("pointerover", onPointerOver, options);
    doc.removeEventListener("pointerout", onPointerOut, options);
    doc.removeEventListener("scroll", onScroll, options);
    doc.removeEventListener("keydown", onKeyDown, options);
    for (const [el, timer] of hideTimers) {
      view.clearTimeout(timer);
      el.removeAttribute(SCROLLING_ATTRIBUTE);
    }
    hideTimers.clear();
    setHovered([]);
  };
}
