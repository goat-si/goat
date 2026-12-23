// Parity-Pair: crates/goat2-client-core/src/activity/rules.rs
// The card snooze rule (matches crates/goat2-host/src/thread_actions/rules.rs is_snoozed), read by the web sidebar,
// thread menu and notifications over host ThreadCard fields.

const parseIsoMs = (value: string | null | undefined): number | null => {
  if (value == null) return null;
  const parsed = Date.parse(value);
  return Number.isFinite(parsed) ? parsed : null;
};

/** The card fields read by `cardSnoozed` (carried by host `ThreadCard` and sidebar view models). */
export interface SnoozeFields {
  readonly snoozedUntil?: string | null | undefined;
  readonly snoozedAt?: string | null | undefined;
  readonly needsYou?: { readonly kind: string } | null | undefined;
  readonly needsYouAt?: string | null | undefined;
  readonly openAsks?: number | null | undefined;
  readonly openResends?: number | null | undefined;
  readonly status: string;
  readonly latestRunCompletedAt?: string | null | undefined;
}

/**
 * True when a snooze is still in force at `now` (epoch ms), unless the thread raised its hand after
 * the snooze: any request other than one question asked before the snooze (or a standalone usage
 * limit with no open asks or resends) wakes it, as does a run that failed after the snooze.
 * Unknown timestamps keep the thread visible.
 */
export function cardSnoozed(card: SnoozeFields, now: number): boolean {
  const until = parseIsoMs(card.snoozedUntil);
  if (until === null || until <= now) return false;
  const snoozedAt = parseIsoMs(card.snoozedAt);
  const needs = card.needsYou;
  if (needs) {
    if (needs.kind === "usage_limit") {
      if ((card.openAsks ?? 0) > 0 || (card.openResends ?? 0) > 0) return false;
    } else {
      if (needs.kind !== "question") return false;
      const opened = parseIsoMs(card.needsYouAt);
      if (snoozedAt === null || opened === null || (card.openAsks ?? 0) > 1 || opened > snoozedAt) return false;
    }
  }
  if (card.status === "failed") {
    if (snoozedAt === null) return false;
    const done = parseIsoMs(card.latestRunCompletedAt);
    if (done !== null && done > snoozedAt) return false;
  }
  return true;
}
