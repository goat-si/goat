import type { ToastPlacement } from "~/components/ui/toast.logic";
import { observeResize } from "~/lib/observeResize";

/** One gap around a toast: from the top bar, the column edge, the details card and the composer. */
const GAP = 12;
const MAX_WIDTH = 360;
/** Narrower than this a toast with buttons wraps badly. */
const MIN_WIDTH = 280;
/** The details card (--thread-details-panel-width) and the gap to the column edge on its right. */
const DETAILS_CARD_LANE = 280 + GAP;
/** A strip starting further below the top bar than this belongs to the page. */
const STRIP_REACH = 48;
/** Room for a title, a line of text and a row of buttons. A place with less is passed over. */
const MIN_ROOM = 112;

export interface ToastBox {
  readonly left: number;
  readonly top: number;
  readonly right: number;
  readonly bottom: number;
}

export interface ToastSurroundings {
  readonly viewport: { readonly width: number; readonly height: number };
  /** The main column under the top bar. */
  readonly column: ToastBox;
  /** Tabs and toolbars right under the top bar. */
  readonly strips: readonly ToastBox[];
  readonly cards: readonly ToastBox[];
  readonly composers: readonly ToastBox[];
}

const crosses = (box: ToastBox, left: number, width: number) =>
  box.right > left && box.left < left + width;

/**
 * Toasts stand in the top left corner of the main column. The details card keeps the right side of that column, the
 * composer its lower part, and the width always leaves the card's lane free, so nothing moves when the card opens.
 * Only a column too narrow for both (the right panel open in a small window) sends toasts below an open card, or over
 * the right panel when the card reaches the composer.
 */
export function resolveToastPlacement(around: ToastSurroundings): ToastPlacement {
  const { viewport, column, strips, cards, composers } = around;
  const blockers = [...cards, ...composers];
  const place = (left: number, top: number, width: number): ToastPlacement => {
    const below = blockers.filter((box) => crosses(box, left, width) && box.bottom > top);
    const end = Math.min(viewport.height, ...below.map((box) => box.top));
    return { left, top, width, room: end - GAP - top };
  };

  const columnWidth = column.right - column.left;
  const besideCard = columnWidth - DETAILS_CARD_LANE - GAP * 2;
  const width = Math.max(
    0,
    Math.min(MAX_WIDTH, columnWidth - GAP * 2, besideCard >= MIN_WIDTH ? besideCard : MAX_WIDTH),
  );
  const left = column.left + GAP;
  const bars = strips.filter(
    (box) => crosses(box, left, width) && box.top < column.top + STRIP_REACH,
  );
  const top = Math.max(column.top, ...bars.map((box) => box.bottom)) + GAP;

  const home = place(left, top, width);
  if (home.room >= MIN_ROOM) return home;
  const covering = cards.filter((box) => crosses(box, left, width));
  if (covering.length > 0) {
    const under = place(left, Math.max(...covering.map((box) => box.bottom)) + GAP, width);
    if (under.room >= MIN_ROOM) return under;
    const besideWidth = Math.min(MAX_WIDTH, viewport.width - column.right - GAP * 2);
    if (besideWidth >= MIN_WIDTH) {
      const beside = place(column.right + GAP, column.top + GAP, besideWidth);
      if (beside.room >= MIN_ROOM) return beside;
    }
  }
  return { ...home, room: MIN_ROOM };
}

const COLUMN = "[data-main-well]";
/** With one chat the bot's bar has no height of its own and only its buttons stand there, so they count too. */
const STRIP =
  "[data-bot-chat-tabs], [data-bot-chat-new], [data-bot-chat-reopen], [data-settings-tabs], [data-pulls-toolbar], [data-issues-toolbar-top]";
const CARD = "[data-thread-details-card]";
const COMPOSER = '[data-chat-composer-form="true"]';
const LANDMARK = `${COLUMN}, ${STRIP}, ${CARD}, ${COMPOSER}`;
/** Sub-landmarks whose direct/descendant insertions can change height from 0 -> >0 (excludes COLUMN, which wraps the streaming timeline). */
const SUB_LANDMARK = `${STRIP}, ${CARD}, ${COMPOSER}`;
const TOAST_VIEWPORT = '[data-slot="toast-viewport"]';
const LAYOUT_TRANSITION_RE = /^(?:width|height|min-|max-|margin|padding|top|right|bottom|left|inset|flex|grid|transform|translate|gap)/;

interface VisibleRect {
  readonly element: HTMLElement;
  readonly box: DOMRect;
}

const visibleRects = (selector: string): VisibleRect[] => {
  const out: VisibleRect[] = [];
  for (const element of document.querySelectorAll<HTMLElement>(selector)) {
    const box = element.getBoundingClientRect();
    if (box.height > 0) out.push({ element, box });
  }
  return out;
};

const wideBoxes = (rects: readonly VisibleRect[]): ToastBox[] =>
  rects.filter(({ box }) => box.width > 0).map(({ box }) => box);

