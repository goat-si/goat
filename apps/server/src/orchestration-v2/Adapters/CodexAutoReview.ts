import type * as CodexSchema from "effect-codex-app-server/schema";

export function recordCodexAutoReviewDenial(
  context: { autoReviewDenials?: Map<string, string> },
  payload: CodexSchema.V2ItemGuardianApprovalReviewCompletedNotification,
): void {
  const rationale = payload.review.rationale?.trim();
  if (payload.review.status !== "denied" || !payload.targetItemId || !rationale) return;
  (context.autoReviewDenials ??= new Map()).set(
    payload.targetItemId,
    `Auto-review denied this command: ${rationale}`,
  );
}

export function resolveCodexCommandDeclinedOutput(
  context: { autoReviewDenials?: Map<string, string> },
  item: {
    readonly id: string;
    readonly status: string;
    readonly aggregatedOutput?: string | null | undefined;
  },
): {
  readonly declined: boolean;
  readonly output: string | null | undefined;
} {
  const declined = item.status === "declined";
  const denial = declined ? context.autoReviewDenials?.get(item.id) : undefined;
  if (declined) context.autoReviewDenials?.delete(item.id);
  return {
    declined,
    output: denial !== undefined && !item.aggregatedOutput ? denial : item.aggregatedOutput,
  };
}
