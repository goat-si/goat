// Seam (lane F): replaces v1 apps/web/src/components/chat/HandoffCard.tsx @916b5cc. v1 human handoffs (approvals routed to another environment or person) are not in GOAT 2; decisionInbox (seam) yields
// none, so the dock never mounts this card. GOAT 2's asks reach the dock as approvals and questions.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import type { EnvironmentId, Handoff } from "@goat/contracts";

export function HandoffCard(_props: {
  environmentId: EnvironmentId;
  handoff: Handoff;
  inherited: boolean;
  layout?: "dock";
  offline?: boolean;
}) {
  return null;
}
