import { EnvironmentId, compareGoatBotHomeClaims, type GoatBotHomeClaim } from "@goat2/contracts";
import { describe, expect, it, vi } from "vitest";

import { newGoatBotHomeClaim } from "./home.ts";

const a = EnvironmentId.make("a");
const b = EnvironmentId.make("b");
const claim = (environmentId = a, claimedAt = 100, claimId = "claim-a"): GoatBotHomeClaim => ({
  environmentId,
  claimedAt,
  claimId,
});

describe("newGoatBotHomeClaim", () => {
  it("uses injected time and identity for an initial claim", () => {
    const randomId = vi.fn(() => "new");
    expect(
      newGoatBotHomeClaim({ environmentId: b, now: 123, observedMax: null, randomId }),
    ).toEqual(claim(b, 123, "new"));
    expect(randomId).toHaveBeenCalledTimes(1);
  });

  it("advances a future observed claim when this client's clock is behind", () => {
    const future = claim(a, 50_000);
    const next = newGoatBotHomeClaim({
      environmentId: b,
      now: 100,
      observedMax: future,
      randomId: () => "a",
    });
    expect(next.claimedAt).toBe(50_001);
    expect(compareGoatBotHomeClaims(next, future)).toBeGreaterThan(0);
  });

  it("keeps advancing when the clock rolls backwards between changes", () => {
    const first = newGoatBotHomeClaim({
      environmentId: a,
      now: 1000,
      observedMax: null,
      randomId: () => "first",
    });
    const next = newGoatBotHomeClaim({
      environmentId: b,
      now: 800,
      observedMax: first,
      randomId: () => "next",
    });
    expect(next.claimedAt).toBe(1001);
  });

  it("clamps timestamps to safe nonnegative integers", () => {
    expect(
      newGoatBotHomeClaim({
        environmentId: a,
        now: Number.MAX_SAFE_INTEGER + 100,
        observedMax: null,
        randomId: () => "max",
      }).claimedAt,
    ).toBe(Number.MAX_SAFE_INTEGER);
    expect(
      newGoatBotHomeClaim({
        environmentId: a,
        now: 0,
        observedMax: claim(a, Number.MAX_SAFE_INTEGER),
        randomId: () => "max",
      }).claimedAt,
    ).toBe(Number.MAX_SAFE_INTEGER);
    expect(
      newGoatBotHomeClaim({
        environmentId: a,
        now: -100,
        observedMax: null,
        randomId: () => "zero",
      }).claimedAt,
    ).toBe(0);
    expect(
      newGoatBotHomeClaim({
        environmentId: a,
        now: 123.9,
        observedMax: null,
        randomId: () => "integer",
      }).claimedAt,
    ).toBe(123);
  });
});
