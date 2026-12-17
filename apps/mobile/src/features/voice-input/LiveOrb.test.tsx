// @vitest-environment jsdom
import { EnvironmentId, ThreadId } from "@goat2/contracts";
import { AsyncResult } from "effect/reactivity";
import { act, useState, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vite-plus/test";
import {
  changeLiveCall,
  currentEndedLiveCall,
  currentLiveCall,
  dismissEndedLiveCall,
  endLiveCall,
  openLiveCall,
  setDictating,
  useEndedLiveCall,
  useLiveCall,
  viewLiveThread,
} from "../../state/liveCall";
import { dispatchLive, resetLiveTimeline } from "../../state/liveTimeline";
import type { LiveCallFeedback } from "./liveConversation";

vi.mock("@tabler/icons-react-native/IconAlertCircle", () => ({ default: () => null }));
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
vi.mock("@tabler/icons-react-native/IconMicrophoneOff", () => ({ default: () => null }));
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
const state = vi.hoisted(() => ({
  active: true,
  reduced: false,
  cancel: vi.fn(),
  repeat: vi.fn(),
  dispose: vi.fn(),
  stopSpeaking: vi.fn(),
  decide: vi.fn(),
  feedback: null as LiveCallFeedback | null,
  start: vi.fn(),
  background: (_value: string) => {},
  keyboard: -300,
  position: () => [] as object[],
  begin: () => {},
  move: (_event: { translationX: number; translationY: number }) => {},
  end: () => {},
  consentKey: "paired|node-1" as string | null,
  preferences: null as unknown,
  update: vi.fn(),
  openThread: vi.fn(),
  openSettings: vi.fn(),
  scrollToEnd: vi.fn(),
  list: null as null | {
    onScrollBeginDrag: () => void;
    onScroll: (event: object) => void;
    onMomentumScrollEnd: (event: object) => void;
    onContentSizeChange: () => void;
  },
}));
type Props = {
  children?: ReactNode;
  accessibilityLabel?: string;
  onPress?: () => void;
  disabled?: boolean;
  numberOfLines?: number;
  style?: { textAlign?: string };
};
vi.mock("./LiveRtcMedia", () => ({ LiveRtcMedia: () => <i data-media /> }));
vi.mock("./liveNavigation", () => ({ openLiveThread: state.openThread }));
vi.mock("./liveReply", () => ({ liveThread: () => "thread" }));
vi.mock("./liveConversation", () => ({
  liveConsentKey: () => state.consentKey,
  liveComputerName: () => "Mac Studio",
  livePairingAtom: "pairing",
  liveGrantAtom: "grant",
  runLiveConversation: (target: object, feedback: LiveCallFeedback) => {
    state.feedback = feedback;
    state.start(target);
    feedback.phase("listening");
    return { dispose: state.dispose, stopSpeaking: state.stopSpeaking, decide: state.decide, cancelJob: vi.fn() };
  },
}));
vi.mock("../../state/preferences", () => ({
  mobilePreferencesAtom: "preferences",
  updateMobilePreferencesAtom: "update",
}));
vi.mock("@effect/atom-react", () => ({
  useAtomValue: (atom: string) => (atom === "preferences" ? state.preferences : null),
  useAtomSet: () => state.update,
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
  useKeyboardState: (select: (keyboard: { isVisible: boolean; height: number }) => unknown) =>
    select({ isVisible: state.keyboard !== 0, height: Math.abs(state.keyboard) }),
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
  Linking: { openSettings: state.openSettings },
  useWindowDimensions: () => ({ width: 390, height: 804 }),
  ActivityIndicator: () => null,
  View: ({ children }: Props) => <div>{children}</div>,
  Text: ({ children, numberOfLines, style }: Props) => (
    <span data-lines={numberOfLines} data-align={style?.textAlign}>
      {children}
    </span>
  ),
  Pressable: (props: Props) => (
    <button aria-label={props.accessibilityLabel} disabled={props.disabled} onClick={props.onPress}>
      {props.children}
    </button>
  ),
}));
vi.mock("@legendapp/list/react-native", () => ({
  LegendList: (props: {
    data: readonly { kind: string; id: string }[];
    renderItem: (info: { item: never }) => ReactNode;
    ListEmptyComponent?: ReactNode;
    ref?: { current: unknown };
  }) => {
    state.list = props as never;
    if (props.ref) props.ref.current = { scrollToEnd: state.scrollToEnd };
    return (
      <div>
        {props.data.length === 0
          ? props.ListEmptyComponent
          : props.data.map((item) => (
              <div key={item.kind + item.id} data-row={item.kind}>
                {props.renderItem({ item: item as never })}
              </div>
            ))}
      </div>
    );
  },
}));
vi.mock("react-native-svg", () => ({
  default: ({ children }: Props) => <svg>{children}</svg>,
  Circle: () => null,
  Defs: ({ children }: Props) => <defs>{children}</defs>,
  LinearGradient: ({ children }: Props) => <linearGradient>{children}</linearGradient>,
  RadialGradient: ({ children }: Props) => <radialGradient>{children}</radialGradient>,
  Stop: () => null,
  Path: () => null,
}));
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
  Easing: { linear: (t: number) => t },
  cancelAnimation: state.cancel,
  useReducedMotion: () => state.reduced,
  useSharedValue: (n: number) =>
    useState(() => ({
      get: () => n,
      set: (value: number) => {
        n = value;
      },
    }))[0],
  useAnimatedStyle: (fn: () => { transform?: object[] }) => {
    const style = fn();
    if (Array.isArray(style.transform) && style.transform.some((t) => "translateY" in t))
      state.position = () => fn().transform ?? [];
    return style;
  },
  withTiming: (value: number) => value,
  withRepeat: state.repeat,
  withSpring: (value: number) => value,
  runOnJS: (fn: unknown) => fn,
}));
import { LiveOrb } from "./LiveOrb";

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

