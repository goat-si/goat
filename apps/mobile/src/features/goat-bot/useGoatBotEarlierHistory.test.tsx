// @vitest-environment jsdom
// A Bot chat loads its earlier messages as the person drags up toward the top, with the thread feed's guards: never
// while the list opens at the end or from a scroll the person did not start, once per page however the gesture goes
// on, never again after a failure until Retry, and the visible rows held in place while the page lands.
import type { NativeScrollEvent, NativeSyntheticEvent } from "react-native";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vite-plus/test";

import type { ThreadFeedHistoryControls } from "../threads/ThreadFeedLoadEarlierControl";
import { useGoatBotEarlierHistory } from "./useGoatBotEarlierHistory";

type Api = ReturnType<typeof useGoatBotEarlierHistory>;
const roots: Array<() => void> = [];
afterEach(() => {
  for (const unmount of roots.splice(0)) unmount();
  vi.unstubAllGlobals();
});

function controls(overrides: Partial<ThreadFeedHistoryControls> = {}): ThreadFeedHistoryControls {
  return {
    cursor: "cursor-1",
    hasMoreHistory: true,
    loading: false,
    error: null,
    onLoadEarlier: vi.fn(),
    onLoadThrough: async () => true,
    ...overrides,
  };
}

function render(initial: ThreadFeedHistoryControls, options: { readonly topInset?: number } = {}) {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  let api: Api | null = null;
  function Harness(props: { readonly controls: ThreadFeedHistoryControls }) {
    api = useGoatBotEarlierHistory({
      controls: props.controls,
      threadKey: "studio/bot",
      itemCount: 40,
      ...(options.topInset !== undefined ? { topInset: options.topInset } : {}),
    });
    return null;
  }
  const container = document.createElement("div");
  const root = createRoot(container);
  act(() => root.render(<Harness controls={initial} />));
  roots.push(() => act(() => root.unmount()));
  const scroll = (offsetY: number, contentHeight = 6_000, viewportHeight = 800) =>
    act(() =>
      api!.onScroll({
        nativeEvent: {
          contentOffset: { x: 0, y: offsetY },
          contentSize: { width: 390, height: contentHeight },
          layoutMeasurement: { width: 390, height: viewportHeight },
        },
      } as NativeSyntheticEvent<NativeScrollEvent>),
    );
  return {
    api: () => api!,
    scroll,
    rerender: (next: ThreadFeedHistoryControls) => act(() => root.render(<Harness controls={next} />)),
  };
}

/** Opens at the end, the way the chat does: the list's own scroll to the end, then its load. */
function opened(history: ThreadFeedHistoryControls) {
  const view = render(history);
  view.scroll(5_200);
  act(() => view.api().onLoad());
  return view;
}

