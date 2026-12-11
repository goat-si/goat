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

function render(initial: ThreadFeedHistoryControls) {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  let api: Api | null = null;
  function Harness(props: { readonly controls: ThreadFeedHistoryControls }) {
    api = useGoatBotEarlierHistory({ controls: props.controls, threadKey: "studio/bot", itemCount: 40 });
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
});
