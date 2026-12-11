// @vitest-environment jsdom
// The row being read is held only through the page this timeline asked for. A load that never started (the post-send
// settle refuses it) leaves nothing to hold, so a later prepend from elsewhere, such as a sent call's reveal that
// scrolls to its own target, is not corrected back toward the old row; a load that did start is.
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import type { LegendListRef } from "@legendapp/list/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { MessagesTimelineHistoryControls } from "./MessagesTimeline";
import { useEarlierHistoryPrefetch } from "./useEarlierHistoryPrefetch";
import type { TimelineViewport } from "./timelineViewport";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

let frames: Array<() => void> = [];
const runFrames = (count: number) => {
  for (let n = 0; n < count; n++) {
    const due = frames;
    frames = [];
    act(() => {
      for (const callback of due) callback();
    });
  }
};
let root: Root | null = null;
beforeEach(() => {
  frames = [];
  vi.stubGlobal("requestAnimationFrame", (callback: () => void) => frames.push(callback));
  vi.stubGlobal("cancelAnimationFrame", () => {});
  vi.stubGlobal("ResizeObserver", class { observe() {} unobserve() {} disconnect() {} });
});
afterEach(() => {
  act(() => root?.unmount());
  root = null;
  vi.unstubAllGlobals();
  document.body.innerHTML = "";
});

function mount() {
  let rowTop = 120;
  const node = document.createElement("div");
  node.getBoundingClientRect = () => ({ top: 0, bottom: 800 }) as DOMRect;
  const row = document.createElement("div");
  row.setAttribute("data-timeline-row-id", "row-read");
  row.getBoundingClientRect = () => ({ top: rowTop, bottom: rowTop + 90, height: 90 }) as DOMRect;
  node.append(row);
  document.body.append(node);
  const viewport = {
    scrollNode: node,
    subscribe: () => () => {},
    holdProgrammaticScroll: () => () => {},
  } as unknown as TimelineViewport;
  const setOffset = vi.fn();
  const listRef = { current: { setVisibleContentAnchorOffset: setOffset } as unknown as LegendListRef };
  const onLoadEarlier = vi.fn();
  let api: ReturnType<typeof useEarlierHistoryPrefetch> | null = null;
  function Harness(props: { readonly history: MessagesTimelineHistoryControls; readonly oldest: string }) {
    api = useEarlierHistoryPrefetch({
      history: props.history,
      identity: "thread",
      ready: true,
      isPostSendGuarded: undefined,
      oldestEntryId: props.oldest,
      listRef,
    });
    return null;
  }
  const history = (loading: boolean): MessagesTimelineHistoryControls => ({
    hasMoreHistory: true,
    loading,
    error: null,
    onLoadEarlier,
  });
  const host = document.createElement("div");
  root = createRoot(host);
  const render = (loading: boolean, oldest: string) =>
    act(() => root!.render(createElement(Harness, { history: history(loading), oldest })));
  render(false, "e-1");
  act(() => {
    api!.attach(viewport);
  });
  return {
    api: () => api!,
    render,
    setOffset,
    onLoadEarlier,
    moveRow: (top: number) => {
      rowTop = top;
    },
  };
}

it("does not correct a later prepend after a load that never started", () => {
  const view = mount();
  act(() => view.api().history!.onLoadEarlier());
  expect(view.onLoadEarlier).toHaveBeenCalledTimes(1);
  // Refused before it was sent: two frames pass and nothing is loading.
  runFrames(2);
  // A sent call's reveal loads earlier history through its own entry and scrolls to it.
  view.moveRow(420);
  view.render(false, "e-0");
  runFrames(2);
  expect(view.setOffset).not.toHaveBeenCalled();
});

it("corrects what drift is left when the page it asked for lands", () => {
  const view = mount();
  act(() => view.api().history!.onLoadEarlier());
  view.render(true, "e-1");
  runFrames(2);
  view.moveRow(150);
  view.render(false, "e-0");
  runFrames(1);
  expect(view.setOffset).toHaveBeenCalledTimes(1);
  const adjust = view.setOffset.mock.calls[0]![0] as (offset: number) => number;
  expect(adjust(0)).toBe(30);
});
