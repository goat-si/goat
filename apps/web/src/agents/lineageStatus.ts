import type { ThreadCard } from "@goat2/contracts-rs";
import { isFailedStartHold } from "../host/cardSelectors.ts";
import type { useWebT, WebTranslationKey } from "../i18n/index.ts";
import { cardNeedsYouCount } from "../requests/needsYouCount.ts";
import type { AgentEntry, AgentLifecycle } from "./model.ts";

type Translate = ReturnType<typeof useWebT>;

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

function lineageStatus(lifecycle: AgentLifecycle): string {
  return lifecycle === "done" ? "completed" : lifecycle === "unknown" ? "idle" : lifecycle;
}

export function cardLineageStatus(card: ThreadCard, agent?: AgentEntry): string {
  if (card.fenced || card.workspace?.preparation === "failed" || (card.status === "failed" && !card.activeRunId)) return "failed";
  const current = childLifecycle(card);
  if (card.status === "idle" && (current === "interrupted" || current === "done" || current === "failed")) return lineageStatus(current);
  if (card.archivedAt === null && (card.status === "waiting" || cardNeedsYouCount(card) > 0)) return "waiting";
  if (current === "unknown" && card.archivedAt === null && !card.latestRunOutcome && agent) return agentLineageStatus(agent);
  return lineageStatus(current);
}

export function lineageStatusLabel(status: string, t: Translate): string {
  const key: WebTranslationKey = status === "running" ? "lineage.status.running"
    : status === "queued" ? "agents.status.queued"
    : status === "waiting" ? "agents.row.status.waiting"
    : status === "completed" ? "lineage.status.done"
    : status === "failed" ? "agents.status.failed"
    : status === "interrupted" ? "agents.status.stopped"
    : "agents.row.status.idle";
  return t(key);
}

export function agentLineageStatus(agent: AgentEntry): string {
  if (agent.lifecycle === "done" || agent.lifecycle === "failed" || agent.lifecycle === "interrupted") return lineageStatus(agent.lifecycle);
  return agent.needsYou || agent.waiting ? "waiting" : lineageStatus(agent.lifecycle);
}
