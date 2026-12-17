// @vitest-environment jsdom
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vite-plus/test";
import type { SharedValue } from "react-native-reanimated";

const mockAnim = vi.hoisted(() => ({
  cancel: vi.fn(),
  repeat: vi.fn((value: unknown) => value),
  spring: vi.fn((value: unknown) => value),
  timing: vi.fn((value: unknown) => value),
  screenColor: "#fbfcfd",
}));

vi.mock("@tabler/icons-react-native/IconAlertCircle", () => ({ default: () => <i data-glyph="alert" /> }));
vi.mock("@tabler/icons-react-native/IconBan", () => ({ default: () => null }));
vi.mock("@tabler/icons-react-native/IconBook", () => ({ default: () => null }));
vi.mock("@tabler/icons-react-native/IconCheck", () => ({ default: () => null }));
vi.mock("@tabler/icons-react-native/IconChevronDown", () => ({ default: () => null }));
vi.mock("@tabler/icons-react-native/IconChevronRight", () => ({ default: () => null }));
vi.mock("@tabler/icons-react-native/IconDots", () => ({ default: () => null }));
vi.mock("@tabler/icons-react-native/IconFileText", () => ({ default: () => null }));
vi.mock("@tabler/icons-react-native/IconGitBranch", () => ({ default: () => null }));
vi.mock("@tabler/icons-react-native/IconKeyboard", () => ({ default: () => null }));
vi.mock("@tabler/icons-react-native/IconMicrophone", () => ({ default: () => null }));
vi.mock("@tabler/icons-react-native/IconMicrophoneOff", () => ({ default: () => <i data-glyph="micOff" /> }));
vi.mock("@tabler/icons-react-native/IconPhoneOff", () => ({ default: () => null }));
vi.mock("@tabler/icons-react-native/IconPlayerStopFilled", () => ({ default: () => null }));
vi.mock("@tabler/icons-react-native/IconPlug", () => ({ default: () => null }));
vi.mock("@tabler/icons-react-native/IconPointer", () => ({ default: () => null }));
vi.mock("@tabler/icons-react-native/IconSearch", () => ({ default: () => null }));
vi.mock("@tabler/icons-react-native/IconSend", () => ({ default: () => null }));
vi.mock("@tabler/icons-react-native/IconTool", () => ({ default: () => null }));
vi.mock("@tabler/icons-react-native/IconVolume", () => ({ default: () => null }));
vi.mock("@tabler/icons-react-native/IconVolumeOff", () => ({ default: () => null }));
vi.mock("@tabler/icons-react-native/IconWorld", () => ({ default: () => null }));

vi.mock("../../lib/useUniwindTheme", () => ({
  useUniwindTheme: () => ({
    "--color-screen": mockAnim.screenColor,
    "--color-foreground": "#15171b",
    "--color-primary": "#15171b",
    "--color-primary-foreground": "#ffffff",
  }),
}));

vi.mock("react-native", () => ({
  View: ({ children, testID, style }: { children?: ReactNode; testID?: string; style?: unknown }) => (
    <div data-testid={testID} data-style={JSON.stringify(style ?? null)}>
      {children}
    </div>
  ),
}));

vi.mock("react-native-svg", () => ({
  default: ({ children }: { children?: ReactNode }) => <svg>{children}</svg>,
  Circle: (props: Record<string, unknown>) => (
    <circle data-dasharray={String(props.strokeDasharray ?? "")} />
  ),
  Defs: ({ children }: { children?: ReactNode }) => <defs>{children}</defs>,
  LinearGradient: ({ children }: { children?: ReactNode }) => <linearGradient>{children}</linearGradient>,
  RadialGradient: ({ children }: { children?: ReactNode }) => <radialGradient>{children}</radialGradient>,
  Stop: ({ stopColor }: { stopColor?: string }) => <stop data-stop-color={stopColor} />,
  Path: (props: Record<string, unknown>) => (
    <path data-d={String(props.d ?? "")} data-dasharray={String(props.strokeDasharray ?? "")} />
  ),
}));

vi.mock("react-native-reanimated", () => ({
  default: {
    View: ({ children, testID, style }: { children?: ReactNode; testID?: string; style?: unknown }) => (
      <div data-testid={testID} data-style={JSON.stringify(style ?? null)}>
        {children}
      </div>
    ),
  },
  Easing: { linear: (t: number) => t },
  cancelAnimation: mockAnim.cancel,
  useSharedValue: (initial: number) => {
    let current = initial;
    return {
      get: () => current,
      set: (next: number) => {
        current = next;
      },
    };
  },
  useAnimatedStyle: (fn: () => Record<string, unknown>) => fn(),
  withTiming: mockAnim.timing,
  withSpring: mockAnim.spring,
  withRepeat: mockAnim.repeat,
}));

