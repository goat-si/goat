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
import { sharedWidgetPresenceGate } from "../connection/background-ergonomics";

const openURL = vi.mocked(Linking.openURL);
const presence = vi.hoisted(() => ({ placed: true }));
(globalThis as { expo?: unknown }).expo = {
  modules: { GoatWidgetExpiry: { hasInstalledWidgets: async (_name: string) => presence.placed } },
};

describe("publishSubscriptionUsage.android", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    presence.placed = true;
    sharedWidgetPresenceGate.invalidate();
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

  it("writes nothing and schedules no expiry alarm while no widget is placed, then fills a widget placed later", async () => {
    presence.placed = false;
    sharedWidgetPresenceGate.invalidate();
    const snapshot = {
      url: "goat2://settings/usage?tab=limits",
      updatedAt: 1,
      providers: [{ expiresAt: 5 }],
    } as unknown as SubscriptionUsageSnapshot;
    await publishSubscriptionUsage(snapshot);
    expect(mocks.updateSnapshot).not.toHaveBeenCalled();
    expect(mocks.schedule).not.toHaveBeenCalled();

    presence.placed = true;
    sharedWidgetPresenceGate.invalidate();
    await vi.waitFor(() => expect(mocks.updateSnapshot).toHaveBeenCalledWith(snapshot));
    expect(mocks.schedule).toHaveBeenCalledWith("SubscriptionUsage", [5]);
  });
});
