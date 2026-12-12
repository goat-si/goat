import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";

const appState = vi.hoisted(() => ({
  currentState: "active",
  listeners: new Set<(state: string) => void>(),
}));
vi.mock("react-native", () => ({
  AppState: {
    get currentState() {
      return appState.currentState;
    },
    addEventListener: (_type: string, listener: (state: string) => void) => {
      appState.listeners.add(listener);
      return { remove: () => appState.listeners.delete(listener) };
    },
  },
}));

import { createMemoryKvBackend, resetHotShellStoreForTests } from "../persistence/hot-shell-store";
import { part12Flags, part12Launch, readPart12Record, setPart12FlagOverride } from "./part12Flags";

const globals = globalThis as { __DEV__?: boolean; __GOAT_PART12_LAUNCH__?: unknown };

function freshLaunch(options: { readonly dev?: boolean; readonly appState?: string } = {}) {
  delete globals.__GOAT_PART12_LAUNCH__;
  globals.__DEV__ = options.dev ?? false;
  appState.currentState = options.appState ?? "active";
  return part12Launch();
}

beforeEach(() => {
  vi.useFakeTimers();
  resetHotShellStoreForTests(createMemoryKvBackend());
  appState.listeners.clear();
  setPart12FlagOverride("mobile.feedBot", "native");
});

afterEach(() => {
  vi.useRealTimers();
  delete globals.__GOAT_PART12_LAUNCH__;
  delete globals.__DEV__;
});

describe("Part 12 launch guard (release builds)", () => {
  it("counts a foreground launch as pending until it has run for 10 s", () => {
    expect(freshLaunch().flags["mobile.feedBot"]).toBe("native");
    expect(readPart12Record().pendingLaunches).toBe(1);
    vi.advanceTimersByTime(9_999);
    expect(readPart12Record().pendingLaunches).toBe(1);
    vi.advanceTimersByTime(1);
    expect(readPart12Record().pendingLaunches).toBe(0);
    expect(appState.listeners.size).toBe(0);
  });

  it("counts reaching the background normally as healthy", () => {
    freshLaunch();
    for (const listener of [...appState.listeners]) listener("inactive");
    expect(readPart12Record().pendingLaunches).toBe(1);
    for (const listener of [...appState.listeners]) listener("background");
    expect(readPart12Record().pendingLaunches).toBe(0);
    expect(vi.getTimerCount()).toBe(0);
  });

  it("does not count a background launch", () => {
    freshLaunch({ appState: "background" });
    expect(readPart12Record().pendingLaunches).toBe(0);
    expect(vi.getTimerCount()).toBe(0);
  });

  it("does not guard dev builds, where reloads are not crashes", () => {
    freshLaunch({ dev: true });
    freshLaunch({ dev: true });
    freshLaunch({ dev: true });
    expect(readPart12Record()).toMatchObject({ pendingLaunches: 0, killed: null });
  });

  it("reverts after two release launches that never became healthy", () => {
    freshLaunch();
    freshLaunch();
    expect(freshLaunch().source).toBe("crash-loop");
    expect(part12Flags()["mobile.feedBot"]).toBe("rn");
  });

  it("resolves once per process: later reads and record changes do not move this launch", () => {
    const launch = freshLaunch();
    setPart12FlagOverride("mobile.feedBot", null);
    expect(part12Launch()).toBe(launch);
    expect(part12Flags()["mobile.feedBot"]).toBe("native");
    expect(readPart12Record().pendingLaunches).toBe(1);
  });
});