const first = {
  environmentId: EnvironmentId.make("paired"),
  threadId: ThreadId.make("one"),
  title: "First",
};
const second = { ...first, threadId: ThreadId.make("two"), title: "Second" };
const LONG =
  "지금 세 개가 돌고 있어요. 모바일 라이브 수정은 테스트 중이고, 번들 점검은 방금 끝났어요. " +
  "Web panel lane is still waiting on its browser test, so nothing there needs you yet.";

function Workspace({ route }: { route: string }) {
  const call = useLiveCall();
  const ended = useEndedLiveCall();
  return (
    <>
      <div key={route}>{route}</div>
      {call || ended ? <LiveOrb call={call} ended={ended} /> : null}
    </>
  );
}
function mount() {
  const container = document.createElement("div");
  const root = createRoot(container);
  const buttons = () => [...container.querySelectorAll("button")];
  const find = (label: string) =>
    buttons().find((el) => el.ariaLabel === label || el.textContent === label);
  return {
    container,
    find,
    draw: (route = "Threads") => act(async () => root.render(<Workspace route={route} />)),
    tap: (label: string, last = false) =>
      act(async () => {
        const button = last
          ? buttons().findLast((el) => el.ariaLabel === label || el.textContent === label)
          : find(label);
        expect(button, label).toBeDefined();
        button?.click();
      }),
    unmount: () => act(async () => root.unmount()),
  };
}
const say = (role: "user" | "assistant", text: string, id: string) =>
  act(async () =>
    state.feedback?.transcript({ kind: "transcript", role, itemId: id, mode: "final", text, atMs: 1 }),
  );
const settle = () => act(async () => vi.advanceTimersByTimeAsync(200));

afterEach(() => {
  endLiveCall();
  dismissEndedLiveCall();
  resetLiveTimeline();
  setDictating(false);
  state.active = true;
  state.reduced = false;
  state.consentKey = "paired|node-1";
  state.preferences = AsyncResult.success({});
  state.keyboard = -300;
  vi.clearAllMocks();
  vi.useRealTimers();
});
state.preferences = AsyncResult.success({});

