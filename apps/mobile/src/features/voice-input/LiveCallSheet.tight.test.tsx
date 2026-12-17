// @vitest-environment jsdom
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { describe, expect, it, vi } from "vite-plus/test";

const harness = vi.hoisted(() => ({ viewport: null as unknown, keyboard: 0 }));

vi.mock("react-native", async () => {
  const { createElement } = await import("react");
  const box = (tag: string) => (props: Record<string, unknown> & { children?: ReactNode }) =>
    createElement(
      tag,
      {
        "data-testid": props.testID,
        "data-live": props.accessibilityLiveRegion,
        "data-persist": props.keyboardShouldPersistTaps,
        "aria-label": props.accessibilityLabel,
        onClick: props.onPress,
        "data-style": JSON.stringify(props.style ?? null),
      },
      props.children,
    );
  return {
    View: box("div"),
    ScrollView: box("section"),
    Pressable: box("button"),
    Text: box("span"),
    useWindowDimensions: () => ({ width: 960, height: 600, scale: 2, fontScale: 1 }),
  };
});
vi.mock("react-native-gesture-handler", () => {
  const chain = { activeOffsetY: () => chain, onEnd: () => chain };
  return { Gesture: { Pan: () => chain }, GestureDetector: (props: { children: ReactNode }) => props.children };
});
vi.mock("react-native-reanimated", () => ({ runOnJS: (fn: unknown) => fn }));
vi.mock("react-native-safe-area-context", () => ({ useSafeAreaInsets: () => ({ top: 24, bottom: 0, left: 0, right: 0 }) }));
vi.mock("react-native-keyboard-controller", () => ({
  useKeyboardState: (select: (state: { isVisible: boolean; height: number }) => unknown) =>
    select({ isVisible: harness.keyboard > 0, height: harness.keyboard }),
}));
vi.mock("../../i18n/safeGT", () => ({ useSafeGT: () => (text: string) => text }));
vi.mock("../../native/adaptive-layout-context", () => ({
  useAdaptiveViewport: () => harness.viewport,
  useWindowDetailFrame: () => null,
}));
vi.mock("../../state/liveTimeline", () => ({ liveNow: () => 0 }));
vi.mock("./LiveDock", () => ({
  formatLiveElapsed: () => "0:01",
  LiveDock: (props: { compact?: boolean }) => <div data-testid="live-dock" data-compact={String(props.compact === true)} />,
}));
vi.mock("./LivePresenceOrb", () => ({ LiveGlyph: () => null, LivePresenceOrb: () => null }));
vi.mock("./LiveThreadPreviewSheet", () => ({ LiveThreadPreviewSheet: () => null }));
vi.mock("./LiveTranscriptList", () => ({ LiveTranscriptList: () => <div data-testid="live-transcript" /> }));

import { deriveAdaptiveViewport, LIVE_PANEL_CONTROLS_MIN_HEIGHT } from "../../lib/adaptive-viewport";
import { LiveCallSheet, type LiveSheetMode } from "./LiveCallSheet";

const noop = () => {};

async function render(mode: LiveSheetMode, errorCause?: string) {
  const container = document.createElement("div");
  const root = createRoot(container);
  await act(async () =>
    root.render(
      <LiveCallSheet
        mode={mode}
        target={{ environmentId: "env", threadId: "thr", title: "Release readiness" } as never}
        computer="Mac"
        items={[]}
        state="listening"
        status={{ glyph: "mic", label: "Listening" }}
        needsYou={false}
        errorCause={errorCause as never}
        muted={false}
        speaker
        level={{ value: 0 } as never}
        animate={false}
        onCollapse={noop}
        onStart={noop}
        onOpenSettings={noop}
        onMute={noop}
        onSpeaker={noop}
        onStop={noop}
        onType={noop}
        onEnd={noop}
        onClose={noop}
        onOpenThread={noop}
      />,
    ),
  );
  return { container, unmount: () => act(async () => root.unmount()) };
}

