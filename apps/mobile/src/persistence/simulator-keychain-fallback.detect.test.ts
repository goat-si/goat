import { afterEach, describe, expect, it, vi } from "vite-plus/test";

// A namespace import of react-native in Metro reads every export, including the deprecated
// PushNotificationIOS getter, whose NativeEventEmitter throws without its native module. That
// crashed the unsigned Release simulator build at launch, so detection reads expo-device only.
describe("isIosSimulatorAsync", () => {
  afterEach(() => {
    vi.doUnmock("expo-device");
    vi.doUnmock("react-native");
    vi.resetModules();
  });

  async function detect(device: { isDevice: boolean; osName: string | null }) {
    vi.resetModules();
    vi.doMock("expo-device", () => device);
    vi.doMock("react-native", () => {
      throw new Error("react-native namespace must not load here");
    });
    const { isIosSimulatorAsync } = await import("./simulator-keychain-fallback");
    return isIosSimulatorAsync();
  }

  it("is true only on an iOS or iPadOS simulator", async () => {
    expect(await detect({ isDevice: false, osName: "iOS" })).toBe(true);
    expect(await detect({ isDevice: false, osName: "iPadOS" })).toBe(true);
    expect(await detect({ isDevice: true, osName: "iOS" })).toBe(false);
    expect(await detect({ isDevice: false, osName: "Android" })).toBe(false);
    expect(await detect({ isDevice: false, osName: null })).toBe(false);
  });
});
