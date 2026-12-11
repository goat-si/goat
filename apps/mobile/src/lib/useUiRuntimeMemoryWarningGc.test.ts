import { describe, expect, it } from "@effect/vitest";
import { vi } from "vite-plus/test";

const mocks = vi.hoisted(() => ({
  appStateListeners: new Map<string, (arg?: unknown) => void>(),
  androidListeners: [] as Array<(event: { level: number }) => void>,
  trim: vi.fn(() => 23),
  clearMemoryCache: vi.fn(async () => true),
  scheduleOnUI: vi.fn(),
  removed: [] as Array<string>,
}));

vi.mock("react", () => ({ useEffect: (effect: () => void) => effect() }));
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


describe("background history eviction", () => {
  it("trims closed histories after 30 seconds in background", () => {
    vi.useFakeTimers();
    mocks.trim.mockClear();
    useUiRuntimeMemoryWarningGc();
    mocks.appStateListeners.get("change")!("background");
    vi.advanceTimersByTime(29_999);
    expect(mocks.trim).not.toHaveBeenCalled();
    vi.advanceTimersByTime(1);
    expect(mocks.trim).toHaveBeenCalledTimes(1);
    vi.useRealTimers();
  });

  it("cancels the trim when the app returns active", () => {
    vi.useFakeTimers();
    mocks.trim.mockClear();
    useUiRuntimeMemoryWarningGc();
    mocks.appStateListeners.get("change")!("background");
    vi.advanceTimersByTime(10_000);
    mocks.appStateListeners.get("change")!("active");
    vi.advanceTimersByTime(30_000);
    expect(mocks.trim).not.toHaveBeenCalled();
    vi.useRealTimers();
  });
});