import { LivePresenceOrb, type LiveVisualState } from "./LivePresenceOrb";

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

const ALL_MOBILE_STATES: ReadonlyArray<LiveVisualState> = [
  "error",
  "consent",
  "connecting",
  "reconnecting",
  "muted",
  "user",
  "interrupted",
  "speaking",
  "working",
  "thinking",
  "listening",
];

function makeLevel(value: number): SharedValue<number> {
  return { get: () => value, set: () => {} } as unknown as SharedValue<number>;
}

afterEach(() => {
  mockAnim.screenColor = "#fbfcfd";
  vi.clearAllMocks();
});

describe("LivePresenceOrb Sculpted Velvet Acoustic Sphere (docs/MOTION.md §3)", () => {
  it.each(ALL_MOBILE_STATES)(
    "renders %s with velvet sphere gradients and zero dashed spinner strokes",
    async (state) => {
      const container = document.createElement("div");
      const root = createRoot(container);
      await act(async () =>
        root.render(<LivePresenceOrb size={96} state={state} level={makeLevel(0.6)} animate />),
      );
      expect(container.querySelector(`[data-testid="live-presence-orb-${state}"]`)).not.toBeNull();
      expect(container.querySelector("radialGradient")).not.toBeNull();
      // Zero legacy dashed spinner strokes anywhere.
      for (const el of container.querySelectorAll("[data-dasharray]")) {
        expect(el.getAttribute("data-dasharray")).toBe("");
      }
      await act(async () => root.unmount());
    },
  );

  it("renders concentric ripple on user, 4-bar equalizer on speaking, orbital sweep on transient states, glyphs on muted/error, and static velvet sphere on consent", async () => {
    const container = document.createElement("div");
    const root = createRoot(container);

    await act(async () =>
      root.render(<LivePresenceOrb size={96} state="user" level={makeLevel(0.5)} animate />),
    );
    expect(container.querySelector('[data-testid="live-presence-orb-ripple"]')).not.toBeNull();

    await act(async () =>
      root.render(<LivePresenceOrb size={96} state="speaking" level={makeLevel(0.7)} animate />),
    );
    const bars = container.querySelector('[data-testid="live-presence-orb-bars"]');
    expect(bars?.children.length).toBe(4);

    for (const transient of ["connecting", "thinking", "working", "reconnecting"] as const) {
      await act(async () =>
        root.render(<LivePresenceOrb size={96} state={transient} level={makeLevel(0)} animate />),
      );
      expect(container.querySelector('[data-testid="live-presence-orb-sweep"]')).not.toBeNull();
    }

    await act(async () =>
      root.render(<LivePresenceOrb size={96} state="muted" level={makeLevel(0)} animate />),
    );
    expect(container.querySelector('[data-glyph="micOff"]')).not.toBeNull();

    await act(async () =>
      root.render(<LivePresenceOrb size={96} state="error" level={makeLevel(0)} animate />),
    );
    expect(container.querySelector('[data-glyph="alert"]')).not.toBeNull();

    mockAnim.repeat.mockClear();
    await act(async () =>
      root.render(<LivePresenceOrb size={96} state="consent" level={makeLevel(0)} animate />),
    );
    expect(mockAnim.repeat).not.toHaveBeenCalled();

    // Reduced motion / animate=false halts orbital sweeps and breathing cleanly.
    mockAnim.repeat.mockClear();
    await act(async () =>
      root.render(<LivePresenceOrb size={96} state="thinking" level={makeLevel(0)} animate={false} />),
    );
    expect(mockAnim.repeat).not.toHaveBeenCalled();
    expect(container.querySelector('[data-testid="live-presence-orb-sweep"]')).toBeNull();

    await act(async () => root.unmount());
  });

  it("uses obsidian velvet stops in Light mode and porcelain velvet stops in Dark mode", async () => {
    const container = document.createElement("div");
    const root = createRoot(container);

    mockAnim.screenColor = "#fbfcfd";
    await act(async () =>
      root.render(<LivePresenceOrb size={96} state="listening" level={makeLevel(0)} animate={false} />),
    );
    const lightStops = [...container.querySelectorAll("stop")].map((s) =>
      s.getAttribute("data-stop-color"),
    );
    expect(lightStops).toContain("#2b2d32");
    expect(lightStops).toContain("#08090b");

    mockAnim.screenColor = "#16171a";
    await act(async () =>
      root.render(<LivePresenceOrb size={96} state="listening" level={makeLevel(0)} animate={false} />),
    );
    const darkStops = [...container.querySelectorAll("stop")].map((s) =>
      s.getAttribute("data-stop-color"),
    );
    expect(darkStops).toContain("#ffffff");
    expect(darkStops).toContain("#d3d7e0");

    await act(async () => root.unmount());
  });
});
