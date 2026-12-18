import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { describe, expect, it, vi } from "vite-plus/test";

import {
  BACKGROUND_QUIESCE_DIRECT_CLOSE_MS,
  BACKGROUND_QUIESCE_PEER_RELEASE_MS,
  createWidgetPresenceGate,
  resolveBatteryErgonomicsPolicy,
  subscribeNativeBackgroundQuiesce,
} from "./background-ergonomics";
import { DIRECT_SOCKET_BACKGROUND_CLOSE_MS } from "./mobile-socket-governor";
import { MOBILE_BACKGROUND_PEER_RELEASE_MS } from "./one-hop-demand-loop";

vi.mock("../features/agent-awareness/penLiveActivityBridge", () => {
  throw new Error("Reading battery policy must not initialize Live Activities");
});
vi.mock("../features/watch/watchCompanionBridge", () => {
  throw new Error("Reading battery policy must not initialize the Watch bridge");
});

const IOS_QUIESCE_PATH = fileURLToPath(
  new URL(
    "../../modules/goat-native-controls/ios/GoatBackgroundQuiesceModule.swift",
    import.meta.url,
  ),
);
const IOS_WIDGET_PRESENCE_PATH = fileURLToPath(
  new URL(
    "../../modules/goat-native-controls/ios/GoatWidgetPresenceModule.swift",
    import.meta.url,
  ),
);
const ANDROID_WIDGET_PRESENCE_PATH = fileURLToPath(
  new URL(
    "../../../../native/android/libs/goat-widget-expiry-core/src/main/java/si/goat/mobile/widgetexpiry/WidgetPresenceGate.kt",
    import.meta.url,
  ),
);

describe("background ergonomics, iOS quiesce, and widget presence gate", () => {
  it("matches JS background quiesce marks (10s / 30s) with iOS GoatBackgroundQuiesceModule", () => {
    expect(BACKGROUND_QUIESCE_PEER_RELEASE_MS).toBe(MOBILE_BACKGROUND_PEER_RELEASE_MS);
    expect(BACKGROUND_QUIESCE_DIRECT_CLOSE_MS).toBe(DIRECT_SOCKET_BACKGROUND_CLOSE_MS);

    const swift = readFileSync(IOS_QUIESCE_PATH, "utf8");
    expect(swift).toContain("peerReleaseMs = 10_000");
    expect(swift).toContain("directCloseMs = 30_000");
    expect(swift).toContain("didEnterBackgroundNotification");
    expect(swift).toContain("willEnterForegroundNotification");
    expect(swift).toContain("NSProcessInfoPowerStateDidChange");
    expect(swift).toContain("onBackgroundQuiesce");
    expect(swift).toContain("onLowPowerModeChanged");
  });

  it("keeps iOS widget presence and Android widget presence gate off blocking queues", () => {
    const iosSwift = readFileSync(IOS_WIDGET_PRESENCE_PATH, "utf8");
    expect(iosSwift).toContain("WidgetCenter.shared.getCurrentConfigurations");
    expect(iosSwift).toContain(".runOnQueue(");
    expect(iosSwift).not.toContain("DispatchQueue.main.sync");
    expect(iosSwift).not.toContain("DispatchSemaphore");

    const androidKt = readFileSync(ANDROID_WIDGET_PRESENCE_PATH, "utf8");
    expect(androidKt).toContain("getAppWidgetIds");
    expect(androidKt).toContain("class WidgetPresenceGate");
  });

  it("widens intervals and disables speculative prefetch under Low Power Mode and background", () => {
    const normal = resolveBatteryErgonomicsPolicy({ lowPowerMode: false, appState: "active" });
    const lowPower = resolveBatteryErgonomicsPolicy({ lowPowerMode: true, appState: "active" });
    const background = resolveBatteryErgonomicsPolicy({
      lowPowerMode: false,
      appState: "background",
    });

    expect(normal.liveActivityCoalesceMs).toBe(2_000);
    expect(normal.watchSyncMinIntervalMs).toBe(5_000);
    expect(normal.widgetRefreshMinIntervalMs).toBe(30_000);
    expect(normal.allowSpeculativePrefetch).toBe(true);

    expect(lowPower.liveActivityCoalesceMs).toBe(5_000);
    expect(lowPower.widgetRefreshMinIntervalMs).toBe(120_000);
    expect(lowPower.watchSyncMinIntervalMs).toBe(15_000);
    expect(lowPower.allowSpeculativePrefetch).toBe(false);

    expect(background.liveActivityCoalesceMs).toBe(5_000);
    expect(background.watchSyncMinIntervalMs).toBe(30_000);
    expect(background.widgetRefreshMinIntervalMs).toBe(300_000);
    expect(background.allowSpeculativePrefetch).toBe(false);
  });

  it("skips redundant widget pushes when no widget is installed and fails open on query error", async () => {
    let nowMs = 1_700_000_000_000;
    let installed = false;
    let failQuery = false;
    let queries = 0;

    const gate = createWidgetPresenceGate({
      now: () => nowMs,
      cacheTtlMs: 30_000,
      queryInstalled: async () => {
        queries += 1;
        if (failQuery) throw new Error("widgetkit unavailable");
        return installed;
      },
    });

    // No widget installed -> skips push and caches negative result within TTL.
    expect(await gate.shouldPublish("SubscriptionUsage")).toBe(false);
    nowMs += 10_000;
    expect(await gate.shouldPublish("SubscriptionUsage")).toBe(false);
    expect(queries).toBe(1);

    // After TTL expires, re-queries and allows publish once installed.
    installed = true;
    nowMs += 25_000;
    expect(await gate.shouldPublish("SubscriptionUsage")).toBe(true);
    expect(queries).toBe(2);

    // Invalidation forces fresh query; transient query error fails open (true).
    gate.invalidate("SubscriptionUsage");
    failQuery = true;
    expect(await gate.shouldPublish("SubscriptionUsage")).toBe(true);
    expect(queries).toBe(3);
  });

  it("forwards native background quiesce events cleanly and unsubscribes on cleanup", () => {
    const marks: Array<{ readonly markMs: number; readonly lowPowerMode: boolean }> = [];
    const holder: {
      emit: ((event: { readonly markMs: number; readonly lowPowerMode: boolean }) => void) | null;
    } = { emit: null };
    const remove = subscribeNativeBackgroundQuiesce(
      (event) => marks.push(event),
      {
        addListener: (_name, listener) => {
          holder.emit = listener;
          return {
            remove: () => {
              holder.emit = null;
            },
          };
        },
      },
    );

    holder.emit?.({ markMs: 10_000, lowPowerMode: false });
    holder.emit?.({ markMs: 30_000, lowPowerMode: true });
    expect(marks).toEqual([
      { markMs: 10_000, lowPowerMode: false },
      { markMs: 30_000, lowPowerMode: true },
    ]);

    remove();
    expect(holder.emit).toBeNull();
  });
});
