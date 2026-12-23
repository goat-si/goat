// Parity-Pair: crates/goat2-client-core/src/feed_projection/usage_limit.rs
import type { LogLine, RequestOpened } from "@goat2/contracts-rs";

export interface UsageLimitRecovery {
  readonly requestId: string | null;
  readonly runId: string | null;
  readonly summary: string;
  readonly resetAt: string | null;
  readonly resetUnknown: boolean;
}

const unknownReset = "The provider did not say when this limit resets; GOAT checks again at the time shown.";
const requestRun = (id: string) => /^usage_limit:(\d+):(.+)$/.exec(id);

/** Project the host's active usage limit, including a provider-switch withdrawal. */
export function usageLimitRecovery(requests: ReadonlyArray<RequestOpened>, lines: ReadonlyArray<LogLine>): UsageLimitRecovery | null {
  const ordered = [...lines].sort((a, b) => a.seq - b.seq);
  const latestRun = [...ordered].reverse().find((line) => line.type === "run.finished" || line.type === "run.started");
  const failedRun = latestRun?.type === "run.finished" && latestRun.outcome === "failed" ? latestRun : null;
  const failedRunId = failedRun?.runId ?? null;
  let active: RequestOpened | null = null;
  for (const request of requests) {
    if (request.kind !== "usage_limit") continue;
    const generation = Number(requestRun(request.requestId)?.[1] ?? 0);
    const currentGeneration = Number(active ? requestRun(active.requestId)?.[1] ?? 0 : 0);
    if (!active || Number(Boolean(request.expiresAt)) > Number(Boolean(active.expiresAt)) ||
      (Boolean(request.expiresAt) === Boolean(active.expiresAt) && generation >= currentGeneration)) active = request;
  }
  const present = (request: RequestOpened, requestId: string | null, runId: string | null): UsageLimitRecovery => ({
    requestId, runId, summary: request.summary, resetAt: request.expiresAt ?? null,
    resetUnknown: request.context === unknownReset,
  });
  if (active) return present(active, active.requestId, requestRun(active.requestId)?.[2] ?? failedRunId);
  if (!failedRun || !failedRunId) return null;
  const opened = [...ordered].reverse().find((line) => line.type === "request.opened" && line.kind === "usage_limit" && requestRun(line.requestId)?.[2] === failedRunId);
  if (!opened || opened.type !== "request.opened") return null;
  const resolved = [...ordered].reverse().find((line) => line.type === "request.resolved" && line.requestId === opened.requestId);
  // Only a host close after the run failed (a provider switch) keeps the recovery: a limit withdrawn while the run
  // went on (model output cleared it) did not stop that run, whatever it failed on later.
  return resolved?.type === "request.resolved" && resolved.outcome === "withdrawn" && resolved.seq > failedRun.seq
    ? present(opened, null, failedRunId)
    : null;
}
