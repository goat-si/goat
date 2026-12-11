// @vitest-environment jsdom
import { act, createElement, type RefObject } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { LegendListRef } from "@legendapp/list/react";
import { attachTimelineViewport } from "./timelineViewport.ts";
import { useTimelineEndPin } from "./useTimelineEndPin.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

interface FakeResizeObserverRecord {
  readonly callback: ResizeObserverCallback;
  readonly targets: Set<Element>;
}

const resizeObservers: FakeResizeObserverRecord[] = [];
const originalResizeObserver = globalThis.ResizeObserver;

class FakeResizeObserver implements ResizeObserver {
  private readonly record: FakeResizeObserverRecord;

  constructor(callback: ResizeObserverCallback) {
    this.record = { callback, targets: new Set() };
    resizeObservers.push(this.record);
  }

  observe(target: Element) {
    this.record.targets.add(target);
  }

  unobserve(target: Element) {
    this.record.targets.delete(target);
  }

  disconnect() {
    this.record.targets.clear();
  }
}

function triggerResize(target: Element) {
  for (const observer of [...resizeObservers]) {
    if (!observer.targets.has(target)) continue;
    observer.callback(
      [{ target, contentRect: target.getBoundingClientRect() } as ResizeObserverEntry],
      {} as ResizeObserver,
    );
  }
}

function makeScrollNode(metrics: { scrollTop: number; scrollHeight: number; clientHeight: number }) {
  const scrollNode = document.createElement("div");
  const content = document.createElement("div");
  scrollNode.append(content);
  Object.defineProperty(scrollNode, "scrollTop", {
    configurable: true,
    get: () => metrics.scrollTop,
    set: (value: number) => {
      metrics.scrollTop = Math.max(0, Math.min(value, Math.max(0, metrics.scrollHeight - metrics.clientHeight)));
    },
  });
  Object.defineProperty(scrollNode, "scrollHeight", {
    configurable: true,
    get: () => metrics.scrollHeight,
  });
  Object.defineProperty(scrollNode, "clientHeight", {
    configurable: true,
    get: () => metrics.clientHeight,
  });
  return { scrollNode, content };
}

function Harness(props: {
  readonly listRef: RefObject<LegendListRef | null>;
  readonly scrollNode: HTMLElement | null;
  readonly viewport: ReturnType<typeof attachTimelineViewport> | null;
  readonly enabled: boolean;
  readonly smooth?: boolean;
}) {
  useTimelineEndPin({
    listRef: props.listRef,
    scrollNode: props.scrollNode,
    viewport: props.viewport,
    enabled: props.enabled,
    smooth: props.smooth ?? false,
  });
  return null;
}

describe("useTimelineEndPin", () => {
  const cleanups: Array<() => void> = [];

  beforeEach(() => {
    resizeObservers.length = 0;
    globalThis.ResizeObserver = FakeResizeObserver;
  });

  afterEach(() => {
    for (const cleanup of cleanups.splice(0)) cleanup();
    globalThis.ResizeObserver = originalResizeObserver;
  });

  it("stops pinning synchronously on viewport.followReleased before React commits enabled=false", () => {
    const metrics = { scrollTop: 1400, scrollHeight: 2000, clientHeight: 600 };
    const { scrollNode, content } = makeScrollNode(metrics);
    const viewport = attachTimelineViewport(scrollNode);
    cleanups.push(() => viewport.dispose());

    const listRef: RefObject<LegendListRef | null> = {
      current: {
        getScrollableNode: () => scrollNode,
        getState: () => ({ listen: vi.fn(() => () => {}) }),
      } as unknown as LegendListRef,
    };

    const host = document.createElement("div");
    document.body.append(host);
    const root = createRoot(host);
    cleanups.push(() => {
      act(() => root.unmount());
      host.remove();
    });

    act(() => {
      root.render(createElement(Harness, { listRef, scrollNode, viewport, enabled: true }));
    });

    // Sanity check: while following, content growth pins scrollTop to the new end.
    metrics.scrollHeight = 2200;
    triggerResize(content);
    expect(metrics.scrollTop).toBe(1600);

    // User wheels up while still at the bottom: viewport releases follow synchronously
    // BEFORE React commits enabled=false, and a trailing bottom scroll event may still arrive.
    viewport.followReleased();
    scrollNode.dispatchEvent(new Event("scroll"));
    metrics.scrollTop = 1240;

    // A ResizeObserver tick in that same pre-commit frame must NOT snap scrollTop back to end.
    metrics.scrollHeight = 2350;
    triggerResize(content);
    expect(metrics.scrollTop).toBe(1240);

    // Once follow re-arms (enabled cycles false -> true), pinning resumes for new growth.
    act(() => {
      root.render(createElement(Harness, { listRef, scrollNode, viewport, enabled: false }));
    });
    metrics.scrollTop = 1750;
    act(() => {
      root.render(createElement(Harness, { listRef, scrollNode, viewport, enabled: true }));
    });
    metrics.scrollHeight = 2500;
    triggerResize(content);
    expect(metrics.scrollTop).toBe(1900);
  });
});
