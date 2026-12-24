// A long list of equal items that draws only what is on screen, plus the item the keyboard is on. Arrow keys move, Enter
// opens (the item's own button), and the scroll position is remembered by the caller.
import { useRef, useState, type KeyboardEvent, type ReactNode } from "react";
import { flushSync } from "react-dom";
import { observeResize } from "../../lib/observeResize.ts";
import { useStableCallback } from "../../lib/useLatest.ts";
import { holdArrivals, itemAfterKey, itemPlace, itemsGeometry, itemsHeight, itemsInView, scrollToItem, type ItemsLayout } from "./itemsGeometry.ts";

/** Before the element is measured, and where nothing can be (a test's DOM). */
const UNMEASURED = { width: 960, height: 720 };
const READ_AHEAD = 1.5;

/** Where a list was left: kept by the page while an artifact is open in the list's place. */
export interface ItemsPosition {
  scrollTop: number;
  key: string | null;
  /** The choice the place belongs to: another one starts at the top. */
  choice?: string;
}

interface VirtualItemsProps<T extends { readonly key: string }> {
  readonly items: readonly T[];
  readonly layout: ItemsLayout;
  readonly label: string;
  readonly position: ItemsPosition;
  readonly choice: string;
  /** The open item of a list beside it: the list starts there and leaves the remembered place alone. */
  readonly reveal: string | null;
  /** All items the library has, for the reader of one; items holds those loaded. */
  readonly total: number | null;
  /** Placeholders after the items: another page is on its way or can be read. */
  readonly tail: boolean;
  readonly onReachEnd: () => void;
  /** Names the button that shows what arrived above while the person was further down. */
  readonly newLabel: (count: number) => string;
  readonly onItemKey: (item: T, event: KeyboardEvent) => void;
  readonly children: (item: T, current: boolean) => ReactNode;
}

