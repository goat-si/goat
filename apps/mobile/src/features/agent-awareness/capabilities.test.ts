import { isGoatConnectPushEnabled } from "@goat2/client/goat-connect";
import { beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { supportsAndroidAgentNotifications } from "./androidNotifications";
import {
  supportsAgentAwarenessPush,
  supportsAppleWatchCompanion,
  supportsLocalLiveActivity,
} from "./capabilities";

const mockState = vi.hoisted(() => ({
  os: "ios" as "ios" | "android" | "web",
  iosPersonalTeamBuild: false as boolean | undefined,
  androidSupported: true,
}));

const actualGoatConnect = vi.hoisted(() => ({
  isGoatConnectPushEnabled: (): boolean => false,
}));

vi.mock("@goat2/client/goat-connect", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@goat2/client/goat-connect")>();
  actualGoatConnect.isGoatConnectPushEnabled = actual.isGoatConnectPushEnabled;
  return {
    ...actual,
    isGoatConnectPushEnabled: vi.fn(() => actual.isGoatConnectPushEnabled()),
  };
});

vi.mock("react-native", () => ({
  Platform: {
    get OS() {
      return mockState.os;
    },
  },
}));

vi.mock("expo-constants", () => ({
  default: {
    get expoConfig() {
      return {
        extra:
          mockState.iosPersonalTeamBuild === undefined
            ? {}
            : { iosPersonalTeamBuild: mockState.iosPersonalTeamBuild },
      };
    },
  },
}));

vi.mock("./androidNotifications", () => ({
  supportsAndroidAgentNotifications: vi.fn(() => mockState.androidSupported),
}));

describe("supportsAgentAwarenessPush", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    mockState.os = "ios";
    mockState.iosPersonalTeamBuild = false;
    mockState.androidSupported = true;
    vi.mocked(isGoatConnectPushEnabled).mockImplementation(() =>
      actualGoatConnect.isGoatConnectPushEnabled(),
    );
    vi.mocked(supportsAndroidAgentNotifications).mockImplementation(
      () => mockState.androidSupported,
    );
  });

  it("returns false on iOS even for non-personal builds while GOAT Connect push is disabled", () => {
    mockState.os = "ios";
    mockState.iosPersonalTeamBuild = false;

    expect(actualGoatConnect.isGoatConnectPushEnabled()).toBe(false);
    expect(supportsAgentAwarenessPush()).toBe(false);
  });

  it("returns false on Android even when Android notifications are supported while GOAT Connect push is disabled", () => {
    mockState.os = "android";
    mockState.androidSupported = true;

    expect(actualGoatConnect.isGoatConnectPushEnabled()).toBe(false);
    expect(supportsAgentAwarenessPush()).toBe(false);
  });

  it("gates iOS personal-team builds vs non-personal builds when GOAT Connect push is enabled", () => {
    vi.mocked(isGoatConnectPushEnabled).mockReturnValue(true);
    mockState.os = "ios";

    mockState.iosPersonalTeamBuild = true;
    expect(supportsAgentAwarenessPush()).toBe(false);

    mockState.iosPersonalTeamBuild = false;
    expect(supportsAgentAwarenessPush()).toBe(true);

    mockState.iosPersonalTeamBuild = undefined;
    expect(supportsAgentAwarenessPush()).toBe(true);
  });

  it("delegates to supportsAndroidAgentNotifications on Android when GOAT Connect push is enabled", () => {
    vi.mocked(isGoatConnectPushEnabled).mockReturnValue(true);
    mockState.os = "android";

    mockState.androidSupported = false;
    expect(supportsAgentAwarenessPush()).toBe(false);

    mockState.androidSupported = true;
    expect(supportsAgentAwarenessPush()).toBe(true);
  });

  it("enables local Live Activity and Watch companion on non-personal iOS builds without cloud push", () => {
    mockState.os = "ios";
    mockState.iosPersonalTeamBuild = false;
    expect(supportsLocalLiveActivity()).toBe(true);
    expect(supportsAppleWatchCompanion()).toBe(true);

    mockState.iosPersonalTeamBuild = true;
    expect(supportsLocalLiveActivity()).toBe(false);
    expect(supportsAppleWatchCompanion()).toBe(false);

    mockState.os = "android";
    mockState.iosPersonalTeamBuild = false;
    expect(supportsLocalLiveActivity()).toBe(false);
    expect(supportsAppleWatchCompanion()).toBe(false);
  });
});
