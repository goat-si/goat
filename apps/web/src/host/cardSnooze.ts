// One snooze rule for every screen that reads a GOAT 2 card (owner routing, Neon audit at d8dd6eb485d item E): the
// host's rule (crates/goat2-host/src/thread_actions/rules.rs is_snoozed, P5-T, ported from v1 threadSettled.ts:89-165
// effectiveSnoozed). The sidebar's sections and row menu and the notifications all ask this, so a thread that raised
// its hand after its snooze reads as awake everywhere at once.
const ms = (value: string | null | undefined): number | null => {
  if (value == null) return null;
  const parsed = Date.parse(value);
  return Number.isFinite(parsed) ? parsed : null;
};

/** The card fields the rule reads (the host ThreadCard and the sidebar's card both carry them). */
export interface SnoozeFields {
  readonly snoozedUntil?: string | null | undefined;
  readonly snoozedAt?: string | null | undefined;
  readonly needsYou?: { readonly kind: string } | null | undefined;
  readonly needsYouAt?: string | null | undefined;
  readonly openAsks?: number | null | undefined;
  readonly status: string;
  readonly latestRunCompletedAt?: string | null | undefined;
}

/** A snooze in force at now (ms) unless the thread raised its hand after it: any request other than one question
 * asked before the snooze wakes it (snoozing an open question means "ask me later"; only a newer one, or more than
 * one, wakes it), and so does a run that failed after the snooze. Unknown times keep the thread visible. */
export function cardSnoozed(card: SnoozeFields, now: number): boolean {
  const until = ms(card.snoozedUntil);
  if (until === null || until <= now) return false;
  const snoozedAt = ms(card.snoozedAt);
  const needs = card.needsYou;
  if (needs) {
    if (needs.kind !== "question") return false;
    const opened = ms(card.needsYouAt);
    if (snoozedAt === null || opened === null || (card.openAsks ?? 0) > 1 || opened > snoozedAt) return false;
  }
  if (card.status === "failed") {
    if (snoozedAt === null) return false;
    const done = ms(card.latestRunCompletedAt);
    if (done !== null && done > snoozedAt) return false;
  }
  return true;
}