describe("useGoatBotEarlierHistory", () => {
  it("does not load while the chat opens at the end, or from scrolls the person did not start", () => {
    const history = controls();
    const view = render(history);
    // Before the list loaded, even a drag to the top does not ask.
    act(() => view.api().onScrollBeginDrag());
    for (const y of [3_000, 1_000, 100, 0]) view.scroll(y);
    act(() => view.api().onLoad());
    // Loaded, but nobody dragged since: programmatic scrolls (find, the unread pill) do not ask.
    view.scroll(5_200);
    for (const y of [3_000, 1_000, 100, 0]) view.scroll(y);
    // Nor do they after a drag and its fling ended short of the top.
    view.scroll(5_200);
    act(() => view.api().onScrollBeginDrag());
    view.scroll(4_800);
    act(() => view.api().onScrollEndDrag());
    act(() => view.api().onMomentumScrollBegin());
    view.scroll(4_400);
    act(() => view.api().onMomentumScrollEnd());
    for (const y of [3_000, 1_000, 100, 0]) view.scroll(y);
    expect(history.onLoadEarlier).not.toHaveBeenCalled();
  });

  it("loads once per page while the person drags up toward the top", () => {
    const history = controls();
    const view = opened(history);
    act(() => view.api().onScrollBeginDrag());
    for (const y of [4_000, 2_000, 600, 200, 100, 0]) view.scroll(y);
    expect(history.onLoadEarlier).toHaveBeenCalledTimes(1);
    // The fling that continues the drag asks for nothing more.
    act(() => view.api().onScrollEndDrag());
    act(() => view.api().onMomentumScrollBegin());
    for (const y of [80, 40, 0]) view.scroll(y);
    act(() => view.api().onMomentumScrollEnd());
    // A second gesture before the page changed the cursor still asks for nothing.
    act(() => view.api().onScrollBeginDrag());
    for (const y of [300, 150, 50]) view.scroll(y);
    expect(history.onLoadEarlier).toHaveBeenCalledTimes(1);
    // The page landed (new cursor) above the person; the next drag up asks for the next one.
    const next = controls({ cursor: "cursor-0", onLoadEarlier: history.onLoadEarlier });
    view.rerender(next);
    act(() => view.api().onScrollBeginDrag());
    for (const y of [2_400, 900, 200]) view.scroll(y);
    expect(history.onLoadEarlier).toHaveBeenCalledTimes(2);
  });

  it("does not ask while scrolling down, or while a page is already loading", () => {
    const history = controls({ loading: true });
    const view = opened(history);
    act(() => view.api().onScrollBeginDrag());
    for (const y of [300, 100, 0]) view.scroll(y);
    view.rerender({ ...history, loading: false });
    act(() => view.api().onScrollBeginDrag());
    for (const y of [10, 60, 120, 200]) view.scroll(y);
    expect(history.onLoadEarlier).not.toHaveBeenCalled();
  });

  it("waits for Retry after a failed page instead of asking again", () => {
    const history = controls({ error: "History unavailable" });
    const view = opened(history);
    for (let gesture = 0; gesture < 5; gesture++) {
      act(() => view.api().onScrollBeginDrag());
      for (const y of [400, 200, 0]) view.scroll(y);
    }
    expect(history.onLoadEarlier).not.toHaveBeenCalled();
    act(() => view.api().loadEarlier());
    expect(history.onLoadEarlier).toHaveBeenCalledTimes(1);
  });

  it("holds the visible rows in place while the person reads above the end", () => {
    const view = opened(controls());
    expect(view.api().maintainVisibleContentPosition).toBeUndefined();
    act(() => view.api().onScrollBeginDrag());
    view.scroll(2_000);
    expect(view.api().maintainVisibleContentPosition).toEqual({ data: true, size: true });
    view.scroll(5_200);
    expect(view.api().maintainVisibleContentPosition).toBeUndefined();
  });

  it("loads when an upward flick crosses the top threshold between drag-end and momentum-begin", () => {
    const history = controls();
    const view = opened(history);
    act(() => view.api().onScrollBeginDrag());
    view.scroll(1_000);
    // Finger lifts before reaching the top; iOS emits scroll ticks before onMomentumScrollBegin.
    act(() => view.api().onScrollEndDrag());
    for (const y of [400, 180, 60]) view.scroll(y);
    expect(history.onLoadEarlier).toHaveBeenCalledTimes(1);
    act(() => view.api().onMomentumScrollBegin());
    view.scroll(0);
    act(() => view.api().onMomentumScrollEnd());
    expect(history.onLoadEarlier).toHaveBeenCalledTimes(1);
  });

  it("loads on intentional top overscroll in a short chat whose content fits in the viewport", () => {
    const history = controls();
    const view = render(history);
    view.scroll(0, 420, 800);
    act(() => view.api().onLoad());
    // Tiny 2pt jitter does not trigger.
    act(() => view.api().onScrollBeginDrag());
    view.scroll(-2, 420, 800);
    expect(history.onLoadEarlier).not.toHaveBeenCalled();
    // Intentional upward overscroll past the top edge loads and holds visible rows while loading.
    view.scroll(-20, 420, 800);
    expect(history.onLoadEarlier).toHaveBeenCalledTimes(1);
    expect(view.api().readingAboveEnd).toBe(true);
    expect(view.api().maintainVisibleContentPosition).toEqual({ data: true, size: true });
    // Springing back to y=0 while the page is loading must not drop MVCP back to end-follow.
    view.rerender({ ...history, loading: true });
    act(() => view.api().onScrollEndDrag());
    view.scroll(0, 420, 800);
    expect(view.api().readingAboveEnd).toBe(true);
    expect(view.api().maintainVisibleContentPosition).toEqual({ data: true, size: true });
  });

  it("loads when dragging to the top of a near-viewport chat whose top still falls inside at-end fraction", () => {
    const history = controls();
    const view = render(history);
    // 840px content in an 800px viewport: max offset is 40px (< 0.1 * 800 = 80px), so atEnd is true even at y=0.
    view.scroll(40, 840, 800);
    act(() => view.api().onLoad());
    act(() => view.api().onScrollBeginDrag());
    for (const y of [20, 0]) view.scroll(y, 840, 800);
    expect(history.onLoadEarlier).toHaveBeenCalledTimes(1);
    expect(view.api().readingAboveEnd).toBe(true);
  });

  it("accounts for topInset when detecting top overscroll under a transparent iOS header", () => {
    const history = controls();
    const view = render(history, { topInset: 100 });
    view.scroll(-100, 420, 800);
    act(() => view.api().onLoad());
    act(() => view.api().onScrollBeginDrag());
    // Resting at -100; 4pt pull (-104) is below threshold, 20pt pull (-120) triggers.
    view.scroll(-104, 420, 800);
    expect(history.onLoadEarlier).not.toHaveBeenCalled();
    view.scroll(-120, 420, 800);
    expect(history.onLoadEarlier).toHaveBeenCalledTimes(1);
  });

  it("re-arms after a completed load whose cursor did not advance so re-dragging at the top retries", () => {
    const history = controls();
    const view = opened(history);
    act(() => view.api().onScrollBeginDrag());
    for (const y of [1_000, 120, 0]) view.scroll(y);
    expect(history.onLoadEarlier).toHaveBeenCalledTimes(1);
    act(() => view.api().onScrollEndDrag());
    // Request started loading and finished without error, but cursor did not advance (e.g. interrupted/busy).
    view.rerender({ ...history, loading: true });
    view.rerender({ ...history, loading: false, error: null });
    // User overscrolls/re-drags upward at the top edge again: must load again instead of locking out.
    act(() => view.api().onScrollBeginDrag());
    for (const y of [-10, -24]) view.scroll(y);
    expect(history.onLoadEarlier).toHaveBeenCalledTimes(2);
  });

  it("switches out of end-follow before invoking manual loadEarlier so prepended rows keep position", () => {
    const history = controls();
    const view = opened(history);
    expect(view.api().readingAboveEnd).toBe(false);
    act(() => view.api().loadEarlier());
    expect(history.onLoadEarlier).toHaveBeenCalledTimes(1);
    expect(view.api().readingAboveEnd).toBe(true);
    expect(view.api().maintainVisibleContentPosition).toEqual({ data: true, size: true });
  });
});
