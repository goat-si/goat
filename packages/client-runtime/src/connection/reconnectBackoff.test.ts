import { describe, expect, it } from "@effect/vitest";
import {
  RECONNECT_HEALTHY_RESET_MS,
  createReconnectBackoff,
  fullJitterBackoffMs,
} from "./reconnectBackoff.ts";

describe("reconnectBackoff", () => {
  it("computes Full Jitter reconnect backoff reset only after >= 30s healthy uptime or network change", () => {
    expect(RECONNECT_HEALTHY_RESET_MS).toBe(30_000);
    expect(fullJitterBackoffMs(0, () => 0.5)).toBe(150);
    expect(fullJitterBackoffMs(1, () => 0.5)).toBe(300);
    expect(fullJitterBackoffMs(2, () => 0.5)).toBe(600);
    expect(fullJitterBackoffMs(10, () => 1)).toBe(30_000);

    let clock = 1_000;
    const backoff = createReconnectBackoff({ random: () => 1, now: () => clock });
    expect(backoff.nextDelayMs()).toBe(300);
    expect(backoff.nextDelayMs()).toBe(600);
    expect(backoff.getAttempt()).toBe(2);

    // Flapping connection (< 30s healthy) does NOT reset attempt counter.
    backoff.onConnected(clock);
    clock += 29_999;
    backoff.onDisconnected(clock);
    expect(backoff.getAttempt()).toBe(2);
    expect(backoff.nextDelayMs()).toBe(1_200);

    // Healthy connection (>= 30s) DOES reset attempt counter.
    backoff.onConnected(clock);
    clock += 30_000;
    backoff.onDisconnected(clock);
    expect(backoff.getAttempt()).toBe(0);
    expect(backoff.nextDelayMs()).toBe(300);

    // Network path change resets immediately.
    backoff.resetOnNetworkChange();
    expect(backoff.getAttempt()).toBe(0);
  });
});
