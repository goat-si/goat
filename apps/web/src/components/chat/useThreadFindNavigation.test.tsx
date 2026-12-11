// @vitest-environment jsdom
// Reader input in the timeline hands the current search's positioning back to the reader: a jump still pending, its
// retry and its settle window do not pull the view to the match afterwards. The next step reveals again.
import { act, createElement, type RefObject } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import type { LegendListRef } from "@legendapp/list/react";
import { useThreadFindNavigation } from "./useThreadFindNavigation.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

afterEach(() => {
  document.body.innerHTML = "";
});

it("stops a pending jump to the match once the reader scrolls, and reveals again on the next step", async () => {
  const container = document.createElement("div");
  const scrollNode = document.createElement("div");
  container.append(scrollNode);
  document.body.append(container);
  let land: () => void = () => {};
  const scrollToIndex = vi.fn(() => new Promise<void>((resolve) => { land = resolve; }));
  const listRef: RefObject<LegendListRef | null> = {
    current: { scrollToIndex, getScrollableNode: () => scrollNode, getState: () => ({ scroll: 0 }) } as unknown as LegendListRef,
  };
  const entries = Array.from({ length: 8 }, (_, index) => ({ id: "m-" + index }));
  // The match's row is far away and not rendered, so find jumps to it with the list.
  function Harness({ navigationId }: { navigationId: number }) {
    useThreadFindNavigation({
      container,
      query: "needle",
      match: { entryId: "m-5", runId: null, occurrence: 0 },
      navigationId,
      rowIndex: 5,
      entries,
      listRef,
      contentInsetEndAdjustment: 0,
      listReady: true,
    });
    return null;
  }
  const root = createRoot(document.createElement("div"));
  act(() => root.render(createElement(Harness, { navigationId: 1 })));
  expect(scrollToIndex).toHaveBeenCalledTimes(1);
  act(() => container.dispatchEvent(new WheelEvent("wheel", { deltaY: -120, bubbles: true })));
  // The jump lands with the match's row still off the DOM: without the reader it would jump again.
  await act(async () => land());
  expect(scrollToIndex).toHaveBeenCalledTimes(1);
  // Next match: find positions again.
  act(() => root.render(createElement(Harness, { navigationId: 2 })));
  expect(scrollToIndex).toHaveBeenCalledTimes(2);
  act(() => root.unmount());
});