it("shows the whole conversation and keeps the call through mute, collapse and navigation", async () => {
  vi.useFakeTimers();
  const h = mount();
  try {
    await h.draw("one");
    await act(async () => openLiveCall(first));
    expect(state.start).not.toHaveBeenCalled();
    expect(h.container.textContent).toContain("Recent messages go to the voice provider");
    await h.tap("Start call");
    expect(state.start).toHaveBeenCalledWith(first);
    expect(h.container.textContent).toContain("Mac Studio · Sent to the thread");
    expect(h.container.textContent).toContain("Say something");
    await say("user", "지금 실행 중인 스레드 뭐 있어?", "u1");
    await say("assistant", LONG, "a1");
    await settle();
    // Full text, start-aligned, no line limit: the old sheet centered and head-truncated it.
    const rows = [...h.container.querySelectorAll('[data-row="utterance"] span')];
    expect(rows.map((el) => el.textContent)).toEqual(["지금 실행 중인 스레드 뭐 있어?", LONG]);
    for (const row of rows) {
      expect(row.getAttribute("data-lines")).toBeNull();
      expect(row.getAttribute("data-align")).toBe("left");
    }
    await h.tap("Mute");
    expect(state.dispose).not.toHaveBeenCalled();
    expect(state.start).toHaveBeenCalledOnce();
    expect(h.container.textContent).toContain("Muted");
    expect(h.container.textContent).toContain(LONG);
    expect(h.container.textContent).not.toContain("Connecting");
    await h.tap("Unmute");
    expect(state.dispose).not.toHaveBeenCalled();
    await h.tap("Minimize call");
    await h.draw("Library");
    expect(state.start).toHaveBeenCalledOnce();
    expect(h.container.textContent).not.toContain(LONG);
    await h.tap("Open live voice");
    expect(h.container.textContent).toContain(LONG);
    await act(async () => state.background("background"));
    expect(currentLiveCall()?.muted).toBe(true);
    expect(state.dispose).not.toHaveBeenCalled();
    await act(async () => viewLiveThread(second));
    expect(state.dispose).toHaveBeenCalledOnce();
    expect(state.start).toHaveBeenLastCalledWith(second);
    expect(h.container.textContent).toContain("Now listening for Second");
    expect(h.container.textContent).toContain(LONG);
    await h.tap("Minimize call");
    await h.tap("End call");
    expect(currentLiveCall()).toBeNull();
    expect(currentEndedLiveCall()).toBeNull();
    expect(h.container.querySelector("button")).toBeNull();
  } finally {
    await h.unmount();
  }
});

it("gives the pill working mute and end, and snaps it under the header or above the composer", async () => {
  const h = mount();
  try {
    openLiveCall(first);
    changeLiveCall({ confirmed: true, expanded: false, opening: false });
    await h.draw();
    expect(h.container.textContent).toContain("Listening");
    await h.tap("Mute");
    expect(currentLiveCall()?.muted).toBe(true);
    expect(state.dispose).not.toHaveBeenCalled();
    expect(h.container.textContent).toContain("Muted. Tap to talk again.");
    await h.tap("Unmute");
    expect(currentLiveCall()?.muted).toBe(false);
    for (const [dy, y] of [
      [900, 380],
      [-900, 101],
    ] as const) {
      state.begin();
      state.move({ translationX: 0, translationY: dy });
      state.end();
      expect(state.position()).toEqual([{ translateY: y }]);
    }
    state.begin();
    state.move({ translationX: 0, translationY: 900 });
    state.end();
    state.keyboard = 0;
    expect(state.position()).toEqual([{ translateY: 660 }]);
    expect(currentLiveCall()?.expanded).toBe(false);
    await h.tap("End call");
    expect(currentLiveCall()).toBeNull();
    expect(state.dispose).toHaveBeenCalledOnce();
  } finally {
    await h.unmount();
  }
});

