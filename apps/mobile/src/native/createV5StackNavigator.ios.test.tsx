import type { ParamListBase, StackNavigationState } from "@react-navigation/native";
import { act, createContext, type ComponentProps, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import type { Stack as NativeStack } from "react-native-screens";
import { expect, it, vi } from "vite-plus/test";

type ScreenProps = ComponentProps<typeof NativeStack.Screen>;
const screens = vi.hoisted(() => new Map<string, ScreenProps>());

vi.mock("react-native", () => ({
  StyleSheet: { flatten: (style: unknown) => style },
  View: ({ children }: { children?: ReactNode }) => children,
}));
vi.mock("react-native-screens", () => ({
  Stack: {
    Host: ({ children }: { children?: ReactNode }) => children,
    Screen: (props: ScreenProps) => {
      screens.set(props.screenKey, props);
      return null;
    },
  },
}));
vi.mock("@react-navigation/native", () => ({
  NavigationContext: createContext(undefined),
  NavigationRouteContext: createContext(undefined),
  usePreventRemoveContext: () => ({ preventedRoutes: {} }),
}));
vi.mock("@react-navigation/native-stack", () => ({ NativeStackView: () => null }));
vi.mock("./V5StackHeader.ios", () => ({ V5StackHeader: () => null }));
vi.mock("./NativeColumnContent.ios", () => ({ NativeColumnContent: () => null }));
vi.mock("./NativeScrollViewMarker", () => ({
  NativeScrollEdgeEffectsContext: createContext(undefined),
}));

import { V5CardStackView, type V5StackViewProps } from "./createV5StackNavigator.ios";

const home = { key: "home", name: "Home" };
const thread = { key: "thread", name: "Thread" };

function fire(key: string, event: "onWillAppear" | "onDidAppear" | "onWillDisappear" | "onDidDisappear") {
  const handler = screens.get(key)?.[event] as (() => void) | undefined;
  if (!handler) throw new Error(`No ${event} for ${key}`);
  act(() => handler());
}

it("forgets native Back when a full-screen presentation covers the top card", () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const state: StackNavigationState<ParamListBase> = {
    key: "stack",
    type: "stack",
    stale: false,
    index: 1,
    routeNames: ["Home", "Thread"],
    routes: [home, thread],
    preloadedRoutes: [],
  };
  const navigation = { getState: () => state, emit: vi.fn(), dispatch: vi.fn() };
  const descriptor = (route: typeof home) => ({
    route,
    navigation,
    options: {},
    render: () => null,
  });
  const onNativePopChange = vi.fn();
  const root = createRoot(document.createElement("div"));
  try {
    act(() =>
      root.render(
        <V5CardStackView
          {...({
            state,
            navigation,
            descriptors: { home: descriptor(home), thread: descriptor(thread) },
            describe: () => descriptor(home),
          } as unknown as V5StackViewProps)}
          onNativePopChange={onNativePopChange}
        />,
      ),
    );

    // A presentation covers the thread: nothing in the stack appears beneath it.
    fire("thread", "onWillDisappear");
    fire("thread", "onDidDisappear");
    expect(onNativePopChange).toHaveBeenLastCalledWith(null);

    // Native Back reveals Home, so the thread stays the card being popped.
    fire("thread", "onWillDisappear");
    fire("home", "onWillAppear");
    fire("thread", "onDidDisappear");
    expect(onNativePopChange).toHaveBeenLastCalledWith("thread");
  } finally {
    act(() => root.unmount());
    vi.unstubAllGlobals();
  }
});

it("clears nativePopSource when a worker thread pushes above GoatBot and pops strictly back to GoatBot", () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const bot = { key: "goat-bot", name: "GoatBot", params: { botId: "shuffle" } };
  let state: StackNavigationState<ParamListBase> = {
    key: "stack",
    type: "stack",
    stale: false,
    index: 1,
    routeNames: ["Home", "GoatBot", "Thread"],
    routes: [home, bot],
    preloadedRoutes: [],
  };
  const dispatch = vi.fn();
  const navigation = { getState: () => state, emit: vi.fn(), dispatch };
  const descriptor = (route: { key: string; name: string }) => ({
    route,
    navigation,
    options: {},
    render: () => null,
  });
  const onNativePopChange = vi.fn();
  const root = createRoot(document.createElement("div"));
  const render = () =>
    act(() =>
      root.render(
        <V5CardStackView
          {...({
            state,
            navigation,
            descriptors: Object.fromEntries(state.routes.map((route) => [route.key, descriptor(route)])),
            describe: () => descriptor(home),
          } as unknown as V5StackViewProps)}
          onNativePopChange={onNativePopChange}
        />,
      ),
    );
  try {
    render();
    // Simulate a modal/transition firing onWillDisappear on GoatBot right before Thread pushes above it.
    fire("goat-bot", "onWillDisappear");
    state = { ...state, index: 2, routes: [home, bot, thread] };
    render();
    fire("thread", "onWillAppear");
    fire("goat-bot", "onDidDisappear");
    fire("thread", "onDidAppear");

    // Pushing Thread above GoatBot must NOT leave nativePopSource stuck on GoatBot.
    expect(onNativePopChange).toHaveBeenLastCalledWith(null);
    expect(dispatch).not.toHaveBeenCalled();

    // Pressing Back on Thread pops strictly 1 screen back to GoatBot, NOT Home.
    fire("thread", "onWillDisappear");
    fire("goat-bot", "onWillAppear");
    fire("thread", "onDidDisappear");
    fire("goat-bot", "onDidAppear");
    expect(dispatch).toHaveBeenCalledTimes(1);
    expect(dispatch).toHaveBeenCalledWith({
      type: "POP",
      payload: { count: 1 },
      source: "thread",
      target: "stack",
    });
    expect(onNativePopChange).toHaveBeenLastCalledWith(null);

    // Apply the dispatched POP(1) so GoatBot is active again. If GoatBot then starts disappearing
    // and disappears from router state before Home finishes appearing, onWillAppear clears
    // nativePopSource immediately instead of deferring to onDidAppear.
    state = { ...state, index: 1, routes: [home, bot] };
    render();
    fire("goat-bot", "onWillDisappear");
    expect(onNativePopChange).toHaveBeenLastCalledWith("goat-bot");
    state = { ...state, index: 0, routes: [home] };
    render();
    fire("home", "onWillAppear");
    expect(onNativePopChange).toHaveBeenLastCalledWith(null);
  } finally {
    act(() => root.unmount());
    vi.unstubAllGlobals();
  }
});
