// @vitest-environment jsdom
import { act, createElement, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { beforeEach, describe, expect, it, vi } from "vite-plus/test";

const mocks = vi.hoisted(() => {
  let reduceMotionEnabled = false;
  let appState = "active";
  let listener: ((enabled: boolean) => void) | null = null;
  const appStateListeners = new Set<(next: string) => void>();
  const loopStart = vi.fn();
  const loopStop = vi.fn();
  const animatedLoop = vi.fn(() => ({ start: loopStart, stop: loopStop }));
  const animatedTiming = vi.fn(() => ({}));
  const animatedSequence = vi.fn(() => ({}));
  const removeListener = vi.fn(() => {
    listener = null;
  });

  return {
    get reduceMotionEnabled() {
      return reduceMotionEnabled;
    },
    set reduceMotionEnabled(value: boolean) {
      reduceMotionEnabled = value;
    },
    get appState() {
      return appState;
    },
    emitAppState(next: string) {
      appState = next;
      for (const fn of appStateListeners) fn(next);
    },
    addAppStateListener(fn: (next: string) => void) {
      appStateListeners.add(fn);
      return { remove: () => appStateListeners.delete(fn) };
    },
    emitReduceMotionChanged(enabled: boolean) {
      reduceMotionEnabled = enabled;
      listener?.(enabled);
    },
    setListener(fn: ((enabled: boolean) => void) | null) {
      listener = fn;
    },
    loopStart,
    loopStop,
    animatedLoop,
    animatedTiming,
    animatedSequence,
    removeListener,
  };
});

vi.mock("react-native", () => {
  class MockAnimatedValue {
    value: number;
    constructor(initial: number) {
      this.value = initial;
    }
    setValue(next: number) {
      this.value = next;
    }
  }
  return {
    AppState: {
      get currentState() {
        return mocks.appState;
      },
      addEventListener: (_event: string, handler: (next: string) => void) =>
        mocks.addAppStateListener(handler),
    },
    AccessibilityInfo: {
      isReduceMotionEnabled: () => Promise.resolve(mocks.reduceMotionEnabled),
      addEventListener: (event: string, handler: (enabled: boolean) => void) => {
        if (event === "reduceMotionChanged") {
          mocks.setListener(handler);
        }
        return { remove: mocks.removeListener };
      },
    },
    Animated: {
      Value: MockAnimatedValue,
      View: (props: { children?: ReactNode; style?: unknown }) =>
        createElement("div", { "data-testid": "animated-shimmer", "data-animated": "true" }, props.children),
      loop: mocks.animatedLoop,
      sequence: mocks.animatedSequence,
      timing: mocks.animatedTiming,
    },
    Easing: {
      ease: (t: number) => t,
      inOut: (fn: (t: number) => number) => fn,
    },
    View: (props: {
      children?: ReactNode;
      accessibilityLabel?: string;
      accessibilityRole?: string;
      accessibilityElementsHidden?: boolean;
    }) =>
      createElement(
        "div",
        {
          "data-testid": props.accessibilityElementsHidden ? "static-shimmer" : undefined,
          "aria-label": props.accessibilityLabel,
          role: props.accessibilityRole,
        },
        props.children,
      ),
  };
});

vi.mock("./AppText", () => ({
  AppText: (props: { children?: ReactNode }) => createElement("span", null, props.children),
}));

import { SafeGTContext } from "../../i18n/safeGT";
import { ShimmerBlock, ThreadDetailSkeleton, ThreadListSkeleton } from "./ShimmerSkeleton";

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

describe("ShimmerSkeleton reduced motion and localization", () => {
  beforeEach(() => {
    mocks.reduceMotionEnabled = false;
    mocks.emitAppState("active");
    mocks.setListener(null);
    mocks.loopStart.mockClear();
    mocks.loopStop.mockClear();
    mocks.animatedLoop.mockClear();
    mocks.animatedTiming.mockClear();
    mocks.removeListener.mockClear();
  });

  it("renders a static shimmer block with zero Animated.loop calls when reduce motion is enabled", async () => {
    mocks.reduceMotionEnabled = true;
    const host = document.createElement("div");
    const root = createRoot(host);

    await act(async () => {
      root.render(<ShimmerBlock />);
    });

    // Shared reduceMotion store starts safe-reduced and stays static when reduce motion is true.
    expect(host.querySelector('[data-testid="static-shimmer"]')).not.toBeNull();
    expect(host.querySelector('[data-testid="animated-shimmer"]')).toBeNull();
    expect(mocks.animatedLoop).not.toHaveBeenCalled();

    act(() => root.unmount());
    expect(mocks.removeListener).toHaveBeenCalled();
  });

  it("uses native driver, pauses on backgrounding, and stops when reduceMotionChanged flips to true", async () => {
    const host = document.createElement("div");
    const root = createRoot(host);

    await act(async () => {
      root.render(<ShimmerBlock animated={false} />);
    });
    expect(mocks.animatedLoop).not.toHaveBeenCalled();
    expect(host.querySelector('[data-testid="static-shimmer"]')).not.toBeNull();

    await act(async () => {
      root.render(<ShimmerBlock animated />);
    });
    expect(mocks.animatedLoop).toHaveBeenCalledOnce();
    expect(mocks.animatedTiming).toHaveBeenCalledWith(
      expect.anything(),
      expect.objectContaining({ useNativeDriver: true }),
    );
    expect(host.querySelector('[data-testid="animated-shimmer"]')).not.toBeNull();

    await act(async () => {
      mocks.emitAppState("background");
    });
    expect(mocks.loopStop).toHaveBeenCalled();
    expect(host.querySelector('[data-testid="static-shimmer"]')).not.toBeNull();

    await act(async () => {
      mocks.emitAppState("active");
    });
    expect(host.querySelector('[data-testid="animated-shimmer"]')).not.toBeNull();

    await act(async () => {
      mocks.emitReduceMotionChanged(true);
    });
    expect(mocks.loopStop).toHaveBeenCalled();
    expect(host.querySelector('[data-testid="static-shimmer"]')).not.toBeNull();

    act(() => root.unmount());
  });

  it("keeps a covered thread list skeleton static with no Animated.loop", async () => {
    const host = document.createElement("div");
    const root = createRoot(host);

    await act(async () => {
      root.render(<ThreadListSkeleton rows={2} animated={false} />);
    });
    expect(mocks.animatedLoop).not.toHaveBeenCalled();
    expect(host.querySelector('[data-testid="animated-shimmer"]')).toBeNull();

    await act(async () => {
      root.render(<ThreadListSkeleton rows={2} />);
    });
    expect(mocks.animatedLoop).toHaveBeenCalled();

    await act(async () => {
      root.render(<ThreadListSkeleton rows={2} animated={false} />);
    });
    expect(mocks.loopStop).toHaveBeenCalled();
    expect(host.querySelector('[data-testid="animated-shimmer"]')).toBeNull();

    act(() => root.unmount());
  });

  it("localizes ThreadListSkeleton and ThreadDetailSkeleton accessibility labels via SafeGTContext", async () => {
    const host = document.createElement("div");
    const root = createRoot(host);

    await act(async () => {
      root.render(
        <SafeGTContext.Provider value={(source) => `[i18n:${source}]`}>
          <ThreadListSkeleton rows={1} />
          <ThreadDetailSkeleton count={1} />
        </SafeGTContext.Provider>,
      );
    });

    expect(host.querySelector('[aria-label="[i18n:Loading threads…]"]')).not.toBeNull();
    expect(host.querySelector('[aria-label="[i18n:Loading conversation…]"]')).not.toBeNull();

    act(() => root.unmount());
  });
});
