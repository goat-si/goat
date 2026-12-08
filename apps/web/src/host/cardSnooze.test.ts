import { describe, expect, it } from "vitest";
import { cardSnoozed, type SnoozeFields } from "./cardSnooze.ts";

// The host's rule (crates/goat2-host/src/thread_actions/rules.rs is_snoozed), which every screen now shares.
const NOW = Date.parse("2026-11-30T09:00:00Z");
const at = (minutes: number) => new Date(NOW + minutes * 60_000).toISOString();
const snoozed = (over: Partial<SnoozeFields> = {}): SnoozeFields => ({
  status: "idle",
  snoozedUntil: at(60),
  snoozedAt: at(-10),
  ...over,
});

describe("one snooze rule for every screen (host rules.rs is_snoozed)", () => {
  it("holds while snoozedUntil is ahead and ends when it runs out", () => {
    expect(cardSnoozed(snoozed(), NOW)).toBe(true);
    expect(cardSnoozed(snoozed({ snoozedUntil: at(-1) }), NOW)).toBe(false);
    expect(cardSnoozed(snoozed({ snoozedUntil: null }), NOW)).toBe(false);
    expect(cardSnoozed(snoozed({ snoozedUntil: "not a time" }), NOW)).toBe(false);
  });

  it("a question asked before the snooze keeps it; a newer one, or a second one, wakes it", () => {
    const question = { needsYou: { kind: "question" }, openAsks: 1 };
    expect(cardSnoozed(snoozed({ ...question, needsYouAt: at(-20) }), NOW)).toBe(true);
    expect(cardSnoozed(snoozed({ ...question, needsYouAt: at(-5) }), NOW)).toBe(false);
    expect(cardSnoozed(snoozed({ ...question, needsYouAt: at(-20), openAsks: 2 }), NOW)).toBe(false);
    // Unknown times keep the thread visible.
    expect(cardSnoozed(snoozed({ ...question, needsYouAt: null }), NOW)).toBe(false);
    expect(cardSnoozed(snoozed({ ...question, needsYouAt: at(-20), snoozedAt: null }), NOW)).toBe(false);
  });

  it("any request other than a question or standalone usage limit wakes it", () => {
    expect(cardSnoozed(snoozed({ needsYou: { kind: "approval" }, needsYouAt: at(-20) }), NOW)).toBe(false);
    expect(
      cardSnoozed(
        snoozed({ status: "needs_you", needsYou: { kind: "usage_limit" }, openAsks: 0 }),
        NOW,
      ),
    ).toBe(true);
    expect(
      cardSnoozed(
        snoozed({ status: "needs_you", needsYou: { kind: "usage_limit" }, openAsks: 1 }),
        NOW,
      ),
    ).toBe(false);
    expect(
      cardSnoozed(
        snoozed({
          status: "needs_you",
          needsYou: { kind: "usage_limit" },
          openAsks: 0,
          openResends: 1,
        } as SnoozeFields),
        NOW,
      ),
    ).toBe(false);
  });

  it("a run that failed after the snooze wakes it; one that failed before keeps it", () => {
    expect(cardSnoozed(snoozed({ status: "failed", latestRunCompletedAt: at(-5) }), NOW)).toBe(false);
    expect(cardSnoozed(snoozed({ status: "failed", latestRunCompletedAt: at(-20) }), NOW)).toBe(true);
    expect(cardSnoozed(snoozed({ status: "failed", snoozedAt: null }), NOW)).toBe(false);
  });
});