function buildSurroundings(
  columns: readonly VisibleRect[],
  strips: readonly VisibleRect[],
  cards: readonly VisibleRect[],
  composers: readonly VisibleRect[],
): ToastSurroundings {
  const viewport = { width: window.innerWidth, height: window.innerHeight };
  const well = columns.find(({ box }) => box.width > 0)?.box ?? columns[0]?.box;
  const topbar = Number.parseFloat(
    getComputedStyle(document.documentElement).getPropertyValue("--workspace-topbar-height"),
  );
  return {
    viewport,
    column: {
      left: well?.left ?? 0,
      top: well?.top ?? (Number.isFinite(topbar) ? topbar : 0),
      // A maximized right panel leaves the column no width. It starts where the column did.
      right: well && well.width > 0 ? well.right : viewport.width,
      bottom: well?.bottom ?? viewport.height,
    },
    strips: wideBoxes(strips),
    cards: wideBoxes(cards),
    composers: wideBoxes(composers),
  };
}

function readSurroundings(): ToastSurroundings {
  return buildSurroundings(
    visibleRects(COLUMN),
    visibleRects(STRIP),
    visibleRects(CARD),
    visibleRects(COMPOSER),
  );
}

function hasLandmark(nodes: NodeList): boolean {
  for (let i = 0; i < nodes.length; i += 1) {
    const node = nodes[i];
    if (!(node instanceof Element)) continue;
    if (node.matches(LANDMARK)) return true;
    if (node.childElementCount > 0 && node.querySelector(LANDMARK) !== null) return true;
  }
  return false;
}

/** Reports the place now and whenever something around it changes. Call it only while a toast is shown. */
export function watchToastPlacement(report: (placement: ToastPlacement) => void): () => void {
  let scheduled = false;
  let frame = 0;
  let observed: readonly Element[] = [];
  let stopResize = () => {};
  const measure = () => {
    if (document.hidden) return;
    report(resolveToastPlacement(readSurroundings()));
  };
  // A popover card is placed by the style of its positioner after it mounts.
  const moves = new MutationObserver(() => schedule());
  const refresh = () => {
    scheduled = false;
    frame = 0;
    if (document.hidden) return;
    const columns = visibleRects(COLUMN);
    const strips = visibleRects(STRIP);
    const cards = visibleRects(CARD);
    const composers = visibleRects(COMPOSER);
    const next = [
      ...columns.map(({ element }) => element),
      ...strips.map(({ element }) => element),
      ...cards.map(({ element }) => element),
      ...composers.map(({ element }) => element),
    ];
    if (next.length !== observed.length || next.some((element, index) => element !== observed[index])) {
      observed = next;
      stopResize();
      moves.disconnect();
      stopResize = observeResize(next, measure);
      for (const { element: card } of cards) {
        const positioner = card.closest('[data-slot="popover-positioner"]');
        if (positioner) moves.observe(positioner, { attributes: true, attributeFilter: ["style"] });
      }
    }
    report(resolveToastPlacement(buildSurroundings(columns, strips, cards, composers)));
  };
  const schedule = () => {
    if (scheduled || document.hidden) return;
    scheduled = true;
    const id = requestAnimationFrame(refresh);
    if (scheduled) frame = id;
  };
  const changes = new MutationObserver((records) => {
    if (scheduled || document.hidden) return;
    for (const record of records) {
      const target = record.target instanceof Element ? record.target : record.target.parentElement;
      if (target?.closest(TOAST_VIEWPORT)) continue;
      if (
        (record.removedNodes.length > 0 && observed.some((element) => !element.isConnected)) ||
        (target !== null && target.closest(SUB_LANDMARK) !== null) ||
        (record.addedNodes.length > 0 && hasLandmark(record.addedNodes)) ||
        (record.removedNodes.length > 0 && hasLandmark(record.removedNodes))
      ) {
        schedule();
        return;
      }
    }
  });
  const onTransitionEnd = (event: Event) => {
    if (scheduled || document.hidden) return;
    const target = event.target instanceof Element ? event.target : null;
    if (target?.closest(TOAST_VIEWPORT)) return;
    const propertyName = (event as TransitionEvent).propertyName;
    if (typeof propertyName === "string" && propertyName.length > 0 && !LAYOUT_TRANSITION_RE.test(propertyName)) {
      return;
    }
    schedule();
  };
  const onVisibilityChange = () => {
    if (!document.hidden) schedule();
  };
  changes.observe(document.body, { childList: true, subtree: true });
  window.addEventListener("resize", schedule);
  document.addEventListener("transitionend", onTransitionEnd, true);
  document.addEventListener("visibilitychange", onVisibilityChange);
  refresh();
  return () => {
    if (scheduled && frame !== 0) cancelAnimationFrame(frame);
    scheduled = false;
    frame = 0;
    stopResize();
    moves.disconnect();
    changes.disconnect();
    window.removeEventListener("resize", schedule);
    document.removeEventListener("transitionend", onTransitionEnd, true);
    document.removeEventListener("visibilitychange", onVisibilityChange);
  };
}
