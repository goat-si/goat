// remainingPercent.ts: exact cases and a parity sweep against GOAT 1's packages/v1/shared/src/usageLimits.ts.
import type { ServerProviderUsageWindow } from "@goat/contracts";
import { remainingPercent as v1RemainingPercent } from "@goat/shared/usageLimits";
import { describe, expect, it } from "vitest";
import { remainingPercent } from "./remainingPercent";

describe("remainingPercent", () => {
  it("clamps to 0-100 and rounds", () => {
    expect(remainingPercent({ usedPercent: 0 })).toBe(100);
    expect(remainingPercent({ usedPercent: 37.4 })).toBe(63);
    expect(remainingPercent({ usedPercent: 37.5 })).toBe(63);
    expect(remainingPercent({ usedPercent: -20 })).toBe(100);
    expect(remainingPercent({ usedPercent: 140 })).toBe(0);
  });

  it("matches GOAT 1 from -50 to 150 in tenths and at the edges", () => {
    const values = [Number.NaN, Infinity, -Infinity, -0, 0.5, 99.5, 100.49];
    for (let tenth = -500; tenth <= 1500; tenth++) values.push(tenth / 10);
    for (const usedPercent of values) {
      const window = { kind: "session", usedPercent } as unknown as ServerProviderUsageWindow;
      expect(remainingPercent(window), String(usedPercent)).toBe(v1RemainingPercent(window));
    }
  });
});
