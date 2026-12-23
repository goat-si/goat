// Parity-Pair: crates/goat2-client-core/src/domains/bot_session/projections.rs
type RunFields = {
  lastRun?: { status: string; dispatchStatus: string } | undefined;
  lastRunStatus: string;
  lastRunError?: string | null | undefined;
};

// Older servers wrote the bare terminal status into lastRunError; a client showing the
// badge drops that repeat and keeps a real reason.
export function scheduledTaskRunPresentation<T extends RunFields>(task: T) {
  const error = task.lastRunError ?? null;
  return {
    ...runOutcome(task),
    error: task.lastRun !== undefined && error === task.lastRun.status ? null : error,
  };
}

function runOutcome(task: RunFields) {
  if (task.lastRun === undefined) {
    if (task.lastRunStatus === "succeeded")
      return { label: "Dispatched (legacy)", tone: "outline" } as const;
    if (task.lastRunStatus === "never") return { label: "Not run", tone: "outline" } as const;
    if (task.lastRunStatus === "failed") return { label: "Failed", tone: "error" } as const;
    return { label: "Outcome unavailable", tone: "outline" } as const;
  }
  return runStatusPresentation(task.lastRun.status, task.lastRun.dispatchStatus === "failed");
}

/** A run status in the last-run words; a status this client does not know reads as unavailable. */
export function runStatusPresentation(status: string, dispatchFailed: boolean) {
  if (status === "dispatching") return { label: "Dispatching", tone: "info" } as const;
  if (status === "queued") return { label: "Queued", tone: "info" } as const;
  if (status === "running") return { label: "Running", tone: "info" } as const;
  if (status === "completed") return { label: "Completed", tone: "success" } as const;
  if (status === "failed")
    return { label: dispatchFailed ? "Dispatch failed" : "Failed", tone: "error" } as const;
  if (status === "interrupted") return { label: "Interrupted", tone: "warning" } as const;
  if (status === "cancelled") return { label: "Cancelled", tone: "outline" } as const;
  if (status === "rolled_back") return { label: "Rolled back", tone: "warning" } as const;
  return { label: "Outcome unavailable", tone: "outline" } as const;
}