export function VirtualItems<T extends { readonly key: string }>(props: VirtualItemsProps<T>) {
  const { layout } = props;
  const [position] = useState<ItemsPosition>(() => (layout !== "side" && props.position.choice === props.choice ? props.position : { scrollTop: 0, key: props.reveal }));
  /** Writes the place back for the list that replaces this one after an artifact was open. */
  const remember = (change: Partial<ItemsPosition>) => {
    Object.assign(position, change);
    if (layout !== "side") Object.assign(props.position, position, { choice: props.choice });
  };
  const scroller = useRef<HTMLDivElement | null>(null);
  const [box, setBox] = useState(UNMEASURED);
  const [scrollTop, setScrollTop] = useState(position.scrollTop);
  const [currentKey, setCurrentKey] = useState(position.key);
  const geometry = itemsGeometry(layout, box.width);
  // What the list shows, in its order, while the person is below its top. Written anew whenever the items change, so what
  // waits is decided once, for the place on screen at that moment, and waits until the person is back at the top.
  const [seen, setSeen] = useState<{ readonly of: readonly T[]; readonly places: ReadonlyMap<string, number> } | null>(null);
  const top = Math.floor(scrollTop / (geometry.height + geometry.gap)) * geometry.columns;
  const { items, arrived } = holdArrivals(props.items, seen?.places ?? null, top, [currentKey, props.reveal]);
  const shownNow = () => ({ of: props.items, places: new Map(items.map((item, at) => [item.key, at])) });
  if (seen !== null && seen.of !== props.items) setSeen(shownNow());
  const { from, to } = itemsInView(geometry, items.length, scrollTop, box.height);
  const known = items.findIndex((item) => item.key === currentKey);
  const current = known === -1 ? Math.min(from + (from > 0 ? geometry.columns : 0), items.length - 1) : known;
  const tailOf = (columns: number) => (props.tail ? columns * (layout === "grid" ? 1 : 3) : 0);
  const tail = tailOf(geometry.columns);
  const height = itemsHeight(geometry, items.length + tail);

  const readOn = useStableCallback((top: number, viewport: number) => {
    if (props.tail && top + viewport * (1 + READ_AHEAD) >= itemsHeight(itemsGeometry(layout, box.width), items.length)) props.onReachEnd();
  });
  const attach = useStableCallback((element: HTMLDivElement | null) => {
    scroller.current = element;
    if (!element) return;
    let reading: ReturnType<typeof setTimeout> | undefined;
    const measure = () => {
      const width = element.firstElementChild?.clientWidth || UNMEASURED.width;
      const next = { width, height: element.clientHeight || UNMEASURED.height };
      setBox((old) => (old.width === next.width && old.height === next.height ? old : next));
      // After the resize is delivered: a page that arrives at once would resize the list again inside it.
      clearTimeout(reading);
      reading = setTimeout(() => readOn(element.scrollTop, next.height), 0);
    };
    measure();
    const space = element.firstElementChild;
    const measured = itemsGeometry(layout, space?.clientWidth || UNMEASURED.width);
    // The place to go back to may be past the height drawn for the width assumed so far.
    if (space instanceof HTMLElement) space.style.height = String(itemsHeight(measured, items.length + tailOf(measured.columns))) + "px";
    const at = props.reveal ? items.findIndex((item) => item.key === props.reveal) : -1;
    if (at >= 0) {
      element.scrollTop = Math.max(0, itemPlace(measured, at).top - element.clientHeight / 2);
    } else element.scrollTop = position.scrollTop;
    // The space inside grows when a page arrives: the next one may be due without a scroll.
    const stop = observeResize(element.firstElementChild ? [element, element.firstElementChild] : element, measure);
    return () => { stop(); clearTimeout(reading); };
  });
  const onScroll = (element: HTMLDivElement) => {
    const top = element.scrollTop;
    remember({ scrollTop: top });
    const stride = geometry.height + geometry.gap;
    if (Math.floor(top / stride) !== Math.floor(scrollTop / stride) || (top === 0) !== (scrollTop === 0)) setScrollTop(top);
    if (top <= 1) setSeen(null);
    else if (seen === null) setSeen(shownNow());
    readOn(top, element.clientHeight);
  };
  const goTo = (index: number) => {
    const item = items[index];
    const element = scroller.current;
    if (!item || !element) return;
    remember({ key: item.key });
    const top = scrollToItem(geometry, index, element.scrollTop, element.clientHeight || UNMEASURED.height);
    flushSync(() => { setCurrentKey(item.key); setScrollTop(top); });
    element.scrollTop = top;
    element.querySelector<HTMLElement>("[data-library-current] button")?.focus({ preventScroll: true });
  };
  const onKeyDown = (event: KeyboardEvent) => {
    const item = items[current];
    if (event.defaultPrevented || event.metaKey || event.ctrlKey || event.altKey || event.nativeEvent.isComposing || !item) return;
    // A menu or a checkbox inside the item keeps its own keys.
    if (!(event.target instanceof HTMLElement) || !event.target.matches("[data-artifact-row]")) return;
    const next = itemAfterKey(geometry, items.length, current, event.key, box.height);
    if (next === null) { props.onItemKey(item, event); return; }
    event.preventDefault();
    goTo(next);
  };
  const showNew = () => {
    setSeen(null);
    setScrollTop(0);
    if (scroller.current) scroller.current.scrollTop = 0;
  };
  const afterLeave = useStableCallback((index: number) => goTo(Math.min(index, items.length - 1)));
  // An archived or deleted item takes the keyboard with it: the item in its place gets it.
  const onLeave = useStableCallback((element: HTMLElement, index: number) => {
    if (!element.contains(document.activeElement)) return;
    queueMicrotask(() => { if (!element.isConnected && scroller.current) afterLeave(index); });
  });
  const drawn = items.slice(from, to).map((item, i) => ({ item, index: from + i }));
  const kept = items[current];
  if (kept && (current < from || current >= to)) drawn.push({ item: kept, index: current });
  return (
    <div className="library-items" data-layout={layout} data-library-items="" ref={attach} onScroll={(event) => onScroll(event.currentTarget)} onKeyDown={onKeyDown}>
      <ul className="library-items-space" aria-label={props.label} style={{ height }}>
        {drawn.map(({ item, index }) => (
          <li
            key={item.key}
            ref={(element) => (element ? () => onLeave(element, index) : undefined)}
            className="library-item"
            data-library-item={item.key}
            data-library-current={index === current ? "" : undefined}
            aria-posinset={index + 1}
            aria-setsize={props.total === null ? -1 : Math.max(props.total, items.length)}
            style={{ ...itemPlace(geometry, index), width: geometry.width, height: geometry.height }}
            onFocus={() => { remember({ key: item.key }); setCurrentKey(item.key); }}
          >
            {props.children(item, index === current)}
          </li>
        ))}
        {tail > 0 && to >= items.length - 1 ? Array.from({ length: tail }, (_, i) => (
          <li key={"tail-" + String(i)} aria-hidden="true" className="library-item library-placeholder" style={{ ...itemPlace(geometry, items.length + i), width: geometry.width, height: geometry.height }}><span /><span /></li>
        )) : null}
      </ul>
      {arrived > 0 ? <button type="button" className="library-new" data-library-new="" onClick={showNew}>{props.newLabel(arrived)}</button> : null}
    </div>
  );
}
