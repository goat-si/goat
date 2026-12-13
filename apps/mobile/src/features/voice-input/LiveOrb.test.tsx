// @vitest-environment jsdom
import { EnvironmentId, ThreadId } from "@goat2/contracts";
import { act, useState, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vite-plus/test";
import {
  changeLiveCall,
  currentLiveCall,
  endLiveCall,
  openLiveCall,
  setDictating,
  useLiveCall,
  viewLiveThread,
} from "../../state/liveCall";
import type { LiveFeedback } from "./liveSpeech";

vi.mock("@tabler/icons-react-native/IconDots", () => ({ default: () => null }));
vi.mock("@tabler/icons-react-native/IconChevronDown", () => ({ default: () => null }));
vi.mock("@tabler/icons-react-native/IconMicrophone", () => ({ default: () => null }));
vi.mock("@tabler/icons-react-native/IconMicrophoneOff", () => ({ default: () => null }));
vi.mock("@tabler/icons-react-native/IconPhoneOff", () => ({ default: () => null }));
vi.mock("@tabler/icons-react-native/IconVolume", () => ({ default: () => null }));
vi.mock("@tabler/icons-react-native/IconVolumeOff", () => ({ default: () => null }));
const state = vi.hoisted(() => ({
  active: true,
  reduced: false,
  cancel: vi.fn(),
  repeat: vi.fn(),
  dispose: vi.fn(),
  feedback: null as LiveFeedback | null,
  start: vi.fn(),
  background: (_value: string) => {},
  keyboard: -300,
  position: () => [] as object[],
  begin: () => {},
  move: (_event: { translationX: number; translationY: number }) => {},
  end: () => {},
}));
type Props = { children?: ReactNode; accessibilityLabel?: string; onPress?: () => void };
vi.mock("./LiveRtcMedia", () => ({ LiveRtcMedia: () => null }));
vi.mock("./liveConversation", () => ({
  runLiveConversation: (target: object, feedback: LiveFeedback) => {
    state.feedback = feedback;
    state.start(target);
    feedback.phase("listening");
    return state.dispose;
  },
}));
vi.mock("../../state/use-resume-safe-animation", () => ({
  useResumeSafeAnimationActive: () => state.active,
}));
vi.mock("../../lib/useUniwindTheme", () => ({ useUniwindTheme: () => ({}) }));
vi.mock("react-native-safe-area-context", () => ({
  useSafeAreaInsets: () => ({ top: 49, left: 0, right: 0, bottom: 20 }),
}));
vi.mock("react-native-keyboard-controller", () => ({
  useReanimatedKeyboardAnimation: () => ({ height: { get: () => state.keyboard } }),
}));
vi.mock("react-native", () => ({
  AppState: {
    addEventListener: (_key: string, fn: typeof state.background) => {
      state.background = fn;
      return { remove: vi.fn() };
    },
  },
  BackHandler: { addEventListener: () => ({ remove: vi.fn() }) },
  Keyboard: { dismiss: vi.fn() },
  useWindowDimensions: () => ({ width: 390, height: 804 }),
  View: ({ children }: Props) => <div>{children}</div>,
  Text: ({ children }: Props) => <span>{children}</span>,
  Pressable: (props: Props) => (
    <button aria-label={props.accessibilityLabel} onClick={props.onPress}>
      {props.children}
    </button>
  ),
}));
vi.mock("react-native-svg", () => ({ default: () => null, Circle: () => null, Path: () => null }));
vi.mock("react-native-gesture-handler", () => {
  const Pan = () => {
    let drag = false;
    const pan = {
      minDistance: () => {
        drag = true;
        return pan;
      },
      activeOffsetY: () => pan,
      onStart: (start: typeof state.begin) => {
        state.begin = start;
        return pan;
      },
      onUpdate: (update: typeof state.move) => {
        state.move = update;
        return pan;
      },
      onEnd: (end: typeof state.end) => {
        if (drag) state.end = end;
        return pan;
      },
    };
    return pan;
  };
  const view = ({ children }: Props) => <div>{children}</div>;
  return { Gesture: { Pan }, GestureDetector: view, GestureHandlerRootView: view };
});
vi.mock("react-native-reanimated", () => ({
  default: { View: ({ children }: Props) => <div>{children}</div> },
  cancelAnimation: state.cancel,
  useReducedMotion: () => state.reduced,
  useSharedValue: (n: number) =>
    useState(() => ({
      get: () => n,
      set: (value: number) => {
        n = value;
      },
    }))[0],
  useAnimatedStyle: (fn: () => { transform: object[] }) => {
    const style = fn();
    if (style.transform.some((t) => "translateX" in t)) state.position = () => fn().transform;
    return style;
  },
  withTiming: (value: number) => value,
  withRepeat: state.repeat,
  withSpring: (value: number) => value,
  runOnJS: (fn: unknown) => fn,
}));
import { LiveOrb } from "./LiveOrb";

const first = {
  environmentId: EnvironmentId.make("paired"),
  threadId: ThreadId.make("one"),
  title: "First",
};
const second = { ...first, threadId: ThreadId.make("two"), title: "Second" };

function Workspace({ route }: { route: string }) {
  const call = useLiveCall();
  return (
    <>
      <div key={route}>{route}</div>
      {call && <LiveOrb call={call} />}
    </>
  );
}
afterEach(() => {
  endLiveCall();
  setDictating(false);
  state.active = true;
  state.reduced = false;
  vi.clearAllMocks();
});

it("keeps the orb across navigation, freezes the pulse through resume and releases on end", async () => {
  const container = document.createElement("div");
  const root = createRoot(container);
  const draw = (route: string) => act(async () => root.render(<Workspace route={route} />));
  const tap = (label: string) =>
    act(async () => {
      const button = [...container.querySelectorAll("button")].find(
        (el) => el.ariaLabel === label || el.textContent === label,
      );
      expect(button).toBeDefined();
      button?.click();
    });
  try {
    await draw("one");
    expect(state.repeat).not.toHaveBeenCalled();
    await act(async () => openLiveCall(first));
    expect(state.start).not.toHaveBeenCalled();
    await tap("Start call");
    expect(state.start).toHaveBeenCalledWith(first);
    await act(async () => state.feedback?.caption("Spoken only"));
    expect(container.textContent).toContain("Spoken only");
    await tap("Minimize call");
    await draw("Library");
    expect(state.start).toHaveBeenCalledOnce();
    expect(state.dispose).not.toHaveBeenCalled();
    await tap("Open live voice");
    expect(container.textContent).toContain("Spoken only");
    expect(state.repeat).toHaveBeenCalled();
    state.cancel.mockClear();
    state.active = false;
    await draw("Settings");
    expect(state.cancel).toHaveBeenCalled();
    state.repeat.mockClear();
    state.reduced = true;
    state.active = true;
    await draw("Threads");
    expect(state.repeat).not.toHaveBeenCalled();
    await act(async () => viewLiveThread(second));
    expect(state.dispose).toHaveBeenCalledOnce();
    expect(container.textContent).not.toContain("Spoken only");
    expect(container.textContent).toContain("Second");
    expect(currentLiveCall()?.confirmed).toBe(true);
    expect(state.start).toHaveBeenLastCalledWith(second);
    await act(async () => state.background("background"));
    expect(container.textContent).toContain("Muted");
    expect(state.dispose).toHaveBeenCalledTimes(2);
    await tap("End call");
    expect(currentLiveCall()).toBeNull();
    expect(container.querySelector("button")).toBeNull();
  } finally {
    await act(async () => root.unmount());
  }
});

it("reserves the microphone and keeps a bot call pinned when browsing", () => {
  setDictating(true);
  openLiveCall(first);
  expect(currentLiveCall()).toBeNull();
  setDictating(false);
  openLiveCall({ ...first, botId: "grok" });
  changeLiveCall({ confirmed: true, expanded: false });
  viewLiveThread(second);
  expect(currentLiveCall()).toMatchObject({
    confirmed: true,
    expanded: false,
    target: { botId: "grok", threadId: "one" },
  });
});

it("does not reuse a microphone authorization across paired computers", () => {
  openLiveCall(first);
  changeLiveCall({ confirmed: true, expanded: false });
  viewLiveThread({ ...second, environmentId: EnvironmentId.make("other") });
  expect(currentLiveCall()).toMatchObject({ confirmed: false, expanded: false });
});

it("drags to all four safe corners and follows the keyboard without a React render", async () => {
  const root = createRoot(document.createElement("div"));
  try {
    openLiveCall(first);
    changeLiveCall({ expanded: false });
    await act(async () => root.render(<Workspace route="Threads" />));
    for (const [dx, dy, x, y] of [
      [-500, 900, 12, 368],
      [500, 900, 318, 368],
      [-500, -900, 12, 61],
      [500, -900, 318, 61],
    ] as const) {
      state.begin();
      state.move({ translationX: dx, translationY: dy });
      state.end();
      expect(state.position()).toEqual([{ translateX: x }, { translateY: y }]);
    }
    state.begin();
    state.move({ translationX: -230, translationY: 230 });
    state.end();
    state.keyboard = 0;
    expect(state.position()).toEqual([{ translateX: 12 }, { translateY: 648 }]);
    expect(currentLiveCall()?.expanded).toBe(false);
  } finally {
    state.keyboard = -300;
    await act(async () => root.unmount());
  }
});
