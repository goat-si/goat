// @vitest-environment jsdom
import { act, createContext, createElement, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";

const rnHarness = vi.hoisted(() => {
  let state = "active";
  const listeners = new Set<(next: string) => void>();
  let loopStarts = 0;
  let loopStops = 0;
  return {
    get state() {
      return state;
    },
    setState(next: string) {
      state = next;
      for (const listener of listeners) listener(next);
    },
    listeners,
    get loopStarts() {
      return loopStarts;
    },
    get loopStops() {
      return loopStops;
    },
    incStart() {
      loopStarts += 1;
    },
    incStop() {
      loopStops += 1;
    },
    reset() {
      state = "active";
      loopStarts = 0;
      loopStops = 0;
    },
  };
});

vi.mock("react-native", () => {
  class AnimatedValue {
    value: number;
    constructor(v: number) {
      this.value = v;
    }
    setValue(v: number) {
      this.value = v;
    }
  }
  return {
    Platform: { OS: "ios" },
    AppState: {
      get currentState() {
        return rnHarness.state;
      },
      addEventListener: (_type: string, listener: (next: string) => void) => {
        rnHarness.listeners.add(listener);
        return { remove: () => rnHarness.listeners.delete(listener) };
      },
    },
    AccessibilityInfo: {
      isReduceMotionEnabled: async () => false,
      addEventListener: () => ({ remove: () => {} }),
    },
    Animated: {
      Value: AnimatedValue,
      View: ({ children }: { children?: ReactNode }) => createElement("div", null, children),
      timing: () => ({}),
      sequence: () => ({}),
      loop: () => ({
        start: () => rnHarness.incStart(),
        stop: () => rnHarness.incStop(),
      }),
    },
    Easing: { inOut: (fn: unknown) => fn, ease: (v: number) => v },
    View: ({ children }: { children?: ReactNode }) => createElement("div", null, children),
    Text: ({ children }: { children?: ReactNode }) => createElement("span", null, children),
    Pressable: ({ children, onPress }: { children?: ReactNode; onPress?: () => void }) =>
      createElement("button", { onClick: onPress }, children),
  };
});

vi.mock("react-native-safe-area-context", () => ({
  useSafeAreaInsets: () => ({ top: 0, bottom: 0, left: 0, right: 0 }),
}));

vi.mock("../i18n/safeGT", () => ({
  useSafeGT: () => (source: string, vars?: Record<string, unknown>) =>
    source.replace(/\{(\w+)\}/g, (_m, k: string) => String(vars?.[k] ?? "")),
}));

vi.mock("../components/ui/AppText", () => ({
  AppText: ({ children }: { children?: ReactNode }) => createElement("span", null, children),
}));

vi.mock("../components/ui/AppSymbol", () => ({
  SymbolView: () => null,
}));

vi.mock("../features/settings/appearance/useScaledTextRole", () => ({
  useScaledTextRole: () => ({ fontSize: 13, lineHeight: 18 }),
}));

vi.mock("../features/voice-input/LivePresenceOrb", () => ({
  LiveGlyph: () => null,
}));

vi.mock("../features/goat-bot/goatBotUnread", () => ({
  goatBotUnreadMark: (rows: ReadonlyArray<{ id: string }>) =>
    rows.length > 0 ? { firstId: rows[0]!.id, count: 1, ids: [rows[0]!.id] } : null,
}));

vi.mock("../features/settings/appearance/AppearancePreferencesProvider", () => ({
  useAppearancePreferences: () => ({}),
}));

vi.mock("../features/settings/appearance/useHostAppearance", () => ({
  useHostAppearance: () => ({}),
}));

import { PaneVisibilityProvider } from "../lib/paneVisibility";
import {
  registerRouteFocusNavigationContext,
  type RouteFocusSource,
} from "../lib/routeFocusContext";
import { ShimmerBlock } from "../components/ui/ShimmerSkeleton";
import { HostAppearanceReviewBanner } from "../features/settings/appearance/HostAppearanceBridge";
import { LiveDock } from "../features/voice-input/LiveDock";
import { useGoatBotUnread } from "../features/goat-bot/GoatBotUnreadMarker";

const TestNavContext = createContext<RouteFocusSource | undefined>(undefined);

function makeFakeNav() {
  let focused = true;
  const listeners = { focus: new Set<() => void>(), blur: new Set<() => void>() };
  return {
    source: {
      isFocused: () => focused,
      addListener: (type: "focus" | "blur", listener: () => void) => {
        listeners[type].add(listener);
        return () => listeners[type].delete(listener);
      },
    } satisfies RouteFocusSource,
    setFocused(next: boolean) {
      focused = next;
      act(() => {
        for (const fn of listeners[next ? "focus" : "blur"]) fn();
      });
    },
  };
}

describe("RN mobile CPU spin regression guards", () => {
  beforeEach(() => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    rnHarness.reset();
    registerRouteFocusNavigationContext(TestNavContext);
  });

  afterEach(() => {
    registerRouteFocusNavigationContext(undefined);
    vi.useRealTimers();
  });

  it("stops ShimmerBlock Animated.loop when route blurs or pane hides (retained iOS tab)", async () => {
    const nav = makeFakeNav();
    const root = createRoot(document.createElement("div"));
    await act(async () => {
      root.render(
        <TestNavContext.Provider value={nav.source}>
          <PaneVisibilityProvider visible={true}>
            <ShimmerBlock />
          </PaneVisibilityProvider>
        </TestNavContext.Provider>,
      );
      await Promise.resolve();
    });
    expect(rnHarness.loopStarts).toBe(1);
    expect(rnHarness.loopStops).toBe(0);

    // Blurring route stops loop immediately.
    nav.setFocused(false);
    expect(rnHarness.loopStops).toBe(1);

    // Refocusing restarts, then hiding retained iOS pane stops it again.
    nav.setFocused(true);
    expect(rnHarness.loopStarts).toBe(2);
    await act(async () => {
      root.render(
        <TestNavContext.Provider value={nav.source}>
          <PaneVisibilityProvider visible={false}>
            <ShimmerBlock />
          </PaneVisibilityProvider>
        </TestNavContext.Provider>,
      );
    });
    expect(rnHarness.loopStops).toBe(2);
    act(() => root.unmount());
  });

  it("stops HostAppearanceReviewBanner 500ms timer on background and after countdown expires", () => {
    vi.useFakeTimers();
    vi.setSystemTime(1_700_000_000_000);
    const setIntervalSpy = vi.spyOn(globalThis, "setInterval");
    const clearIntervalSpy = vi.spyOn(globalThis, "clearInterval");
    const root = createRoot(document.createElement("div"));
    const expiresAt = new Date(1_700_000_002_000).toISOString();

    act(() =>
      root.render(
        createElement(HostAppearanceReviewBanner, {
          settings: {} as never,
          review: {
            expiresAt,
            applied: { themeId: null },
          } as never,
          onKeep: () => {},
          onUndo: () => {},
        }),
      ),
    );
    expect(setIntervalSpy).toHaveBeenCalledTimes(1);

    // Backgrounding immediately clears the 500ms countdown interval.
    act(() => rnHarness.setState("background"));
    expect(clearIntervalSpy).toHaveBeenCalledTimes(1);

    // Returning active restarts, and reaching 0s stops the interval permanently.
    act(() => rnHarness.setState("active"));
    expect(setIntervalSpy).toHaveBeenCalledTimes(2);
    act(() => vi.advanceTimersByTime(2_500));
    expect(clearIntervalSpy).toHaveBeenCalledTimes(2);

    act(() => root.unmount());
    setIntervalSpy.mockRestore();
    clearIntervalSpy.mockRestore();
  });

  it("runs zero 1s timers in compact LiveDock and pauses non-compact LiveDock in background", () => {
    vi.useFakeTimers();
    const setIntervalSpy = vi.spyOn(globalThis, "setInterval");
    const clearIntervalSpy = vi.spyOn(globalThis, "clearInterval");
    const root = createRoot(document.createElement("div"));
    const baseProps = {
      glyph: "mic" as const,
      label: "Listening",
      needsYou: false,
      startedAtMs: Date.now() - 5000,
      muted: false,
      canStop: false,
      onMute: () => {},
      onStop: () => {},
      onType: () => {},
      onEnd: () => {},
    };

    // Compact dock hides elapsed label -> zero intervals.
    act(() => root.render(createElement(LiveDock, { ...baseProps, compact: true })));
    expect(setIntervalSpy).not.toHaveBeenCalled();

    // Expanded dock arms 1s timer and clears it on background.
    act(() => root.render(createElement(LiveDock, { ...baseProps, compact: false })));
    expect(setIntervalSpy).toHaveBeenCalledTimes(1);
    act(() => rnHarness.setState("background"));
    expect(clearIntervalSpy).toHaveBeenCalledTimes(1);

    act(() => root.unmount());
    setIntervalSpy.mockRestore();
    clearIntervalSpy.mockRestore();
  });

  it("does not re-render GoatBotScreen on repeated onViewable callbacks while unread divider stays visible", () => {
    let renders = 0;
    let onViewableFn: ((indexes: ReadonlyArray<number>) => void) | null = null;
    const rows = [{ kind: "bot", id: "m-1" }] as never;
    const snapshot = { key: "visit-1", readUpTo: null, newestAtOpen: null, away: [] };

    function Probe() {
      renders += 1;
      const unread = useGoatBotUnread(rows, snapshot);
      onViewableFn = unread.onViewable;
      return null;
    }

    const root = createRoot(document.createElement("div"));
    act(() => root.render(createElement(Probe)));
    const afterMount = renders;

    // First onViewable settles the divider (1 render expected).
    act(() => onViewableFn?.([0, 1]));
    const afterFirstSettle = renders;
    expect(afterFirstSettle).toBeGreaterThanOrEqual(afterMount);

    // 20 subsequent scroll viewability ticks with divider still visible must not churn renders
    // (at most 1 React eager-bailout check, 0 renders across the remaining 19 calls).
    for (let i = 0; i < 20; i += 1) {
      act(() => onViewableFn?.([0, 1]));
    }
    expect(renders).toBeLessThanOrEqual(afterFirstSettle + 1);
    act(() => root.unmount());
  });
});
