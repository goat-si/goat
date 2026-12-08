// @vitest-environment jsdom
import {
  NavigationContext,
  type NavigationProp,
  type ParamListBase,
} from "@react-navigation/native";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vite-plus/test";

const appState = vi.hoisted(() => ({
  currentState: "active" as string,
  listeners: new Set<() => void>(),
  set(next: string) {
    this.currentState = next;
    for (const listener of this.listeners) listener();
  },
}));

vi.mock("react-native", () => ({
  AppState: {
    get currentState() {
      return appState.currentState;
    },
    addEventListener: (_event: string, listener: () => void) => {
      appState.listeners.add(listener);
      return { remove: () => appState.listeners.delete(listener) };
    },
  },
}));
vi.mock("@react-navigation/native", async () => {
  const { createRequire } = await import("node:module");
  const { realpathSync } = await import("node:fs");
  const require = createRequire(import.meta.url);
  const nativeRequire = createRequire(
    realpathSync(require.resolve("@react-navigation/native/package.json")),
  );
  // The shipped focus hook, without the React Native view layer.
  const { NavigationContext, useFocusEffect }: typeof import("@react-navigation/native") =
    nativeRequire("@react-navigation/core");
  return { NavigationContext, useFocusEffect };
});

import { useFocusedForegroundInterval, useForegroundInterval } from "./useForegroundInterval";

function createNavigation() {
  const listeners = { focus: new Set<() => void>(), blur: new Set<() => void>() };
  let focused = true;
  return {
    value: {
      isFocused: () => focused,
      addListener: (event: keyof typeof listeners, listener: () => void) => {
        listeners[event].add(listener);
        return () => listeners[event].delete(listener);
      },
    } as unknown as NavigationProp<ParamListBase>,
    focus(next: boolean) {
      focused = next;
      act(() => {
        for (const listener of listeners[next ? "focus" : "blur"]) listener();
      });
    },
  };
}

function setup() {
  const root = createRoot(document.createElement("div"));
  const navigation = createNavigation();
  function Plain(props: { callback: () => void; enabled: boolean }) {
    useForegroundInterval(props.callback, 1_000, props.enabled);
    return null;
  }
  function Focused(props: { callback: () => void; enabled: boolean; runOnStart?: boolean }) {
    useFocusedForegroundInterval(props.callback, 1_000, props.enabled, {
      runOnStart: props.runOnStart,
    });
    return null;
  }
  return {
    renderPlain: (callback: () => void, enabled = true) =>
      act(() => root.render(<Plain callback={callback} enabled={enabled} />)),
    renderFocused: (callback: () => void, enabled = true, runOnStart?: boolean) =>
      act(() =>
        root.render(
          <NavigationContext.Provider value={navigation.value}>
            <Focused callback={callback} enabled={enabled} runOnStart={runOnStart} />
          </NavigationContext.Provider>,
        ),
      ),
    focus: navigation.focus,
    appState: (next: string) => act(() => appState.set(next)),
    [Symbol.dispose]: () => act(() => root.unmount()),
  };
}

beforeEach(() => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  appState.currentState = "active";
  appState.listeners.clear();
  vi.useFakeTimers();
});
afterEach(() => {
  vi.useRealTimers();
});

it("stops calling back while the app is backgrounded and starts a fresh interval on return", () => {
  using hook = setup();
  const callback = vi.fn();
  hook.renderPlain(callback);
  act(() => vi.advanceTimersByTime(1_000));
  expect(callback).toHaveBeenCalledTimes(1);

  hook.appState("background");
  act(() => vi.advanceTimersByTime(10_000));
  expect(callback).toHaveBeenCalledTimes(1);
  expect(vi.getTimerCount()).toBe(0);

  hook.appState("active");
  act(() => vi.advanceTimersByTime(999));
  expect(callback).toHaveBeenCalledTimes(1);
  act(() => vi.advanceTimersByTime(1));
  expect(callback).toHaveBeenCalledTimes(2);
});

it("keeps calling back through the transient inactive state", () => {
  using hook = setup();
  const callback = vi.fn();
  hook.renderPlain(callback);
  hook.appState("inactive");
  act(() => vi.advanceTimersByTime(2_000));
  expect(callback).toHaveBeenCalledTimes(2);
});

it("stays idle while disabled", () => {
  using hook = setup();
  const callback = vi.fn();
  hook.renderPlain(callback, false);
  act(() => vi.advanceTimersByTime(5_000));
  expect(callback).not.toHaveBeenCalled();
  expect(vi.getTimerCount()).toBe(0);
});

it("stops calling back while its screen is not focused", () => {
  using hook = setup();
  const callback = vi.fn();
  hook.renderFocused(callback);
  act(() => vi.advanceTimersByTime(1_000));
  expect(callback).toHaveBeenCalledTimes(1);

  hook.focus(false);
  act(() => vi.advanceTimersByTime(10_000));
  expect(callback).toHaveBeenCalledTimes(1);
  expect(vi.getTimerCount()).toBe(0);

  hook.focus(true);
  act(() => vi.advanceTimersByTime(1_000));
  expect(callback).toHaveBeenCalledTimes(2);

  hook.appState("background");
  act(() => vi.advanceTimersByTime(10_000));
  expect(callback).toHaveBeenCalledTimes(2);
  expect(vi.getTimerCount()).toBe(0);
});

it("calls back at once whenever polling starts when asked to", () => {
  using hook = setup();
  const callback = vi.fn();
  hook.renderFocused(callback, true, true);
  expect(callback).toHaveBeenCalledTimes(1);
  // A rerender with the same inputs keeps the running interval.
  hook.renderFocused(callback, true, true);
  expect(callback).toHaveBeenCalledTimes(1);
  hook.appState("background");
  hook.appState("active");
  expect(callback).toHaveBeenCalledTimes(2);
  hook.focus(false);
  hook.focus(true);
  expect(callback).toHaveBeenCalledTimes(3);
});
