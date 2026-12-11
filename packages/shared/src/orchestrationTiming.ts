// Moved to @goat2/client (Cut 3E): orchestration-timing; v1 callers keep this path.
export * from "@goat2/client/orchestration-timing";

import type { OrchestrationV2Subagent } from "@goat2/contracts";
import type { SubagentStatus } from "@goat2/client/orchestration-timing";
type Assert<T extends true> = T;
export type ContractFitsClient = Assert<
  [OrchestrationV2Subagent["status"], SubagentStatus] extends [
    SubagentStatus,
    OrchestrationV2Subagent["status"],
  ]
    ? true
    : false
>;
