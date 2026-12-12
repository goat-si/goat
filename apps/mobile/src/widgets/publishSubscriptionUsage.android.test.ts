import { beforeEach, describe, expect, it, vi } from "vite-plus/test";

const mocks = vi.hoisted(() => ({
  requireOptionalNativeModule: vi.fn(),
  updateSnapshot: vi.fn(),
  schedule: vi.fn(),
  addUserInteractionListener: vi.fn(),
}));

vi.mock("expo", () => ({
  requireOptionalNativeModule: mocks.requireOptionalNativeModule,
}));

vi.mock("expo-widgets", () => ({
  addUserInteractionListener: mocks.addUserInteractionListener,
}));

vi.mock("./SubscriptionUsage", () => ({
  default: { updateSnapshot: mocks.updateSnapshot },
}));

vi.mock("react-native", () => ({
  Linking: { openURL: vi.fn() },
}));

import type { SubscriptionUsageSnapshot } from "./subscriptionUsageSnapshot";
import { publishSubscriptionUsage } from "./publishSubscriptionUsage.android";

const USAGE = "goat2://settings/usage?tab=limits";
const snapshot = (url: string | undefined) =>
  ({ url, checkedAt: 1, providers: [{ name: "Codex", detail: "", windows: [], expiresAt: 5_000, totalWindows: 0 }] }) as
    SubscriptionUsageSnapshot;

async function publishedUrl(url: string | undefined): Promise<unknown> {
  mocks.updateSnapshot.mockClear();
  await publishSubscriptionUsage(snapshot(url));
  expect(mocks.updateSnapshot).toHaveBeenCalledOnce();
  return (mocks.updateSnapshot.mock.calls[0]![0] as SubscriptionUsageSnapshot).url;
}

describe("publishSubscriptionUsage.android (#5653)", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    mocks.requireOptionalNativeModule.mockImplementation((name: string) => {
      if (name === "ExpoWidgets") return {};
      if (name === "GoatWidgetExpiry") return { schedule: mocks.schedule };
      return null;
    });
  });

  it("hands the widget its Usage link for the native tap action, which needs no running app", async () => {
    await expect(publishedUrl(USAGE)).resolves.toBe(USAGE);
    await expect(publishedUrl("goat2-dev://settings/usage?tab=limits")).resolves.toBe(
      "goat2-dev://settings/usage?tab=limits",
    );
    await expect(publishedUrl("goat2:///settings/usage")).resolves.toBe("goat2:///settings/usage");
    // The tap no longer goes through a listener in the app's JS runtime, which is gone after a reboot.
    expect(mocks.addUserInteractionListener).not.toHaveBeenCalled();
    expect(mocks.schedule).toHaveBeenCalledWith("SubscriptionUsage", [5_000]);
  });

  it("lets the widget open nothing but Usage: other routes and untrusted or malformed links become a plain app open", async () => {
    for (const url of [
      "intent://scan/#Intent;end",
      "https://evil.example/phish",
      "goat2://pair?pen=AbCdEfGhIjKlMnOpQrStUvWxYz0123456789_-",
      "goat2://threads/env-1/thread-1",
      "goat2://settings/usage?tab=limits&next=https://evil.example",
      "goat2://settings/usage/../pair",
      " goat2://settings/usage?tab=limits",
      "not a link",
      undefined,
    ]) {
      await expect(publishedUrl(url)).resolves.toBe("");
    }
  });

  it("publishes nothing where the widgets module is missing", async () => {
    mocks.requireOptionalNativeModule.mockReturnValue(null);
    await publishSubscriptionUsage(snapshot(USAGE));
    expect(mocks.updateSnapshot).not.toHaveBeenCalled();
  });
});
