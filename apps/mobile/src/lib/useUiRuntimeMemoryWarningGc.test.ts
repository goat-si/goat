import { describe, expect, it } from "@effect/vitest";
import { vi } from "vite-plus/test";

const mocks = vi.hoisted(() => ({
  appStateListeners: new Map<string, (arg?: unknown) => void>(),
  androidListeners: [] as Array<(event: { level: number }) => void>,
  trim: vi.fn(() => 23),
  clearMemoryCache: vi.fn(async () => true),
  scheduleOnUI: vi.fn(),
  scheduleMaintenance: vi.fn(),
  cancelMaintenance: vi.fn(),
  cleanups: [] as Array<() => void>,
  removed: [] as Array<string>,
}));

vi.mock("react", () => ({
  useEffect: (effect: () => (() => void) | void) => {
    const cleanup = effect();
    if (cleanup) mocks.cleanups.push(cleanup);
  },
}));
vi.mock("react-native", () => ({
  Platform: { OS: "android" },
  AppState: {
    addEventListener: (event: string, listener: (arg?: unknown) => void) => {
      mocks.appStateListeners.set(event, listener);
      return { remove: () => mocks.removed.push(event) };
    },
  },
}));
vi.mock("expo", () => ({
  requireOptionalNativeModule: (name: string) =>
    name === "GoatMemoryPressure"
      ? {
          addListener: (_event: string, listener: (event: { level: number }) => void) => {
            mocks.androidListeners.push(listener);
            return { remove: () => mocks.removed.push("onMemoryPressure") };
          },
        }
      : null,
}));
vi.mock("expo-image", () => ({ Image: { clearMemoryCache: mocks.clearMemoryCache } }));
vi.mock("react-native-worklets", () => ({ scheduleOnUI: mocks.scheduleOnUI }));
vi.mock("@goat2/client-runtime/connection", () => ({ trimDefaultGoat2ThreadCursorStore: mocks.trim }));
vi.mock("expo-video", () => ({}));
vi.mock("./memoryWarningEviction", async (importOriginal) => ({
  ...(await importOriginal<typeof import("./memoryWarningEviction")>()),
  scheduleMobileCacheMaintenance: () => {
    mocks.scheduleMaintenance();
    return mocks.cancelMaintenance;
  },
}));

import { registerMemoryTrimHook } from "./memoryWarningHooks";
import { useUiRuntimeMemoryWarningGc } from "./useUiRuntimeMemoryWarningGc";

describe("memory warning eviction (PERF-P1-06)", () => {
  it("evicts on an iOS memoryWarning, on Android memory pressure, and collects worklet GC on backgrounding", () => {
    useUiRuntimeMemoryWarningGc();

    mocks.appStateListeners.get("memoryWarning")!();
    expect(mocks.trim).toHaveBeenCalledTimes(1);
    expect(mocks.clearMemoryCache).toHaveBeenCalledTimes(1);
    expect(mocks.scheduleOnUI).toHaveBeenCalledTimes(1);

    expect(mocks.androidListeners).toHaveLength(1);
    mocks.androidListeners[0]!({ level: 15 });
    expect(mocks.trim).toHaveBeenCalledTimes(2);
    expect(mocks.clearMemoryCache).toHaveBeenCalledTimes(2);
    expect(mocks.scheduleOnUI).toHaveBeenCalledTimes(2);

    const onChange = mocks.appStateListeners.get("change");
    expect(onChange).toBeTypeOf("function");
    onChange!("active");
    expect(mocks.scheduleOnUI).toHaveBeenCalledTimes(2);
    onChange!("background");
    expect(mocks.scheduleOnUI).toHaveBeenCalledTimes(3);
  });
});


describe("background eviction", () => {
  // iOS ended the app within seconds of backgrounding, before a delayed trim could run.
  it("evicts at once on backgrounding, with no timer, and runs the trim hooks for the background", () => {
    vi.useFakeTimers();
    mocks.trim.mockClear();
    mocks.clearMemoryCache.mockClear();
    const hook = vi.fn();
    const unregister = registerMemoryTrimHook("test-background", hook);
    useUiRuntimeMemoryWarningGc();

    mocks.appStateListeners.get("change")!("background");

    expect(mocks.trim).toHaveBeenCalledTimes(1);
    expect(mocks.clearMemoryCache).toHaveBeenCalledTimes(1);
    expect(hook).toHaveBeenCalledWith("background");
    expect(vi.getTimerCount()).toBe(0);
    unregister();
    vi.useRealTimers();
  });

  it("does nothing more when the app returns active or goes inactive", () => {
    mocks.trim.mockClear();
    useUiRuntimeMemoryWarningGc();
    mocks.appStateListeners.get("change")!("inactive");
    mocks.appStateListeners.get("change")!("active");
    expect(mocks.trim).not.toHaveBeenCalled();
  });

  it("schedules the launch cache maintenance on mount and cancels it on unmount", () => {
    mocks.scheduleMaintenance.mockClear();
    mocks.cancelMaintenance.mockClear();
    useUiRuntimeMemoryWarningGc();
    expect(mocks.scheduleMaintenance).toHaveBeenCalledTimes(1);
    mocks.cleanups.at(-1)!();
    expect(mocks.cancelMaintenance).toHaveBeenCalledTimes(1);
  });
});
