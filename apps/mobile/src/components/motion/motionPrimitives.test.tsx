// @vitest-environment jsdom
import { act, createElement, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";

type TimingCallback = (finished?: boolean) => void;

const motionHarness = vi.hoisted(() => ({
  reducedMotion: false,
  appActive: true,
  reduceMotionListener: null as ((enabled: boolean) => void) | null,
  timingCalls: [] as Array<{ toValue: unknown; config: Record<string, unknown>; cb?: TimingCallback }>,
  delayCalls: [] as Array<{ delayMs: number; animation: unknown }>,
  repeatCalls: [] as Array<{ animation: unknown; reps: number; reverse: boolean }>,
  cancelCalls: [] as Array<unknown>,
}));

vi.mock("react-native", () => ({
  AccessibilityInfo: {
    addEventListener: (_event: string, listener: (enabled: boolean) => void) => {
      motionHarness.reduceMotionListener = listener;
      return {
        remove: () => {
          if (motionHarness.reduceMotionListener === listener) {
            motionHarness.reduceMotionListener = null;
          }
        },
      };
    },
  },
  View: (props: {
    readonly children?: ReactNode;
    readonly testID?: string;
    readonly accessibilityRole?: string;
    readonly accessibilityLabel?: string;
    readonly pointerEvents?: string;
    readonly style?: unknown;
  }) =>
    createElement(
      "div",
      {
        "data-testid": props.testID,
        role: props.accessibilityRole,
        "aria-label": props.accessibilityLabel,
        "data-pointer-events": props.pointerEvents,
      },
      props.children,
    ),
}));

vi.mock("../../lib/appState", () => ({
  useAppActive: () => motionHarness.appActive,
}));

vi.mock("react-native-reanimated", () => ({
  default: {
    View: (props: {
      readonly children?: ReactNode;
      readonly testID?: string;
      readonly pointerEvents?: string;
      readonly accessibilityElementsHidden?: boolean;
      readonly style?: unknown;
    }) =>
      createElement(
        "div",
        {
          "data-animated": "true",
          "data-testid": props.testID,
          "data-pointer-events": props.pointerEvents,
          "aria-hidden": props.accessibilityElementsHidden || undefined,
        },
        props.children,
      ),
  },
  Easing: {
    bezier: () => "ease-out-bezier",
    inOut: (fn: unknown) => fn,
    ease: "ease",
  },
  ReduceMotion: { System: "system" },
  useReducedMotion: () => motionHarness.reducedMotion,
  useSharedValue: (initial: number) => ({ value: initial }),
  useAnimatedStyle: (fn: () => Record<string, unknown>) => fn(),
  withTiming: (toValue: unknown, config: Record<string, unknown> = {}, cb?: TimingCallback) => {
    motionHarness.timingCalls.push({ toValue, config, cb });
    return toValue;
  },
  withDelay: (delayMs: number, animation: unknown) => {
    motionHarness.delayCalls.push({ delayMs, animation });
    return animation;
  },
  withSequence: (...steps: ReadonlyArray<unknown>) => steps[steps.length - 1],
  withRepeat: (animation: unknown, reps: number, reverse = false) => {
    motionHarness.repeatCalls.push({ animation, reps, reverse });
    return animation;
  },
  cancelAnimation: (shared: unknown) => {
    motionHarness.cancelCalls.push(shared);
  },
  runOnJS:
    <Args extends ReadonlyArray<unknown>>(fn: (...args: Args) => void) =>
    (...args: Args) => {
      fn(...args);
    },
}));

import {
  MOTION_DURATION_REDUCED_MS,
  MOTION_DURATION_REVEAL_MS,
  MOTION_MAX_TRANSLATE_Y_PX,
  MOTION_STAGGER_MAX_DELAY_MS,
  resolveRevealMotionConfig,
} from "./motionTokens";
import {
  MotionShimmerActiveContext,
  MotionShimmerBar,
  PerceivedLatencySkeleton,
  type PerceivedLatencySkeletonVariant,
} from "./PerceivedLatencySkeleton";
import { ScreenContentReveal } from "./ScreenContentReveal";
import { StaggeredSectionReveal } from "./StaggeredSectionReveal";

describe("motion primitives", () => {
  beforeEach(() => {
    vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
    motionHarness.reducedMotion = false;
    motionHarness.appActive = true;
    motionHarness.reduceMotionListener = null;
    motionHarness.timingCalls = [];
    motionHarness.delayCalls = [];
    motionHarness.repeatCalls = [];
    motionHarness.cancelCalls = [];
  });

  afterEach(() => {
    vi.unstubAllGlobals();
  });

  it("clamps standard reveal bounds and collapses motion under Reduce Motion", () => {
    const standard = resolveRevealMotionConfig({ reducedMotion: false });
    expect(standard.durationMs).toBe(MOTION_DURATION_REVEAL_MS);
    expect(standard.durationMs).toBeGreaterThanOrEqual(160);
    expect(standard.durationMs).toBeLessThanOrEqual(220);
    expect(standard.initialTranslateY).toBeGreaterThan(0);
    expect(standard.initialTranslateY).toBeLessThanOrEqual(MOTION_MAX_TRANSLATE_Y_PX);

    const clamped = resolveRevealMotionConfig({
      reducedMotion: false,
      distance: 40,
      delayMs: 500,
    });
    expect(clamped.initialTranslateY).toBe(MOTION_MAX_TRANSLATE_Y_PX);
    expect(clamped.delayMs).toBe(MOTION_STAGGER_MAX_DELAY_MS);

    const reduced = resolveRevealMotionConfig({
      reducedMotion: true,
      distance: 8,
      delayMs: 72,
    });
    expect(reduced.durationMs).toBe(MOTION_DURATION_REDUCED_MS);
    expect(reduced.durationMs).toBeLessThanOrEqual(100);
    expect(reduced.initialTranslateY).toBe(0);
    expect(reduced.delayMs).toBe(0);
  });

  it("paints cached ready content immediately without starting entrance timers", () => {
    const container = document.createElement("div");
    const root = createRoot(container);
    using _root = { [Symbol.dispose]: () => act(() => root.unmount()) };

    act(() => {
      root.render(
        <ScreenContentReveal loading={false} skeleton={<div data-testid="skel" />}>
          <div data-testid="live">Ready content</div>
        </ScreenContentReveal>,
      );
    });

    expect(container.querySelector('[data-testid="live"]')?.textContent).toBe("Ready content");
    expect(container.querySelector('[data-testid="skel"]')).toBeNull();
    expect(motionHarness.timingCalls).toHaveLength(0);
  });

  it("crossfades skeleton to content, disables shimmer on exit, and unmounts exiting overlay cleanly", () => {
    const container = document.createElement("div");
    const root = createRoot(container);
    using _root = { [Symbol.dispose]: () => act(() => root.unmount()) };

    act(() => {
      root.render(
        <ScreenContentReveal
          loading
          skeleton={<PerceivedLatencySkeleton variant="notes" testID="notes-skel" />}
        >
          <div data-testid="live">Loaded notes</div>
        </ScreenContentReveal>,
      );
    });

    expect(container.querySelector('[data-testid="notes-skel"]')).not.toBeNull();
    expect(container.querySelector('[data-testid="live"]')).toBeNull();
    expect(motionHarness.repeatCalls.length).toBeGreaterThan(0);

    motionHarness.repeatCalls = [];
    motionHarness.cancelCalls = [];
    motionHarness.timingCalls = [];

    act(() => {
      root.render(
        <ScreenContentReveal
          loading={false}
          skeleton={<PerceivedLatencySkeleton variant="notes" testID="notes-skel" />}
        >
          <div data-testid="live">Loaded notes</div>
        </ScreenContentReveal>,
      );
    });

    // Live content mounted, exiting skeleton mounted briefly as non-interactive overlay with shimmer cancelled.
    expect(container.querySelector('[data-testid="live"]')?.textContent).toBe("Loaded notes");
    expect(container.querySelector('[data-testid="notes-skel"]')).not.toBeNull();
    expect(motionHarness.repeatCalls).toHaveLength(0);
    expect(motionHarness.cancelCalls.length).toBeGreaterThan(0);

    // Completing the overlay exit timing unmounts the skeleton overlay completely.
    const exitCall = motionHarness.timingCalls.find((call) => call.cb !== undefined);
    expect(exitCall).toBeDefined();
    act(() => {
      exitCall?.cb?.(true);
    });
    expect(container.querySelector('[data-testid="notes-skel"]')).toBeNull();
  });

  it("drops fallback immediately when retainSkeletonOverlay is false (no dual-editor overlap)", () => {
    const container = document.createElement("div");
    const root = createRoot(container);
    using _root = { [Symbol.dispose]: () => act(() => root.unmount()) };

    act(() => {
      root.render(
        <ScreenContentReveal
          loading
          opacityOnly
          retainSkeletonOverlay={false}
          skeleton={<div data-testid="hydrating-composer" />}
        >
          <div data-testid="live-composer" />
        </ScreenContentReveal>,
      );
    });
    expect(container.querySelector('[data-testid="hydrating-composer"]')).not.toBeNull();

    act(() => {
      root.render(
        <ScreenContentReveal
          loading={false}
          opacityOnly
          retainSkeletonOverlay={false}
          skeleton={<div data-testid="hydrating-composer" />}
        >
          <div data-testid="live-composer" />
        </ScreenContentReveal>,
      );
    });

    expect(container.querySelector('[data-testid="hydrating-composer"]')).toBeNull();
    expect(container.querySelector('[data-testid="live-composer"]')).not.toBeNull();
    // Opacity-only reveal runs one timing call (no translateY animation).
    expect(motionHarness.timingCalls).toHaveLength(1);
  });

  it("respects Reduce Motion (opacity-only <= 100ms, static shimmer, zero translateY)", () => {
    motionHarness.reducedMotion = true;
    const container = document.createElement("div");
    const root = createRoot(container);
    using _root = { [Symbol.dispose]: () => act(() => root.unmount()) };

    act(() => {
      root.render(
        <ScreenContentReveal loading skeleton={<MotionShimmerBar />}>
          <div data-testid="live">Content</div>
        </ScreenContentReveal>,
      );
    });
    expect(motionHarness.repeatCalls).toHaveLength(0);

    motionHarness.timingCalls = [];
    act(() => {
      root.render(
        <ScreenContentReveal loading={false} skeleton={<MotionShimmerBar />}>
          <div data-testid="live">Content</div>
        </ScreenContentReveal>,
      );
    });

    expect(motionHarness.timingCalls.length).toBeGreaterThan(0);
    for (const call of motionHarness.timingCalls) {
      expect(Number(call.config.duration)).toBeLessThanOrEqual(100);
    }
  });

  it("stops shimmer loops when ancestor deactivates and cancels active shimmer on unmount", () => {
    const container = document.createElement("div");
    const root = createRoot(container);

    act(() => {
      root.render(
        <MotionShimmerActiveContext value={true}>
          <MotionShimmerBar />
        </MotionShimmerActiveContext>,
      );
    });
    expect(motionHarness.repeatCalls).toHaveLength(1);

    motionHarness.cancelCalls = [];
    act(() => {
      root.render(
        <MotionShimmerActiveContext value={false}>
          <MotionShimmerBar />
        </MotionShimmerActiveContext>,
      );
    });
    expect(motionHarness.cancelCalls.length).toBeGreaterThan(0);

    // Re-activate and verify unmount cancels the active UI-thread loop cleanly.
    act(() => {
      root.render(
        <MotionShimmerActiveContext value={true}>
          <MotionShimmerBar />
        </MotionShimmerActiveContext>,
      );
    });
    motionHarness.cancelCalls = [];
    act(() => {
      root.unmount();
    });
    expect(motionHarness.cancelCalls.length).toBeGreaterThan(0);
  });

  it("renders every skeleton variant and caps StaggeredSectionReveal delay", () => {
    const variants: ReadonlyArray<PerceivedLatencySkeletonVariant> = [
      "conversation",
      "conversation-compact",
      "bot-hub",
      "file-tree",
      "code-file",
      "terminal",
      "notes",
      "decisions",
      "preview",
    ];
    const container = document.createElement("div");
    const root = createRoot(container);
    using _root = { [Symbol.dispose]: () => act(() => root.unmount()) };

    act(() => {
      root.render(
        <div>
          {variants.map((variant) => (
            <PerceivedLatencySkeleton key={variant} variant={variant} testID={`skel-${variant}`} />
          ))}
          <StaggeredSectionReveal index={10} testID="staggered">
            <span>Section</span>
          </StaggeredSectionReveal>
        </div>,
      );
    });

    for (const variant of variants) {
      expect(container.querySelector(`[data-testid="skel-${variant}"]`)).not.toBeNull();
    }
    expect(container.querySelector('[data-testid="staggered"]')?.textContent).toBe("Section");
    expect(motionHarness.delayCalls.every((call) => call.delayMs <= MOTION_STAGGER_MAX_DELAY_MS)).toBe(true);
  });
});
