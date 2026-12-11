// @vitest-environment jsdom
// The top of a timeline with earlier turns: a spinner while a page loads, the error with Retry after a failure, the
// Load earlier button visible on a list too short to scroll and kept focusable (visually hidden) on one that scrolls,
// and one slot that keeps its height after the last page so nothing above the reader moves.
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { TimelineHistoryControl } from "./TimelineHistoryControl";
import type { TimelineHistoryChrome } from "./useEarlierHistoryPrefetch";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

let root: Root | null = null;
afterEach(() => {
  act(() => root?.unmount());
  root = null;
  document.body.innerHTML = "";
});

function render(overrides: Partial<TimelineHistoryChrome>) {
  const props: TimelineHistoryChrome = {
    hasMoreHistory: true,
    loading: false,
    error: null,
    onLoadEarlier: vi.fn(),
    scrollable: true,
    keepSlot: true,
    ...overrides,
  };
  const host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
  act(() => root!.render(createElement(TimelineHistoryControl, props)));
  return { host, props };
}

describe("TimelineHistoryControl", () => {
  it("shows a spinner and no button while a page loads", () => {
    const { host } = render({ loading: true });
    const slot = host.querySelector('[data-timeline-history="loading"]');
    expect(slot?.querySelector('[role="status"]')?.textContent).toBe("Loading earlier turns…");
    expect(host.querySelector("button")).toBeNull();
  });

  it("shows the error with one Retry that asks once", () => {
    const { host, props } = render({ error: "History unavailable" });
    const alert = host.querySelector('[data-timeline-history="error"] [role="alert"]');
    expect(alert?.textContent).toContain("History unavailable");
    const retry = host.querySelector<HTMLButtonElement>('button[aria-label="Retry loading earlier turns"]');
    expect(retry?.textContent).toBe("Retry");
    act(() => retry!.click());
    expect(props.onLoadEarlier).toHaveBeenCalledTimes(1);
  });

  it("keeps Load earlier focusable but hidden on a scrollable list, and shows it on a short one", () => {
    const scrolling = render({ scrollable: true }).host.querySelector("button");
    expect(scrolling?.textContent).toBe("Load earlier turns");
    expect(scrolling?.className).toContain("sr-only");
    expect(scrolling?.className).toContain("focus-visible:not-sr-only");
    act(() => root?.unmount());
    const short = render({ scrollable: false }).host.querySelector("button");
    expect(short?.textContent).toBe("Load earlier turns");
    expect(short?.className).not.toContain("sr-only");
  });

  it("keeps an empty slot after the last page of a thread that had earlier turns, and none otherwise", () => {
    const kept = render({ hasMoreHistory: false, keepSlot: true }).host;
    expect(kept.querySelector('[data-timeline-history="done"]')).not.toBeNull();
    expect(kept.querySelector("button")).toBeNull();
    act(() => root?.unmount());
    expect(render({ hasMoreHistory: false, keepSlot: false }).host.childElementCount).toBe(0);
  });
});
