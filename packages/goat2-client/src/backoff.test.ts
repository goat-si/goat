import { describe, expect, it } from "vitest";
import {
  RECONNECT_HEALTHY_RESET_MS,
  createReconnectBackoff,
} from "./backoff.ts";

describe("createReconnectBackoff", () => {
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
