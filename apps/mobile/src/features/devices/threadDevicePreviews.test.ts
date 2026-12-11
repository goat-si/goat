import { ThreadId, type DeviceServiceState } from "@goat2/contracts";
import { describe, expect, it } from "vite-plus/test";

import {
  devicePreviewCapabilities,
  devicePreviewKind,
  selectedThreadDevicePreview,
  threadDevicePreviews,
} from "./threadDevicePreviews";

const threadId = ThreadId.make("thread");
const state: DeviceServiceState = {
  hosts: [
    {
      id: "local",
      kind: "local",
      label: "Local",
      platforms: [],
      hubInstalled: true,
      agentDeviceInstalled: true,
    },
    {
      id: "remote",
      kind: "ssh",
      label: "Mac mini",
      platforms: [],
      hubInstalled: true,
      agentDeviceInstalled: true,
    },
  ],
  hostStatus: "ready",
  hostStatuses: {},
  devices: [
    {
      hostId: "local",
      id: "emulator-5554",
      platform: "android",
      name: "Pixel 9",
      version: "Android 16",
      booted: true,
      physical: false,
    },
    {
      hostId: "remote",
      id: "emulator-5554",
      platform: "android",
      name: "Pixel 8",
      version: "Android 15",
      booted: true,
      physical: false,
    },
  ],
  sessions: [
    {
      threadId,
      hostId: "local",
      deviceId: "emulator-5554",
      platform: "android",
      openedAt: "2026-09-18T00:00:00Z",
    },
    {
      threadId,
      hostId: "remote",
      deviceId: "emulator-5554",
      platform: "android",
      openedAt: "2026-09-18T00:01:00Z",
    },
    {
      threadId: ThreadId.make("another-thread"),
      hostId: "local",
      deviceId: "iphone",
      platform: "ios",
      openedAt: "2026-09-18T00:02:00Z",
    },
  ],
  onboardingCompleted: true,
  agentAccessEnabled: true,
  hubBasePath: "/api/device-hub",
  revision: 1,
};

describe("thread device previews", () => {
  it("does not allow shutdown when the device summary is missing", () => {
    const previews = threadDevicePreviews({ ...state, devices: [] }, threadId);
    expect(previews).toHaveLength(2);
    expect(previews.map((preview) => preview.capabilities.canShutdown)).toEqual([false, false]);
  });
  it("keeps device names and selection distinct when hosts have the same Android serial", () => {
    const previews = threadDevicePreviews(state, threadId);
    expect(previews.map((preview) => preview.name)).toEqual(["Pixel 9", "Pixel 8"]);
    expect(new Set(previews.map((preview) => preview.key)).size).toBe(2);
    expect(selectedThreadDevicePreview(previews, previews[1]!.key)?.description).toBe(
      "Android 15 · Mac mini",
    );
  });

  it("selects another open device when the agent closes the selected session", () => {
    const previews = threadDevicePreviews(state, threadId);
    const selectedKey = previews[1]!.key;
    const afterClose = threadDevicePreviews({ ...state, sessions: [state.sessions[0]!] }, threadId);
    expect(selectedThreadDevicePreview(afterClose, selectedKey)?.name).toBe("Pixel 9");
    expect(selectedThreadDevicePreview([], selectedKey)).toBeNull();
  });

  it("classifies ios-simulator, ios-physical, android-emulator, and android-physical capabilities", () => {
    expect(devicePreviewKind("ios", false)).toBe("ios-simulator");
    expect(devicePreviewKind("ios", true)).toBe("ios-physical");
    expect(devicePreviewKind("android", false)).toBe("android-emulator");
    expect(devicePreviewKind("android", true)).toBe("android-physical");

    expect(devicePreviewCapabilities("ios-simulator")).toEqual({
      canRotate: true,
      canShutdown: true,
      canBack: false,
      supportsHubWebView: true,
      isPhysicalIos: false,
    });
    expect(devicePreviewCapabilities("ios-physical")).toEqual({
      canRotate: false,
      canShutdown: false,
      canBack: false,
      supportsHubWebView: false,
      isPhysicalIos: true,
    });
    expect(devicePreviewCapabilities("android-emulator")).toEqual({
      canRotate: false,
      canShutdown: true,
      canBack: true,
      supportsHubWebView: true,
      isPhysicalIos: false,
    });
    expect(devicePreviewCapabilities("android-physical")).toEqual({
      canRotate: false,
      canShutdown: false,
      canBack: true,
      supportsHubWebView: true,
      isPhysicalIos: false,
    });

    const multiKindState: DeviceServiceState = {
      ...state,
      devices: [
        {
          hostId: "local",
          id: "00008130-001122334455",
          platform: "ios",
          name: "",
          version: "iOS 18.4",
          booted: true,
          physical: true,
        },
        {
          hostId: "local",
          id: "SIM-1",
          platform: "ios",
          name: "",
          version: "iOS 18.4",
          booted: true,
          physical: false,
        },
        {
          hostId: "local",
          id: "R5CX123456",
          platform: "android",
          name: "",
          version: "Android 15",
          booted: true,
          physical: true,
        },
      ],
      sessions: [
        {
          threadId,
          hostId: "local",
          deviceId: "00008130-001122334455",
          platform: "ios",
          openedAt: "2026-09-18T00:00:00Z",
        },
        {
          threadId,
          hostId: "local",
          deviceId: "SIM-1",
          platform: "ios",
          openedAt: "2026-09-18T00:01:00Z",
        },
        {
          threadId,
          hostId: "local",
          deviceId: "R5CX123456",
          platform: "android",
          openedAt: "2026-09-18T00:02:00Z",
        },
      ],
    };

    const previews = threadDevicePreviews(multiKindState, threadId);
    expect(previews.map((p) => ({ name: p.name, kind: p.kind, physical: p.physical }))).toEqual([
      { name: "iPhone", kind: "ios-physical", physical: true },
      { name: "iOS Simulator", kind: "ios-simulator", physical: false },
      { name: "Android Device", kind: "android-physical", physical: true },
    ]);
    expect(previews[0]?.capabilities.isPhysicalIos).toBe(true);
    expect(previews[0]?.capabilities.canRotate).toBe(false);
    expect(previews[0]?.capabilities.canShutdown).toBe(false);
    expect(previews[1]?.capabilities.canRotate).toBe(true);
    expect(previews[2]?.capabilities.canBack).toBe(true);
    expect(previews[2]?.capabilities.canShutdown).toBe(false);
  });
});
