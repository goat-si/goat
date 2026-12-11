// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vite-plus/test";

const native = vi.hoisted(() => ({
  enabled: false,
  listeners: new Set<(enabled: boolean) => void>(),
  os: "android" as "android" | "ios",
  appState: "active" as string,
  appListeners: new Map<string, Set<(state?: string) => void>>(),
}));

vi.mock("react-native", () => ({
  Platform: {
    get OS() {
      return native.os;
    },
  },
  AppState: {
    get currentState() {
      return native.appState;
    },
    addEventListener: (event: string, listener: (state?: string) => void) => {
      const set = native.appListeners.get(event) ?? new Set();
      native.appListeners.set(event, set);
      set.add(listener);
      return { remove: () => set.delete(listener) };
    },
  },
  AccessibilityInfo: {
    addEventListener: (_event: string, listener: (enabled: boolean) => void) => {
      native.listeners.add(listener);
      return { remove: () => native.listeners.delete(listener) };
    },
    isReduceMotionEnabled: () => Promise.resolve(native.enabled),
  },
}));

import {
  readReduceMotionEnabled,
  subscribeAndroidBlur,
  subscribeReduceMotion,
  useAppActive,
  useAppForeground,
} from "./appState";

function emit(event: string, state?: string) {
  if (state !== undefined) native.appState = state;
  for (const listener of [...(native.appListeners.get(event) ?? [])]) listener(state);
}

function listenerCount(event: string) {
  return native.appListeners.get(event)?.size ?? 0;
}

async function renderActivity() {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  const seen: Array<{ active: boolean; foreground: boolean }> = [];
  function Probe() {
    seen.push({ active: useAppActive(), foreground: useAppForeground() });
    return null;
  }
  const root = createRoot(document.createElement("div"));
  await act(async () => root.render(createElement(Probe)));
  return {
    latest: () => seen[seen.length - 1]!,
    unmount: () => act(async () => root.unmount()),
  };
}

afterEach(() => {
  native.os = "android";
  native.appState = "active";
  native.appListeners.clear();
});

describe("app activity on Android", () => {
  it("reads blur (Recents, the notification shade, split screen) as inactive and focus as active again", async () => {
    const probe = await renderActivity();
    expect(probe.latest()).toEqual({ active: true, foreground: true });

    await act(async () => emit("blur"));
    // Still foreground: like iOS "inactive", a blur must not reconnect live streams.
    expect(probe.latest()).toEqual({ active: false, foreground: true });

    await act(async () => emit("focus"));
    expect(probe.latest()).toEqual({ active: true, foreground: true });

    await act(async () => emit("blur"));
    await act(async () => emit("change", "background"));
    expect(probe.latest()).toEqual({ active: false, foreground: false });
    await act(async () => emit("change", "active"));
    expect(probe.latest()).toEqual({ active: true, foreground: true });
    await probe.unmount();
  });

  it("forgets a blur once nobody observes, so a missed focus cannot leave the app inactive", async () => {
    const first = await renderActivity();
    await act(async () => emit("blur"));
    expect(first.latest().active).toBe(false);
    await first.unmount();
    expect(listenerCount("blur")).toBe(0);
    expect(listenerCount("focus")).toBe(0);

    const second = await renderActivity();
    expect(second.latest().active).toBe(true);
    await second.unmount();
  });

  it("leaves iOS on change events only", async () => {
    native.os = "ios";
    const probe = await renderActivity();
    expect(listenerCount("blur")).toBe(0);
    expect(listenerCount("focus")).toBe(0);
    emit("blur");
    expect(probe.latest()).toEqual({ active: true, foreground: true });
    await probe.unmount();
  });
});

describe("subscribeAndroidBlur", () => {
  it("calls the listener on Android blur and stops after remove", () => {
    const appState = {
      addEventListener: (event: string, listener: () => void) => {
        const set = native.appListeners.get(event) ?? new Set();
        native.appListeners.set(event, set);
        set.add(listener);
        return { remove: () => set.delete(listener) };
      },
    };
    const onBlur = vi.fn();
    const remove = subscribeAndroidBlur(appState, "android", onBlur);
    emit("blur");
    expect(onBlur).toHaveBeenCalledTimes(1);
    remove();
    emit("blur");
    expect(onBlur).toHaveBeenCalledTimes(1);
  });

  it("does nothing on iOS", () => {
    const addEventListener = vi.fn();
    subscribeAndroidBlur({ addEventListener }, "ios", () => undefined)();
    expect(addEventListener).not.toHaveBeenCalled();
  });
});

describe("reduce motion store", () => {
  it("reseeds from native after observation stops and restarts", async () => {
    native.enabled = false;
    const unsubscribe = subscribeReduceMotion(() => undefined);
    await Promise.resolve();
    expect(readReduceMotionEnabled()).toBe(false);
    unsubscribe();

    // Changed while nobody listened: no event reaches the store.
    native.enabled = true;
    const unsubscribeAgain = subscribeReduceMotion(() => undefined);
    // Unknown until the reseed lands, which reads as reduced, not the stale false.
    expect(readReduceMotionEnabled()).toBe(true);
    await Promise.resolve();
    expect(readReduceMotionEnabled()).toBe(true);
    unsubscribeAgain();
  });

  it("ignores a seed that resolves after the last unsubscribe", async () => {
    native.enabled = false;
    subscribeReduceMotion(() => undefined)();
    await Promise.resolve();
    expect(readReduceMotionEnabled()).toBe(true);
  });
});
