import type { TimelineNavigation, TimelineViewport } from "./timelineViewport";

export const EARLIER_HISTORY_PREFETCH_PX = 520;
/** Scrolling back below this distance from the top lets the next upward scroll ask again, in px. */
export const EARLIER_HISTORY_REARM_PX = 1040;

export interface EarlierHistoryGate {
  /** The list opened, settled at its position, and no find, citation or send settle is moving it. */
  readonly ready: boolean;
  readonly hasMore: boolean;
  readonly loading: boolean;
  readonly failed: boolean;
  readonly oldestEntryId: string | null;
  /** Raw pagination progress cursor (e.g. oldest loaded seq + inherited cursor) so bare pages with 0 visible entries still re-arm. */
  readonly progressKey?: string | null;
}

export interface EarlierHistoryScroll {
  readonly scrollTop: number;
  readonly scrollHeight: number;
  readonly clientHeight: number;
}

/** Short lists and failed requests wait for an explicit Load earlier or Retry. */
export function shouldPrefetchEarlierHistory(
  gate: EarlierHistoryGate,
  scroll: EarlierHistoryScroll,
  armed: boolean,
): boolean {
  if (!armed || !gate.ready || !gate.hasMore || gate.loading || gate.failed) return false;
  if (scroll.scrollHeight <= scroll.clientHeight) return false;
  return scroll.scrollTop <= EARLIER_HISTORY_PREFETCH_PX;
}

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

// Only upward navigation triggers a load. Rearm on page progress, scrolling back past the threshold,
// or two frames without a start. onScroll still tracks the anchor during every scroll.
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