it("moves the orb only while a state needs it", async () => {
  const h = mount();
  try {
    openLiveCall(first);
    changeLiveCall({ confirmed: true, opening: false });
    await h.draw();
    // Connecting turned the ring once; a listening call is still.
    expect(h.container.textContent).toContain("Listening");
    state.repeat.mockClear();
    await act(async () => state.feedback?.phase("user"));
    expect(state.repeat).not.toHaveBeenCalled();
    await act(async () => state.feedback?.phase("thinking"));
    expect(state.repeat).toHaveBeenCalledOnce();
    state.cancel.mockClear();
    await act(async () => state.feedback?.phase("listening"));
    expect(state.cancel).toHaveBeenCalled();
    state.repeat.mockClear();
    state.reduced = true;
    await act(async () => state.feedback?.phase("thinking"));
    expect(state.repeat).not.toHaveBeenCalled();
  } finally {
    await h.unmount();
  }
});

it("names the cause of a failure, keeps the words and offers the step that helps", async () => {
  vi.useFakeTimers();
  const h = mount();
  try {
    // This computer already showed its disclosure, so a retry may start again.
    state.preferences = AsyncResult.success({ liveVoiceConsent: ["paired|node-1"] });
    openLiveCall(first);
    changeLiveCall({ confirmed: true, opening: false });
    await h.draw();
    await say("assistant", LONG, "a1");
    await settle();
    await act(async () => state.feedback?.failed("disconnected"));
    expect(h.container.textContent).toContain("The call dropped. Your conversation is still here.");
    expect(h.container.textContent).toContain(LONG);
    expect(currentLiveCall()).toMatchObject({ confirmed: false, errorCause: "disconnected" });
    await h.tap("Reconnect");
    expect(state.start).toHaveBeenCalledTimes(2);
    expect(currentLiveCall()?.errorCause).toBeUndefined();
    await act(async () => state.feedback?.failed("mic_denied"));
    expect(h.container.textContent).toContain("Microphone access is off.");
    await h.tap("Open Settings");
    expect(state.openSettings).toHaveBeenCalledOnce();
    await act(async () => changeLiveCall({ errorCause: "not_allowed" }));
    expect(h.container.textContent).toContain("isn't allowed to use voice");
    expect(h.find("Try again")).toBeUndefined();
    await h.tap("Close");
    expect(currentLiveCall()).toBeNull();
  } finally {
    await h.unmount();
  }
});

it("shows the disclosure once per paired computer and never lets it stand in for access", async () => {
  const h = mount();
  try {
    await h.draw();
    await act(async () => openLiveCall(first));
    await h.tap("Start call");
    const saved = state.update.mock.calls[0]![0].transform({ liveVoiceConsent: ["other|n"] });
    expect(saved).toEqual({ liveVoiceConsent: ["other|n", "paired|node-1"] });
    await act(async () => endLiveCall());
    state.preferences = AsyncResult.success(saved);
    await act(async () => openLiveCall(first));
    expect(state.start).toHaveBeenCalledTimes(2);
    expect(h.find("Start call")).toBeUndefined();
    // Another computer on the same call: confirmation is revoked and nothing starts by itself.
    await act(async () => viewLiveThread({ ...second, environmentId: EnvironmentId.make("other") }));
    expect(currentLiveCall()?.confirmed).toBe(false);
    expect(state.start).toHaveBeenCalledTimes(2);
    expect(h.find("Start call")).toBeDefined();
    await act(async () => endLiveCall());
    // A call that failed and is retried after the computer was paired again starts over at the
    // disclosure, not at the microphone.
    await act(async () => openLiveCall(first));
    expect(state.start).toHaveBeenCalledTimes(3);
    await act(async () => state.feedback?.failed("host_offline"));
    state.consentKey = "paired|node-9";
    await h.draw("re-paired");
    await h.tap("Try again");
    expect(state.start).toHaveBeenCalledTimes(3);
    expect(currentLiveCall()).toMatchObject({ confirmed: false });
    expect(currentLiveCall()?.errorCause).toBeUndefined();
    expect(h.find("Start call")).toBeDefined();
    await act(async () => endLiveCall());
    state.start.mockClear();
    state.start.mockImplementation(() => {});
    // The same environment paired again has a new node: the disclosure comes back.
    state.consentKey = "paired|node-2";
    await act(async () => openLiveCall(first));
    expect(state.start).not.toHaveBeenCalled();
    expect(h.find("Start call")).toBeDefined();
  } finally {
    await h.unmount();
  }
});

