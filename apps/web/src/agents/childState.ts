import type { ThreadCard } from "@goat2/contracts-rs";
import { isFailedStartHold } from "../host/cardSelectors.ts";
import { matchesThreadParent } from "../host/threadIdentity.ts";
import type { AgentLifecycle } from "./model.ts";

export function isDelegatedChild(card: ThreadCard, parentKey: string, cards: Readonly<Record<string, ThreadCard>>, localNodeId?: string | null) {
  return card.parent === null && card.launchedBy?.via === "delegate_task"
    && (!card.launchedBy.kind || card.launchedBy.kind === "launch")
    && matchesThreadParent(card, parentKey, cards, { localNodeId });
}

export function agentLifecycle(status: string): AgentLifecycle {
  switch (status) {
    case "queued": return "queued";
    case "pending": case "running": case "waiting": case "needs_you": return "running";
    case "completed": return "done";
    case "failed": return "failed";
    case "cancelled": case "interrupted": case "interrupted_by_restart": case "stopped_by_person": return "interrupted";
    default: return "unknown";
  }
}

// The last answer can belong to an earlier run. Only the outcome or a child report settles this one.
export function childLifecycle(card: ThreadCard, reported?: string | null): AgentLifecycle {
  const outcome = card.latestRunOutcome ?? reported ?? "unknown";
  if (card.archivedAt !== null) return agentLifecycle(outcome);
  if (card.activeRunId) return "running";
  if (isFailedStartHold(card)) return "failed";
  if (card.status === "needs_you") return "unknown";
  return agentLifecycle(card.status === "idle" ? outcome : card.status);
}
