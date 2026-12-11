/** Where Home scrolls an entry to: its top at viewPosition, moved by viewOffset (clear of the sticky tabs). */
export type MobileBotHomeScrollTarget = Readonly<{
  key: string;
  viewPosition: number;
  viewOffset: number;
}>;

/** The part of Home's LegendList ref a scroll reads and drives. */
export interface MobileBotHomeScrollList {
  getState(): {
    readonly data: ReadonlyArray<{ readonly key: string }>;
    positionAtIndex(index: number): number | undefined;
    sizeAtIndex(index: number): number | undefined;
  };
  scrollToIndex(params: {
    index: number;
    viewPosition: number;
    viewOffset: number;
    animated?: boolean;
  }): unknown;
}

const RETRY_DELAY_MS = 100;
/** How many times a scroll is aimed again as the entries above its target measure. */
const MAX_RETRIES = 3;

/**
 * Home's list places entries it has not measured at an estimated size, so a scroll to an entry far
 * down lands near it while the entries around it measure as they render. The entry is found by key
 * on every attempt (Home rebuilds its entries as reads arrive), and the scroll is aimed again until
 * the entry is measured and holds its place between two checks, a few times at most. A new scroll,
 * a drag or closing the sheet cancels the one in flight.
 */
export function createMobileBotHomeScroll() {
  let list: (() => MobileBotHomeScrollList | null) | null = null;
  let target: MobileBotHomeScrollTarget | null = null;
  let aimedAt: number | undefined;
  let retries = 0;
  let timer: ReturnType<typeof setTimeout> | null = null;

  const cancel = () => {
    if (timer !== null) clearTimeout(timer);
    timer = null;
    target = null;
  };

  const attempt = () => {
    timer = null;
    const current = list?.() ?? null;
    if (target === null || current === null) return;
    const state = current.getState();
    const index = state.data.findIndex((item) => item.key === target?.key);
    if (index < 0) {
      target = null;
      return;
    }
    const position =
      state.sizeAtIndex(index) === undefined ? undefined : state.positionAtIndex(index);
    if (retries > 0 && position !== undefined && position === aimedAt) {
      target = null;
      return;
    }
    aimedAt = position;
    const { viewPosition, viewOffset } = target;
    // The first scroll glides there; a correction lands at once.
    void current.scrollToIndex(
      retries === 0
        ? { index, viewPosition, viewOffset }
        : { index, viewPosition, viewOffset, animated: false },
    );
    if (retries >= MAX_RETRIES) {
      target = null;
      return;
    }
    retries += 1;
    timer = setTimeout(attempt, RETRY_DELAY_MS);
  };

  return {
    scrollTo(nextList: () => MobileBotHomeScrollList | null, next: MobileBotHomeScrollTarget) {
      cancel();
      list = nextList;
      target = next;
      aimedAt = undefined;
      retries = 0;
      attempt();
    },
    cancel,
  };
}
