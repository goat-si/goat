// @vitest-environment jsdom
import { act, createElement, type Context, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vite-plus/test";

const native = vi.hoisted(() => {
  let state = "active";
  const listeners = new Set<() => void>();
  return {
    get state() {
      return state;
    },
    set(next: string) {
      state = next;
      for (const listener of listeners) listener();
    },
    listeners,
  };
});

vi.mock("react-native", () => ({
  AppState: {
    get currentState() {
      return native.state;
    },
    addEventListener: (_type: string, listener: () => void) => {
      native.listeners.add(listener);
      return { remove: () => native.listeners.delete(listener) };
    },
  },
}));

vi.mock("@react-navigation/native", async () => {
  const React = await import("react");
  return { NavigationContext: React.createContext(undefined) };
});

import * as ReactNavigation from "@react-navigation/native";

import { useScreenActive } from "./screenActivity";

type Listener = () => void;

function fakeNavigation() {
  let focused = true;
  const listeners = new Map<string, Set<Listener>>();
  return {
    isFocused: () => focused,
    addListener(type: string, listener: Listener) {
      const set = listeners.get(type) ?? new Set<Listener>();
      set.add(listener);
      listeners.set(type, set);
      return () => set.delete(listener);
    },
    emit(type: "focus" | "blur") {
      focused = type === "focus";
      for (const listener of listeners.get(type) ?? []) listener();
    },
    listenerCount: () => [...listeners.values()].reduce((sum, set) => sum + set.size, 0),
  };
}

const seen: boolean[] = [];
function Probe() {
  seen.push(useScreenActive());
  return null;
}

function mount(element: ReactNode) {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  const root = createRoot(document.createElement("div"));
  act(() => root.render(element));
  return root;
}

afterEach(() => {
  seen.length = 0;
  native.set("active");
});

it("is active outside a navigator and follows the app state there", () => {
  const root = mount(createElement(Probe));
  expect(seen.at(-1)).toBe(true);
  act(() => native.set("background"));
  expect(seen.at(-1)).toBe(false);
  act(() => native.set("active"));
  expect(seen.at(-1)).toBe(true);
  act(() => root.unmount());
});

it("turns inactive when the route blurs and active again on focus, and unsubscribes on unmount", () => {
  const navigation = fakeNavigation();
  const Provider = (ReactNavigation as unknown as { NavigationContext: Context<unknown> })
    .NavigationContext;
  const root = mount(createElement(Provider, { value: navigation }, createElement(Probe)));
  expect(seen.at(-1)).toBe(true);
  act(() => navigation.emit("blur"));
  expect(seen.at(-1)).toBe(false);
  act(() => navigation.emit("focus"));
  expect(seen.at(-1)).toBe(true);
  act(() => native.set("inactive"));
  expect(seen.at(-1)).toBe(false);
  act(() => root.unmount());
  expect(navigation.listenerCount()).toBe(0);
});
