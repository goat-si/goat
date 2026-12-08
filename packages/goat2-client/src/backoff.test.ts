import { describe, expect, it } from "vitest";
import {
  PHONE_RECONNECT_POLICY,
  RECONNECT_HEALTHY_RESET_MS,
  backoffCeilingMs,
  createReconnectBackoff,
  fullJitterBackoffMs,
  type BackoffPolicy,
} from "./backoff.ts";

const ladder = (policy: BackoffPolicy, steps: number) =>
  Array.from({ length: steps }, (_, attempt) => backoffCeilingMs(attempt, policy));

describe("backoffCeilingMs", () => {
  it("doubles from the base up to the cap", () => {
    expect(ladder(PHONE_RECONNECT_POLICY, 9)).toEqual([300, 600, 1_200, 2_400, 4_800, 9_600, 19_200, 30_000, 30_000]);
  });

  it("treats a negative, fractional or non-finite attempt as a valid step and never overflows", () => {
    const policy = { baseMs: 25, maxMs: 250 };
    expect(backoffCeilingMs(-3, policy)).toBe(25);
    expect(backoffCeilingMs(1.9, policy)).toBe(50);
    expect(backoffCeilingMs(Number.NaN, policy)).toBe(25);
    expect(backoffCeilingMs(Number.POSITIVE_INFINITY, policy)).toBe(25);
    expect(backoffCeilingMs(10_000, policy)).toBe(250);
    expect(backoffCeilingMs(10_000, { baseMs: 0, maxMs: 250 })).toBe(0);
  });
});

describe("subscription resync ladders", () => {
  it("keeps the Web inbox resync waits (25, 50, 100, 200, then 250 ms)", () => {
    expect(ladder({ baseMs: 25, maxMs: 250 }, 7)).toEqual([25, 50, 100, 200, 250, 250, 250]);
  });

  it("keeps the phone thread subscription resync waits (250 ms doubling to the 30 s cap)", () => {
    expect(ladder({ baseMs: 250, maxMs: 30_000 }, 9)).toEqual([250, 500, 1_000, 2_000, 4_000, 8_000, 16_000, 30_000, 30_000]);
  });
});

describe("fullJitterBackoffMs", () => {
  it("samples within the ceiling and clamps the random source", () => {
    expect(fullJitterBackoffMs(0, () => 0.5)).toBe(150);
    expect(fullJitterBackoffMs(1, () => 0.5)).toBe(300);
    expect(fullJitterBackoffMs(2, () => 0.5)).toBe(600);
    expect(fullJitterBackoffMs(10, () => 1)).toBe(30_000);
    expect(fullJitterBackoffMs(3, () => 7)).toBe(2_400);
    expect(fullJitterBackoffMs(3, () => -1)).toBe(0);
    expect(fullJitterBackoffMs(2, () => 0.5, { baseMs: 500, maxMs: 8_000 })).toBe(1_000);
  });
});

describe("createReconnectBackoff", () => {
  it("Web policy: 500 ms doubling to 8 s without jitter, back to 500 ms on reset (each open, each wake)", () => {
    const backoff = createReconnectBackoff({ policy: { baseMs: 500, maxMs: 8_000 }, jitter: "none", healthyResetMs: null });
    expect(Array.from({ length: 7 }, () => backoff.nextDelayMs())).toEqual([500, 1_000, 2_000, 4_000, 8_000, 8_000, 8_000]);
    backoff.reset();
    expect(backoff.getAttempt()).toBe(0);
    expect(backoff.nextDelayMs()).toBe(500);
  });

  it("Web policy: uptime alone never resets the ladder when healthyResetMs is null", () => {
    let clock = 0;
    const backoff = createReconnectBackoff({
      policy: { baseMs: 500, maxMs: 8_000 },
      jitter: "none",
      healthyResetMs: null,
      now: () => clock,
    });
    backoff.nextDelayMs();
    backoff.nextDelayMs();
    backoff.onConnected();
    clock += 10 * RECONNECT_HEALTHY_RESET_MS;
    backoff.onDisconnected();
    expect(backoff.nextDelayMs()).toBe(2_000);
  });

  it("phone policy: a flapping connection keeps climbing; >= 30 s of healthy uptime resets", () => {
    let clock = 1_000;
    const backoff = createReconnectBackoff({ random: () => 1, now: () => clock });
    expect(backoff.nextDelayMs()).toBe(300);
    expect(backoff.nextDelayMs()).toBe(600);

    backoff.onConnected();
    clock += RECONNECT_HEALTHY_RESET_MS - 1;
    backoff.onDisconnected();
    expect(backoff.getAttempt()).toBe(2);
    expect(backoff.nextDelayMs()).toBe(1_200);

    backoff.onConnected();
    clock += RECONNECT_HEALTHY_RESET_MS;
    backoff.onDisconnected();
    expect(backoff.getAttempt()).toBe(0);
    expect(backoff.nextDelayMs()).toBe(300);
  });

  it("phone policy: a drop without a recorded connect does not reset, and a network change does", () => {
    const backoff = createReconnectBackoff({ random: () => 1, now: () => 0 });
    backoff.nextDelayMs();
    backoff.onDisconnected(RECONNECT_HEALTHY_RESET_MS * 5);
    expect(backoff.getAttempt()).toBe(1);
    backoff.resetOnNetworkChange();
    expect(backoff.getAttempt()).toBe(0);
  });
});
