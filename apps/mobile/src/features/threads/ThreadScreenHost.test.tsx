import { act, useContext, useEffect, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { describe, expect, it, vi } from "vite-plus/test";

import { ThreadTopAccessoryInsetContext } from "./threadTopAccessoryInset";
import type { ThreadDetailScreenProps } from "./ThreadDetailScreen";
import { ThreadScreenBinding, ThreadScreenFallback, ThreadScreenHost } from "./ThreadScreenHost";

const screen = vi.hoisted(() => ({
  renders: 0,
  props: null as null | Record<string, unknown>,
  mounts: 0,
  unmounts: 0,
  boardVisible: false,
  inset: 0,
}));

vi.mock("react-native", () => ({
  View: ({ children }: { children: ReactNode }) => <div>{children}</div>,
}));
vi.mock("react-native-reanimated", () => ({
  default: {
    View: ({ children }: { children: ReactNode }) => <div>{children}</div>,
  },
  Easing: { bezier: () => "ease-out", inOut: (fn: unknown) => fn, ease: "ease" },
  ReduceMotion: { System: "system" },
  useReducedMotion: () => false,
  useSharedValue: (initial: number) => ({ value: initial }),
  useAnimatedStyle: (fn: () => Record<string, unknown>) => fn(),
  withTiming: (toValue: unknown) => toValue,
  cancelAnimation: () => {},
  runOnJS: <T extends (...args: never[]) => void>(fn: T) => fn,
}));
vi.mock("../board", () => ({
  MobileBoardHost: ({
    onTopAccessoryHeight,
  }: {
    onTopAccessoryHeight: (height: number) => void;
  }) => {
    useEffect(() => {
      onTopAccessoryHeight(screen.boardVisible ? 44 : 0);
    }, [onTopAccessoryHeight, screen.boardVisible]);
    return screen.boardVisible ? <div>board</div> : null;
  },
}));
vi.mock("./ThreadDetailScreen", () => ({
  ThreadDetailScreen: (props: Record<string, unknown>) => {
    useEffect(() => {
      screen.mounts++;
      return () => {
        screen.unmounts++;
      };
    }, []);
    screen.inset = useContext(ThreadTopAccessoryInsetContext);
    screen.renders += 1;
    screen.props = props;
    return null;
  },
}));

function Controller(props: {
  readonly title: string;
  readonly feed: ReadonlyArray<string>;
  readonly onSendMessage: () => string;
  readonly threadId?: string;
}) {
  return (
    <ThreadScreenBinding
      header={<h1>{props.title}</h1>}
      {...({
        selectedThread: { environmentId: "env", id: props.threadId ?? "a" },
        selectedThreadFeed: props.feed,
        onSendMessage: props.onSendMessage,
      } as unknown as ThreadDetailScreenProps)}
    />
  );
}

describe("ThreadScreenHost", () => {
  it("re-renders the thread screen only when its data changes", () => {
    vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
    using _globals = { [Symbol.dispose]: () => vi.unstubAllGlobals() };
    const container = document.createElement("div");
    const root = createRoot(container);
    using _root = { [Symbol.dispose]: () => act(() => root.unmount()) };
    const render = (title: string, feed: ReadonlyArray<string>, reply: string) =>
      act(() =>
        root.render(
          <ThreadScreenHost>
            <Controller title={title} feed={feed} onSendMessage={() => reply} />
          </ThreadScreenHost>,
        ),
      );

    render("First", ["a", "b"], "first");
    expect(screen.renders).toBe(1);
    const firstFeed = screen.props?.selectedThreadFeed;

    // A new handler and an equal feed array keep the screen as it is.
    render("First", ["a", "b"], "second");
    expect(screen.renders).toBe(1);
    const onSendMessage = screen.props?.onSendMessage as () => string;
    expect(onSendMessage()).toBe("second");

    // A header-only change updates the header without the screen.
    render("Renamed", ["a", "b"], "second");
    expect(screen.renders).toBe(1);
    expect(container.textContent).toBe("Renamed");

    render("Renamed", ["a", "b", "c"], "second");
    expect(screen.renders).toBe(2);
    expect(screen.props?.selectedThreadFeed).not.toBe(firstFeed);
    expect(screen.props?.selectedThreadFeed).toEqual(["a", "b", "c"]);
  });

  it("keeps the same thread screen when the board slot appears and disappears", () => {
    vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
    using _globals = { [Symbol.dispose]: () => vi.unstubAllGlobals() };
    const root = createRoot(document.createElement("div"));
    using _root = { [Symbol.dispose]: () => act(() => root.unmount()) };
    screen.mounts = 0;
    screen.unmounts = 0;
    screen.boardVisible = false;
    const render = (title: string) =>
      act(() =>
        root.render(
          <ThreadScreenHost>
            <Controller title={title} feed={[]} onSendMessage={() => ""} />
          </ThreadScreenHost>,
        ),
      );
    render("one");
    expect(screen.inset).toBe(0);
    screen.boardVisible = true;
    render("two");
    expect(screen.inset).toBe(44);
    screen.boardVisible = false;
    render("three");
    expect(screen.mounts).toBe(1);
    expect(screen.unmounts).toBe(0);
  });

  it("keeps a handler taken on one thread bound to that thread", () => {
    vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
    using _globals = { [Symbol.dispose]: () => vi.unstubAllGlobals() };
    const root = createRoot(document.createElement("div"));
    using _root = { [Symbol.dispose]: () => act(() => root.unmount()) };
    const render = (threadId: string, reply: string) =>
      act(() =>
        root.render(
          <ThreadScreenHost>
            <Controller title="t" feed={[]} threadId={threadId} onSendMessage={() => reply} />
          </ThreadScreenHost>,
        ),
      );

    render("a", "from a");
    const sendOnA = screen.props!.onSendMessage as () => string;
    // A send awaiting input on thread A must not run thread B's handler once B is shown.
    render("b", "from b");
    expect(sendOnA()).toBe("from a");
    const sendOnB = screen.props!.onSendMessage as () => string;
    expect(sendOnB()).toBe("from b");
  });

  it("unmounts hydrating fallback immediately on handoff and keeps screen.renders isolated", () => {
    vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
    using _globals = { [Symbol.dispose]: () => vi.unstubAllGlobals() };
    screen.renders = 0;
    const container = document.createElement("div");
    const root = createRoot(container);
    using _root = { [Symbol.dispose]: () => act(() => root.unmount()) };

    act(() => {
      root.render(
        <ThreadScreenHost>
          <ThreadScreenFallback hydrating>
            <div data-testid="hydrating-shell">Hydrating</div>
          </ThreadScreenFallback>
        </ThreadScreenHost>,
      );
    });
    expect(container.querySelector('[data-testid="hydrating-shell"]')).not.toBeNull();
    expect(screen.renders).toBe(0);

    act(() => {
      root.render(
        <ThreadScreenHost>
          <Controller title="Loaded" feed={["m1"]} onSendMessage={() => "ok"} />
        </ThreadScreenHost>,
      );
    });
    expect(container.querySelector('[data-testid="hydrating-shell"]')).toBeNull();
    expect(screen.renders).toBe(1);

    // Header-only change still must not re-render ThreadDetailScreen.
    act(() => {
      root.render(
        <ThreadScreenHost>
          <Controller title="Renamed" feed={["m1"]} onSendMessage={() => "ok"} />
        </ThreadScreenHost>,
      );
    });
    expect(screen.renders).toBe(1);
  });
});
