import type { WorktreeMcpSetupScriptStatus, WorktreeMcpSetupScriptStatusKnown, WorktreeMcpContinuationStatus, WorktreeMcpContinuationStatusKnown } from "./generated/index.ts";

/** Narrow a decoded setup status to the variants understood by this version. */
export function isKnownWorktreeMcpSetupScriptStatus(value: WorktreeMcpSetupScriptStatus): value is WorktreeMcpSetupScriptStatusKnown {
  return value.status === "completed" || value.status === "started-in-background" || value.status === "started" || value.status === "no-script" || value.status === "skipped" || value.status === "failed";
}

/** Narrow a decoded continuation status to the variants understood by this version. */
export function isKnownWorktreeMcpContinuationStatus(value: WorktreeMcpContinuationStatus): value is WorktreeMcpContinuationStatusKnown {
  return value.status === "scheduled" || value.status === "skipped" || value.status === "failed";
}
