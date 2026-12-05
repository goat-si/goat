import { describe, expect, it } from "@effect/vitest";
import { vi } from "vite-plus/test";

const mocks = vi.hoisted(() => ({
  appStateListeners: new Map<string, () => void>(),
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
    addEventListener: (event: string, listener: () => void) => {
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
vi.mock("@goat/client-runtime/connection", () => ({ trimDefaultGoat2ThreadCursorStore: mocks.trim }));
vi.mock("expo-video", () => ({}));

import { useUiRuntimeMemoryWarningGc } from "./useUiRuntimeMemoryWarningGc";

describe("memory warning eviction (PERF-P1-06)", () => {
  it("evicts on an iOS memoryWarning and on Android memory pressure", () => {
    useUiRuntimeMemoryWarningGc();

    mocks.appStateListeners.get("memoryWarning")!();
    expect(mocks.trim).toHaveBeenCalledTimes(1);
    expect(mocks.clearMemoryCache).toHaveBeenCalledTimes(1);
    expect(mocks.scheduleOnUI).toHaveBeenCalledTimes(1);

    expect(mocks.androidListeners).toHaveLength(1);
    mocks.androidListeners[0]!({ level: 15 });
    expect(mocks.trim).toHaveBeenCalledTimes(2);
    expect(mocks.clearMemoryCache).toHaveBeenCalledTimes(2);
  });
});

