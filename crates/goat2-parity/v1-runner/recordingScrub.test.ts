// Unit test for the recording scrub (run-v1.sh --unit).
import { describe, expect, it } from "vite-plus/test";

import { neutralRateLimits, scrubAccountState } from "./recordingScrub.ts";

describe("recording account scrub", () => {
  it("drops every account-specific rate-limit field, including non-null plan and spend fields", () => {
    const live = {
      limitId: "codex", limitName: "Pro", normalModelSlug: "gpt-x",
      primary: { usedPercent: 18, windowDurationMins: 10080, resetsAt: 1796404788 },
      secondary: { usedPercent: 3, windowDurationMins: 300, resetsAt: 1796000000 },
      credits: { hasCredits: true, unlimited: true, balance: "12.50" },
      individualLimit: { usedPercent: 40 }, spendControlReached: true, planType: "pro",
      rateLimitReachedType: "primary", accountId: "acct-123",
    };
    expect(neutralRateLimits(live)).toEqual({
      limitId: "codex", limitName: null, normalModelSlug: null,
      primary: { usedPercent: 0, windowDurationMins: 10080, resetsAt: null },
      secondary: { usedPercent: 0, windowDurationMins: 300, resetsAt: null },
      credits: { hasCredits: false, unlimited: false, balance: null },
      individualLimit: null, spendControlReached: null, planType: null, rateLimitReachedType: null,
    });
  });
  it("touches only rate-limit frames", () => {
    const other = { type: "emit_inbound", frame: { method: "turn/started", params: { usedPercent: 5 } } };
    const limits = { type: "emit_inbound", frame: { method: "account/rateLimits/updated", params: { rateLimits: { limitId: "codex", primary: null, secondary: null, credits: null, planType: "plus" } } } };
    const [a, b] = scrubAccountState([other, limits]);
    expect(a).toBe(other);
    expect(b.frame.params.rateLimits.planType).toBeNull();
  });
});
