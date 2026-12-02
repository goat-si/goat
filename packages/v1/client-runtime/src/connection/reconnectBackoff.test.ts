import { describe, expect, it } from "@effect/vitest";
import {
  RECONNECT_HEALTHY_RESET_MS,
  createNodeReconnectBackoffRegistry,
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

  it("isolates per-node backoff state and resets on network change via createNodeReconnectBackoffRegistry", () => {
    let clock = 5_000;
    const registry = createNodeReconnectBackoffRegistry({
      random: () => 1,
      now: () => clock,
    });

    expect(registry.nextDelayMs("node-a")).toBe(300);
    expect(registry.nextDelayMs("node-a")).toBe(600);
    expect(registry.nextDelayMs("node-b")).toBe(300);
    expect(registry.get("node-a").getAttempt()).toBe(2);
    expect(registry.get("node-b").getAttempt()).toBe(1);

    // Healthy connection on node-a resets only node-a.
    registry.onConnected("node-a", clock);
    clock += RECONNECT_HEALTHY_RESET_MS;
    registry.onDisconnected("node-a", clock);
    expect(registry.get("node-a").getAttempt()).toBe(0);
    expect(registry.get("node-b").getAttempt()).toBe(1);

    // Network path change resets all tracked nodes.
    registry.nextDelayMs("node-a");
    registry.resetOnNetworkChange();
    expect(registry.get("node-a").getAttempt()).toBe(0);
    expect(registry.get("node-b").getAttempt()).toBe(0);

    registry.clear("node-a");
    expect(registry.get("node-a").getAttempt()).toBe(0);
  });
});
