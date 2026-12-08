import { describe, expect, it } from "vitest";
import { cardSnoozed, type SnoozeFields } from "./cardSnooze.ts";

describe("cardSnoozed", () => {
  it("evaluates cardSnoozed across question, approval, failed-run, and invalid-time boundaries", () => {
    const NOW = Date.parse("2026-12-08T00:00:00Z");
    const at = (deltaSec: number) => new Date(NOW + deltaSec * 1000).toISOString();
    const base = (over: Partial<SnoozeFields> = {}): SnoozeFields => ({
      status: "idle",
      snoozedUntil: at(60),
      snoozedAt: at(-10),
      ...over,
    });

    expect(cardSnoozed(base(), NOW)).toBe(true);
    expect(cardSnoozed(base({ snoozedUntil: at(0) }), NOW)).toBe(false);
    expect(cardSnoozed(base({ snoozedUntil: "invalid" }), NOW)).toBe(false);
    expect(cardSnoozed(base({ needsYou: { kind: "question" }, needsYouAt: at(-20), openAsks: 1 }), NOW)).toBe(true);
    expect(cardSnoozed(base({ needsYou: { kind: "question" }, needsYouAt: at(-5), openAsks: 1 }), NOW)).toBe(false);
    expect(cardSnoozed(base({ needsYou: { kind: "question" }, needsYouAt: at(-20), openAsks: 2 }), NOW)).toBe(false);
    expect(cardSnoozed(base({ needsYou: { kind: "approval" }, needsYouAt: at(-20) }), NOW)).toBe(false);
    expect(cardSnoozed(base({ status: "failed", latestRunCompletedAt: at(-20) }), NOW)).toBe(true);
    expect(cardSnoozed(base({ status: "failed", latestRunCompletedAt: at(-5) }), NOW)).toBe(false);
    expect(cardSnoozed(base({ status: "failed", snoozedAt: null }), NOW)).toBe(false);
    expect(
      cardSnoozed(
        base({ status: "needs_you", needsYou: { kind: "usage_limit" }, openAsks: 0 }),
        NOW,
      ),
    ).toBe(true);
    expect(
      cardSnoozed(
        base({ status: "needs_you", needsYou: { kind: "usage_limit" }, openAsks: 1 }),
        NOW,
      ),
    ).toBe(false);
    expect(
      cardSnoozed(
        base({
          status: "needs_you",
          needsYou: { kind: "usage_limit" },
          openAsks: 0,
          openResends: 1,
        } as SnoozeFields),
        NOW,
      ),
    ).toBe(false);
  });
});
