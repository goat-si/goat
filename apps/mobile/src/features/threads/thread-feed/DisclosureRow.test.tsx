// @vitest-environment jsdom
import { act, useEffect, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { describe, expect, it, vi } from "vite-plus/test";

const metrics = vi.hoisted(() => ({
  animatedValueCount: 0,
  timingStarts: 0,
  lastProps: [] as Array<Record<string, unknown>>,
}));

vi.mock("react-native", () => {
  class MockAnimatedValue {
    value: number;
    constructor(initial: number) {
      this.value = initial;
      metrics.animatedValueCount += 1;
    }
    setValue(next: number) {
      this.value = next;
    }
  }
  return {
    Animated: {
      Value: MockAnimatedValue,
      timing: () => ({
        start: () => {
          metrics.timingStarts += 1;
        },
        stop: () => {},
      }),
      View: ({ children, ...rest }: { children?: ReactNode } & Record<string, unknown>) => {
        metrics.lastProps.push(rest);
        return (
          <div
            data-kind="rn-animated-view"
            data-collapsable={rest.collapsable === undefined ? "" : String(rest.collapsable)}
            data-has-style={rest.style ? "1" : "0"}
          >
            {children}
          </div>
        );
      },
    },
    Easing: {
      ease: (t: number) => t,
      out: (fn: (t: number) => number) => fn,
    },
  };
});

vi.mock("../thread-work-log", () => ({
  THREAD_DISCLOSURE_TRANSITION_MS: 220,
}));

import { DisclosureRow, type DisclosureLayout } from "./DisclosureRow";

describe("DisclosureRow", () => {
  it("renders a pass-through wrapper with zero Animated.Values and no collapsable={false} when idle", () => {
    vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
    metrics.animatedValueCount = 0;
    metrics.timingStarts = 0;
    metrics.lastProps = [];
    const host = document.createElement("div");
    const root = createRoot(host);
    try {
      act(() => {
        root.render(
          <DisclosureRow itemKey="row-1" index={0} layout={null}>
            <span>hello</span>
          </DisclosureRow>,
        );
      });
      expect(metrics.animatedValueCount).toBe(0);
      expect(metrics.timingStarts).toBe(0);
      const wrapper = host.querySelector('[data-kind="rn-animated-view"]');
      expect(wrapper?.getAttribute("data-collapsable")).toBe("");
      expect(wrapper?.getAttribute("data-has-style")).toBe("0");
      expect(host.textContent).toBe("hello");
    } finally {
      act(() => root.unmount());
      vi.unstubAllGlobals();
    }
  });

  it("preserves descendant mount identity across idle -> preparing -> playing -> settled with zero remounts", () => {
    vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
    metrics.animatedValueCount = 0;
    metrics.timingStarts = 0;
    metrics.lastProps = [];
    let mounts = 0;
    let cleanups = 0;
    function StatefulChild() {
      useEffect(() => {
        mounts += 1;
        return () => {
          cleanups += 1;
        };
      }, []);
      return <span>stateful</span>;
    }

    const listenToPosition = vi.fn(() => () => {});
    const baseLayout: DisclosureLayout = {
      positions: new Map([
        ["above", -40],
        ["anchor", 0],
        ["below", 60],
      ]),
      anchorIndex: 1,
      playing: false,
      list: {
        getState: () => ({
          listenToPosition,
          positionAtIndex: (idx: number) => idx * 50,
        }),
      } as unknown as DisclosureLayout["list"],
    };

    const host = document.createElement("div");
    const root = createRoot(host);
    try {
      // 1. Idle
      act(() => {
        root.render(
          <DisclosureRow itemKey="below" index={2} layout={null}>
            <StatefulChild key="child" />
          </DisclosureRow>,
        );
      });
      expect(mounts).toBe(1);
      expect(cleanups).toBe(0);
      expect(metrics.animatedValueCount).toBe(0);

      // 2. Preparing
      act(() => {
        root.render(
          <DisclosureRow itemKey="below" index={2} layout={baseLayout}>
            <StatefulChild key="child" />
          </DisclosureRow>,
        );
      });
      expect(mounts).toBe(1);
      expect(cleanups).toBe(0);
      expect(metrics.animatedValueCount).toBe(1);
      expect(listenToPosition).toHaveBeenCalledWith("below", expect.any(Function));
      expect(host.querySelector('[data-kind="rn-animated-view"]')?.getAttribute("data-collapsable")).toBe("false");

      // 3. Playing
      act(() => {
        root.render(
          <DisclosureRow itemKey="below" index={2} layout={{ ...baseLayout, playing: true }}>
            <StatefulChild key="child" />
          </DisclosureRow>,
        );
      });
      expect(mounts).toBe(1);
      expect(cleanups).toBe(0);
      expect(metrics.timingStarts).toBe(1);

      // 4. Settled
      act(() => {
        root.render(
          <DisclosureRow itemKey="below" index={2} layout={null}>
            <StatefulChild key="child" />
          </DisclosureRow>,
        );
      });
      expect(mounts).toBe(1);
      expect(cleanups).toBe(0);
      expect(host.querySelector('[data-kind="rn-animated-view"]')?.getAttribute("data-collapsable")).toBe("");
      expect(host.querySelector('[data-kind="rn-animated-view"]')?.getAttribute("data-has-style")).toBe("0");
    } finally {
      act(() => root.unmount());
      vi.unstubAllGlobals();
    }
  });

  it("allocates zero Animated.Values for rows at or above the disclosure anchor", () => {
    vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
    metrics.animatedValueCount = 0;
    const listenToPosition = vi.fn(() => () => {});
    const layout: DisclosureLayout = {
      positions: new Map([
        ["above", -40],
        ["anchor", 0],
      ]),
      anchorIndex: 1,
      playing: false,
      list: {
        getState: () => ({
          listenToPosition,
          positionAtIndex: (idx: number) => idx * 50,
        }),
      } as unknown as DisclosureLayout["list"],
    };
    const host = document.createElement("div");
    const root = createRoot(host);
    try {
      act(() => {
        root.render(
          <>
            <DisclosureRow itemKey="above" index={0} layout={layout}>
              <span>above</span>
            </DisclosureRow>
            <DisclosureRow itemKey="anchor" index={1} layout={layout}>
              <span>anchor</span>
            </DisclosureRow>
          </>,
        );
      });
      expect(metrics.animatedValueCount).toBe(0);
      expect(listenToPosition).not.toHaveBeenCalled();
    } finally {
      act(() => root.unmount());
      vi.unstubAllGlobals();
    }
  });
});
