// Seam (lane F): replaces v1 apps/web/src/components/chat/ComputerUseHistorySection.tsx @916b5cc. Planned: computer-use history is a v1 environment command GOAT 2 does not have (Part 2).
// Listed in docs/PROVENANCE.md (v1 bridge table).
import type { EnvironmentId, ThreadId } from "@goat/contracts";

export function ComputerUseHistorySection(_props: {
  readonly environmentId: EnvironmentId;
  readonly threadId: ThreadId;
  /** Lane F (BranchToolbar): the lifted ThreadDetailsPanel.tsx:262-266 passes it. */
  readonly hideWithoutPermission?: boolean;
}) {
  return null;
}