describe("Live panel above the keyboard in a short tablet window", () => {
  // 960 x 600 Android tablet window with a 400 dp keyboard: the panel gets 152, less than the
  // header and controls need, so it scrolls instead of clipping.
  harness.viewport = deriveAdaptiveViewport({
    width: 960,
    height: 600,
    platform: "android",
    safeArea: { top: 24, bottom: 0, left: 0, right: 0 },
  });

  it("keeps the disclosure and both actions of the consent step reachable in a scroll", async () => {
    harness.keyboard = 400;
    const view = await render("consent");
    try {
      const panel = view.container.querySelector('[data-testid="live-call-panel"]');
      expect(JSON.parse(panel?.getAttribute("data-style") ?? "{}").height).toBeLessThan(LIVE_PANEL_CONTROLS_MIN_HEIGHT);
      const scroll = view.container.querySelector('[data-testid="live-call-tight-scroll"]');
      expect(scroll?.textContent).toContain("Recent messages go to the voice provider.");
      const labels = [...(scroll?.querySelectorAll("button") ?? [])].map((button) => button.textContent);
      expect(labels).toEqual(expect.arrayContaining(["Start call", "Close"]));
      // With the composer's keyboard up, the first tap reaches the control instead of only hiding the keyboard.
      expect(scroll?.getAttribute("data-persist")).toBe("handled");
    } finally {
      await view.unmount();
    }
  });

  it("scrolls the consent and recovery steps at the 200 boundary too", async () => {
    // A 13-inch iPad in landscape with a 750 pt keyboard: the panel keeps exactly 200 for the call
    // controls, which leaves a disclosure or two rows of recovery buttons too little room.
    const saved = harness.viewport;
    harness.viewport = deriveAdaptiveViewport({
      width: 1366,
      height: 1024,
      platform: "ios",
      isPad: true,
      safeArea: { top: 24, bottom: 20, left: 0, right: 0 },
    });
    harness.keyboard = 750;
    try {
      for (const [mode, cause, labels] of [
        ["consent", undefined, ["Start call", "Close"]],
        ["error", "mic_denied", ["Open Settings", "Try again", "Close"]],
      ] as const) {
        const view = await render(mode, cause);
        try {
          const panel = view.container.querySelector('[data-testid="live-call-panel"]');
          expect(JSON.parse(panel?.getAttribute("data-style") ?? "{}").height).toBe(LIVE_PANEL_CONTROLS_MIN_HEIGHT);
          const scroll = view.container.querySelector('[data-testid="live-call-tight-scroll"]');
          expect([...(scroll?.querySelectorAll("button") ?? [])].map((button) => button.textContent)).toEqual(
            expect.arrayContaining([...labels]),
          );
        } finally {
          await view.unmount();
        }
      }
    } finally {
      harness.viewport = saved;
    }
  });

  it("gives an active call its compact controls and moves the status into the header", async () => {
    harness.keyboard = 400;
    const view = await render("call");
    try {
      expect(view.container.querySelector('[data-testid="live-transcript"]')).toBeNull();
      const dock = view.container.querySelector('[data-testid="live-call-tight-scroll"] [data-testid="live-dock"]');
      expect(dock?.getAttribute("data-compact")).toBe("true");
      expect(view.container.querySelector('[data-live="polite"]')?.textContent).toBe("Listening");
    } finally {
      await view.unmount();
    }
  });

  it("keeps the full panel without a keyboard", async () => {
    harness.keyboard = 0;
    const view = await render("call");
    try {
      expect(view.container.querySelector('[data-testid="live-call-tight-scroll"]')).toBeNull();
      expect(view.container.querySelector('[data-testid="live-transcript"]')).not.toBeNull();
      expect(view.container.querySelector('[data-testid="live-dock"]')?.getAttribute("data-compact")).toBe("false");
    } finally {
      await view.unmount();
    }
  });
});
