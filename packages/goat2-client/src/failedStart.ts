/** The summary only host actor.rs start_failed_hold writes (pinned against the Rust source by web failedMarks.test.tsx). */
export const FAILED_START_SUMMARY = "The engine could not start. Retry or drop?";

/**
 * A run whose engine could not start (host actor.rs start_failed_hold): the host opens a resend hold next to that run's
 * failed run.finished, so the card says needs_you. It is a failed run (GOAT 1 marks it failed, threadListPriority.ts:35-63),
 * never a question: the sidebar, Lineage and the needs-you count read it as failed, while the thread keeps its Retry /
 * Drop banner. An unconfirmed send (resend after an unknown outcome, O-2) or any other open ask stays a needs-you item.
 * Only the summary tells the two apart on a card: an unconfirmed steer's resend can sit next to a run that later failed.
 */
export function isFailedStartHold(
  card: {
    readonly needsYou?: { readonly kind: string; readonly summary?: string } | null | undefined;
    readonly latestRunOutcome?: string | null | undefined;
    readonly activeRunId?: string | null | undefined;
    readonly openAsks?: number | null | undefined;
    readonly openResends?: number | null | undefined;
  } | null | undefined,
): boolean {
  return (
    card?.needsYou?.kind === "resend" &&
    card.needsYou.summary === FAILED_START_SUMMARY &&
    card.latestRunOutcome === "failed" &&
    !card.activeRunId &&
    (card.openAsks ?? 0) === 0 &&
    (card.openResends ?? 1) <= 1
  );
}
