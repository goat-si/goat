// @vitest-environment jsdom
import { act, Profiler, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { describe, expect, it, vi } from "vite-plus/test";

const metrics = vi.hoisted(() => ({
  sharedValueCount: 0,
  animatedStyleCount: 0,
  animatedReactionCount: 0,
  windowDimensionsCount: 0,
  lastSwipeableProps: null as Record<string, unknown> | null,
  lastLayoutCallback: null as ((event: { nativeEvent: { layout: { width: number; height: number } } }) => void) | null,
}));

vi.mock("react-native", () => ({
  Platform: { OS: "ios" },
  Pressable: ({ children }: { children?: ReactNode }) => <button type="button">{children}</button>,
  View: ({
    children,
    onLayout,
    style,
  }: {
    children?: ReactNode;
    onLayout?: (event: { nativeEvent: { layout: { width: number; height: number } } }) => void;
    style?: unknown;
  }) => {
    if (onLayout) metrics.lastLayoutCallback = onLayout;
    const width =
      style && typeof style === "object" && "width" in style ? String((style as { width?: unknown }).width) : "";
    return <div data-width={width}>{children}</div>;
  },
  useWindowDimensions: () => {
    metrics.windowDimensionsCount += 1;
    return { width: 390, height: 844, scale: 3, fontScale: 1 };
  },
}));

vi.mock("expo-haptics", () => ({
  impactAsync: vi.fn(),
  ImpactFeedbackStyle: { Medium: "medium" },
}));

vi.mock("../../components/ui/AppSymbol", () => ({
  SymbolView: () => <span data-symbol />,
}));

vi.mock("../../components/ui/AppText", () => ({
  AppText: ({ children }: { children?: ReactNode }) => <span>{children}</span>,
}));

vi.mock("../../components/ui/Menu", () => ({
  Menu: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
}));

vi.mock("../settings/appearance/useScaledTextRole", () => ({
  useScaledTextRole: () => ({ fontSize: 12, lineHeight: 16 }),
}));

vi.mock("./thread-dismissal", () => ({
  registerThreadDismissal: () => () => {},
}));

vi.mock("react-native-gesture-handler/ReanimatedSwipeable", () => ({
  default: (props: Record<string, unknown> & { children?: ReactNode }) => {
    metrics.lastSwipeableProps = props;
    const renderRightActions = props.renderRightActions as
      | ((progress: unknown, translation: unknown, methods: unknown) => ReactNode)
      | undefined;
    const translation = { value: 0, set: () => {} };
    const progress = { value: 0, set: () => {} };
    const methods = { close: () => {}, reset: () => {}, openLeft: () => {}, openRight: () => {} };
    return (
      <div data-swipeable>
        <div data-right-actions>{renderRightActions?.(progress, translation, methods)}</div>
        {props.children}
      </div>
    );
  },
}));

vi.mock("react-native-reanimated", () => ({
  default: {
    View: ({ children }: { children?: ReactNode }) => <div data-animated>{children}</div>,
  },
  cancelAnimation: () => {},
  Easing: { out: () => () => 0, cubic: () => 0 },
  Extrapolation: { CLAMP: "clamp" },
  ReduceMotion: { System: "system" },
  interpolate: () => 0,
  runOnJS: (fn: (...args: unknown[]) => unknown) => fn,
  runOnUI: (fn: (...args: unknown[]) => unknown) => fn,
  useAnimatedReaction: () => {
    metrics.animatedReactionCount += 1;
  },
  useAnimatedStyle: () => {
    metrics.animatedStyleCount += 1;
    return {};
  },
  useSharedValue: <T,>(initial: T) => {
    metrics.sharedValueCount += 1;
    return {
      value: initial,
      set(next: T) {
        this.value = next;
      },
    };
  },
  withTiming: <T,>(toValue: T) => toValue,
}));

import { THREAD_SWIPE_ACTIONS_WIDTH, ThreadSwipeable } from "./thread-swipe-actions";

describe("ThreadSwipeable resting churn", () => {
  it("avoids onLayout setState commits and defers swipe action worklets until swipe starts", () => {
    vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
    metrics.sharedValueCount = 0;
    metrics.animatedStyleCount = 0;
    metrics.animatedReactionCount = 0;
    metrics.windowDimensionsCount = 0;
    metrics.lastSwipeableProps = null;
    metrics.lastLayoutCallback = null;

    const host = document.createElement("div");
    const root = createRoot(host);
    const commits = vi.fn();
    const element = (
      <Profiler id="swipeable" onRender={commits}>
        <ThreadSwipeable
          backgroundColor="#ffffff"
          fullSwipeWidth={390}
          onDelete={() => {}}
          primaryAction={{
            accessibilityLabel: "Archive",
            icon: "archivebox",
            label: "Archive",
            onPress: () => {},
          }}
          threadKey="thr-1"
          threadTitle="Thread 1"
        >
          {() => <span>row body</span>}
        </ThreadSwipeable>
      </Profiler>
    );

    try {
      act(() => root.render(element));
      expect(commits).toHaveBeenCalledTimes(1);
      // Resting row must keep Reanimated allocations minimal and defer ThreadSwipeActions worklets.
      expect(metrics.sharedValueCount).toBeLessThanOrEqual(3);
      expect(metrics.animatedStyleCount).toBeLessThanOrEqual(1);
      expect(metrics.animatedReactionCount).toBe(0);
      expect(metrics.windowDimensionsCount).toBe(0);
      expect(host.querySelectorAll("[data-symbol]")).toHaveLength(0);
      // Width placeholder preserves ReanimatedSwipeable rightWidth measurement before actions mount.
      const rightActions = host.querySelector("[data-right-actions]");
      expect(rightActions?.querySelector(`[data-width="${THREAD_SWIPE_ACTIONS_WIDTH}"]`)).not.toBeNull();

      // onLayout must not trigger a React re-render commit.
      expect(metrics.lastLayoutCallback).not.toBeNull();
      act(() => {
        metrics.lastLayoutCallback!({ nativeEvent: { layout: { width: 390, height: 64 } } });
      });
      expect(commits).toHaveBeenCalledTimes(1);

      // Starting a left swipe mounts the real action buttons lazily; closing unmounts them again.
      act(() => {
        (metrics.lastSwipeableProps?.onSwipeableOpenStartDrag as ((dir?: string) => void) | undefined)?.("left");
      });
      expect(host.querySelectorAll("[data-symbol]")).toHaveLength(2);
      expect(metrics.animatedReactionCount).toBeGreaterThan(0);

      act(() => {
        (metrics.lastSwipeableProps?.onSwipeableClose as (() => void) | undefined)?.();
      });
      expect(host.querySelectorAll("[data-symbol]")).toHaveLength(0);
    } finally {
      act(() => root.unmount());
      vi.unstubAllGlobals();
    }
  });
});