const card = (extra: object) =>
  ({
    kind: "activity",
    id: "send",
    revision: 1,
    activity: "thread_send",
    state: "needs_approval",
    title: { key: "live.card.send", params: { thread: "Tests" } },
    target: { threadId: "tests", title: "Tests" },
    requestId: "r1",
    actions: ["approve", "decline"],
    startedAtMs: 1,
    ...extra,
  }) as never;

it("offers approval only with the exact text, sends one decision and opens threads without ending the call", async () => {
  vi.useFakeTimers();
  const h = mount();
  try {
    openLiveCall(first);
    changeLiveCall({ confirmed: true, opening: false });
    await h.draw();
    await act(async () => dispatchLive({ kind: "activity", activity: card({}) }));
    await settle();
    expect(h.container.textContent).toContain("Send to Tests?");
    expect(h.container.textContent).toContain("Waiting for your OK");
    expect(h.find("Send")).toBeUndefined();
    expect(h.find("Don't send")).toBeDefined();
    await act(async () =>
      dispatchLive({
        kind: "activity",
        activity: card({ revision: 2, approval: { risk: "external", text: "정확히 보낼 내용" } }),
      }),
    );
    await settle();
    expect(h.container.textContent).toContain("정확히 보낼 내용");
    await h.tap("Send");
    await h.tap("Send");
    expect(state.decide).toHaveBeenCalledExactlyOnceWith("r1", true);
    expect(h.find("Don't send")?.disabled).toBe(true);
    await h.tap("Open thread");
    expect(h.container.textContent).toContain("Latest answer");
    // The preview's own button: the call collapses and the thread opens.
    await h.tap("Open thread", true);
    expect(state.openThread).toHaveBeenCalledWith(expect.objectContaining({ threadId: "tests" }));
    expect(state.dispose).not.toHaveBeenCalled();
    await h.tap("Type");
    expect(state.openThread).toHaveBeenLastCalledWith(first);
  } finally {
    await h.unmount();
  }
});

it("yields to the reader and leaves a read-only transcript after End", async () => {
  vi.useFakeTimers();
  const h = mount();
  const at = (away: number) => ({
    nativeEvent: {
      contentOffset: { y: 1000 - 400 - away },
      contentSize: { height: 1000 },
      layoutMeasurement: { height: 400 },
    },
  });
  try {
    openLiveCall(first);
    changeLiveCall({ confirmed: true, opening: false, startedAtMs: 0 });
    await h.draw();
    await say("assistant", LONG, "a1");
    await settle();
    await act(async () => state.list?.onContentSizeChange());
    expect(state.scrollToEnd).toHaveBeenLastCalledWith({ animated: false });
    state.scrollToEnd.mockClear();
    await act(async () => {
      state.list?.onScrollBeginDrag();
      state.list?.onScroll(at(300));
      state.list?.onContentSizeChange();
    });
    expect(state.scrollToEnd).not.toHaveBeenCalled();
    await h.tap("Jump to latest");
    expect(state.scrollToEnd).toHaveBeenLastCalledWith({ animated: true });
    expect(h.find("Jump to latest")).toBeUndefined();
    await act(async () => dispatchLive({ kind: "activity", activity: card({}) }));
    await settle();
    await h.tap("End");
    expect(currentLiveCall()).toBeNull();
    expect(state.dispose).toHaveBeenCalledOnce();
    expect(currentEndedLiveCall()).toMatchObject({ target: first });
    expect(h.container.textContent).toContain(LONG);
    expect(h.container.textContent).toContain("Call ended");
    // The open request ended with the call on this phone; only a host frame may say "declined".
    expect(h.container.textContent).toContain("Cancelled");
    expect(h.find("Don't send")).toBeUndefined();
    expect(h.find("Mute")).toBeUndefined();
    await h.tap("Close");
    expect(currentEndedLiveCall()).toBeNull();
    expect(h.container.querySelector("button")).toBeNull();
  } finally {
    await h.unmount();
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
