import type { TimelineNavigation, TimelineViewport } from "./timelineViewport";

/** How close to the top of the loaded turns an upward scroll asks for the earlier ones, in px. */
export const EARLIER_HISTORY_PREFETCH_PX = 520;
/** Scrolling back below this distance from the top lets the next upward scroll ask again, in px. */
export const EARLIER_HISTORY_REARM_PX = 1040;

/** What the timeline says about its earlier turns when the reader scrolls up. */
export interface EarlierHistoryGate {
  /** The list opened, settled at its position, and no find, citation or send settle is moving it. */
  readonly ready: boolean;
  readonly hasMore: boolean;
  readonly loading: boolean;
  readonly failed: boolean;
  /** The oldest loaded entry; a page that lands changes it. */
  readonly oldestEntryId: string | null;
  /** Raw pagination progress cursor (e.g. oldest loaded seq + inherited cursor) so bare pages with 0 visible entries still re-arm. */
  readonly progressKey?: string | null;
}

export interface EarlierHistoryScroll {
  readonly scrollTop: number;
  readonly scrollHeight: number;
  readonly clientHeight: number;
}

/**
 * Whether an upward scroll at this position asks for the earlier turns. A list too short to scroll never
 * does (its Load earlier button stays on screen), and neither does one whose last request is still unanswered,
 * failed (Retry asks again), or that has not opened yet.
 */
export function shouldPrefetchEarlierHistory(
  gate: EarlierHistoryGate,
  scroll: EarlierHistoryScroll,
  armed: boolean,
): boolean {
  if (!armed || !gate.ready || !gate.hasMore || gate.loading || gate.failed) return false;
  if (scroll.scrollHeight <= scroll.clientHeight) return false;
  return scroll.scrollTop <= EARLIER_HISTORY_PREFETCH_PX;
}

/** Navigations that move the reader toward the top: a detected upward scroll, or an upward wheel or key. */
export function isUpwardNavigation(navigation: TimelineNavigation): boolean {
  if (navigation.source === "scroll") return true;
  return (navigation.source === "wheel" || navigation.source === "key") && navigation.direction === "up";
}

/** The row the reader sees at the top of the viewport and its distance from the viewport's top edge. */
export interface TimelineAnchor {
  readonly rowId: string;
  readonly top: number;
}

const ROW_SELECTOR = "[data-timeline-row-id]";

/** The first timeline row with any part below the viewport's top edge. */
export function captureTimelineAnchor(scrollNode: HTMLElement): TimelineAnchor | null {
  const viewTop = scrollNode.getBoundingClientRect().top;
  let best: { row: Element; top: number } | null = null;
  for (const row of scrollNode.querySelectorAll(ROW_SELECTOR)) {
    const box = row.getBoundingClientRect();
    if (box.height === 0 || box.bottom <= viewTop) continue;
    if (best === null || box.top < best.top) best = { row, top: box.top };
  }
  const rowId = best?.row.getAttribute("data-timeline-row-id");
  return best && rowId ? { rowId, top: best.top - viewTop } : null;
}

/** How far the anchor row moved since it was captured, in px (positive: down); null when it is not mounted. */
export function timelineAnchorDrift(scrollNode: HTMLElement, anchor: TimelineAnchor): number | null {
  const row = scrollNode.querySelector(`[data-timeline-row-id="${CSS.escape(anchor.rowId)}"]`);
  if (!row) return null;
  return row.getBoundingClientRect().top - scrollNode.getBoundingClientRect().top - anchor.top;
}

/**
 * Asks for the earlier turns as the reader scrolls up toward the top. Only the viewport's upward navigations
 * count, so opening at the bottom, a resize, a clamp or the list's own scroll adjustments never ask. One
 * request per page: after asking it waits until that page changes the oldest entry, the reader scrolls back
 * down past EARLIER_HISTORY_REARM_PX, or the request never started (two frames later nothing is loading).
 * `onScroll` hears every scroll of the node, so the caller can follow the row being read while a page is out.
 */
export function attachEarlierHistoryPrefetch(
  viewport: TimelineViewport,
  options: {
    readonly gate: () => EarlierHistoryGate | null;
    readonly load: () => void;
    readonly onScroll?: () => void;
  },
): () => void {
  const node = viewport.scrollNode;
  let armed = true;
  let askedFor: string | null = null;
  let askedProgressKey: string | null | undefined = undefined;
  let startFrame: number | null = null;
  const cancelStartCheck = () => {
    if (startFrame !== null) cancelAnimationFrame(startFrame);
    startFrame = null;
  };
  const rearm = (gate: EarlierHistoryGate) => {
    if (armed) return;
    if (
      gate.oldestEntryId !== askedFor ||
      gate.progressKey !== askedProgressKey ||
      node.scrollTop > EARLIER_HISTORY_REARM_PX
    ) {
      armed = true;
      cancelStartCheck();
    }
  };
  const consider = () => {
    const gate = options.gate();
    if (!gate) return;
    rearm(gate);
    if (!shouldPrefetchEarlierHistory(gate, node, armed)) return;
    armed = false;
    askedFor = gate.oldestEntryId;
    askedProgressKey = gate.progressKey;
    options.load();
    // A request that never started (refused before it was sent) must not hold the next upward scroll back.
    let checks = 0;
    let sawLoading = false;
    const check = () => {
      const now = options.gate();
      sawLoading ||= now?.loading === true;
      if (++checks < 2) {
        startFrame = requestAnimationFrame(check);
        return;
      }
      startFrame = null;
      if (
        !sawLoading &&
        now &&
        !now.loading &&
        now.oldestEntryId === askedFor &&
        now.progressKey === askedProgressKey
      ) {
        armed = true;
      }
    };
    startFrame = requestAnimationFrame(check);
  };
  const stopNavigation = viewport.subscribe((navigation) => {
    if (isUpwardNavigation(navigation)) consider();
  });
  const handleScroll = () => {
    const gate = options.gate();
    if (gate) rearm(gate);
    options.onScroll?.();
  };
  node.addEventListener("scroll", handleScroll, { passive: true });
  return () => {
    stopNavigation();
    cancelStartCheck();
    node.removeEventListener("scroll", handleScroll);
  };
}
