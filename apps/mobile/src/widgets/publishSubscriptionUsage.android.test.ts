import { Linking } from "react-native";
import { beforeEach, describe, expect, it, vi } from "vite-plus/test";

const mocks = vi.hoisted(() => ({
  requireOptionalNativeModule: vi.fn(),
  updateSnapshot: vi.fn(),
  schedule: vi.fn(),
  interactionListeners: [] as Array<(event: { source: string }) => void>,
}));

vi.mock("expo", () => ({
  requireOptionalNativeModule: mocks.requireOptionalNativeModule,
}));

vi.mock("expo-widgets", () => ({
  addUserInteractionListener: vi.fn((listener: (event: { source: string }) => void) => {
    mocks.interactionListeners.push(listener);
    return { remove: () => {} };
  }),
}));

vi.mock("./SubscriptionUsage", () => ({
  default: { updateSnapshot: mocks.updateSnapshot },
}));

vi.mock("react-native", () => ({
  Linking: { openURL: vi.fn() },
}));

import type { SubscriptionUsageSnapshot } from "./subscriptionUsageSnapshot";
import { publishSubscriptionUsage } from "./publishSubscriptionUsage.android";

const openURL = vi.mocked(Linking.openURL);

describe("publishSubscriptionUsage.android", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    mocks.requireOptionalNativeModule.mockImplementation((name: string) => {
      if (name === "ExpoWidgets") return {};
      if (name === "GoatWidgetExpiry") return { schedule: mocks.schedule };
      return null;
    });
    openURL.mockResolvedValue(undefined);
  });

  it("opens internal goat2:// widget tap URLs while rejecting untrusted schemes", async () => {
    const baseSnapshot = {
      url: "goat2://settings/usage?tab=limits",
      updatedAt: 1,
      providers: [],
      theme: {
        mode: "light",
        background: "#fff",
        foreground: "#000",
        muted: "#666",
        border: "#ddd",
        accent: "#00f",
      },
    } as unknown as SubscriptionUsageSnapshot;

    await publishSubscriptionUsage(baseSnapshot);
    expect(mocks.interactionListeners.length).toBeGreaterThan(0);
    const onInteraction = mocks.interactionListeners.at(-1)!;

    onInteraction({ source: "SubscriptionUsage" });
    await vi.waitFor(() => {
      expect(openURL).toHaveBeenCalledWith("goat2://settings/usage?tab=limits");
    });

    openURL.mockClear();
    await publishSubscriptionUsage({ ...baseSnapshot, url: "intent://scan/#Intent;end" });
    onInteraction({ source: "SubscriptionUsage" });
    await Promise.resolve();
    expect(openURL).not.toHaveBeenCalled();

    await publishSubscriptionUsage({ ...baseSnapshot, url: "https://evil.example/phish" });
    onInteraction({ source: "SubscriptionUsage" });
    await Promise.resolve();
    expect(openURL).not.toHaveBeenCalled();
  });
});
