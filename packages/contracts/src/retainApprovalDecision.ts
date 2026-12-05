import type { OrchestrationV2RuntimeRequest } from "./orchestrationV2.ts";

/** A provider's terminal acknowledgement can omit the decision already recorded by the user. */
export function retainApprovalDecision(
  requests: readonly OrchestrationV2RuntimeRequest[],
  next: OrchestrationV2RuntimeRequest,
): OrchestrationV2RuntimeRequest {
  if (next.status !== "resolved" || next.decision !== undefined) return next;
  const decision = requests.find((request) => request.id === next.id)?.decision;
  return decision === undefined ? next : { ...next, decision };
}
