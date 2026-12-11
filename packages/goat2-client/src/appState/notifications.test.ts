import { describe, expect, it } from "vitest";
import {
  DEFAULT_HOST_NOTIFICATION_SETTINGS,
  DEFAULT_NOTIFICATION_FATIGUE_CONFIG,
  resolveNotificationFatigueConfig,
} from "./notifications.ts";

describe("notifications fatigue config", () => {
  it("exposes bounded defaults and derives quietEscalationDelayMs from host heldEscalationSecs", () => {
    expect(DEFAULT_NOTIFICATION_FATIGUE_CONFIG.coalesceWindowMs).toBeGreaterThanOrEqual(5_000);
    expect(DEFAULT_NOTIFICATION_FATIGUE_CONFIG.burstCapPerThread).toBeGreaterThanOrEqual(1);
    expect(DEFAULT_NOTIFICATION_FATIGUE_CONFIG.quietEscalationDelayMs).toBe(
      DEFAULT_HOST_NOTIFICATION_SETTINGS.heldEscalationSecs * 1_000,
    );

    const resolved = resolveNotificationFatigueConfig({
      ...DEFAULT_HOST_NOTIFICATION_SETTINGS,
      heldEscalationSecs: 45,
    });
    expect(resolved.quietEscalationDelayMs).toBe(45_000);

    // Clamps extreme/negative host values safely.
    const clampedLow = resolveNotificationFatigueConfig({
      ...DEFAULT_HOST_NOTIFICATION_SETTINGS,
      heldEscalationSecs: 0,
    });
    expect(clampedLow.quietEscalationDelayMs).toBeGreaterThanOrEqual(5_000);
  });
});
