import type { ThreadCard } from "@goat2/contracts-rs";
import { childLifecycle } from "./childState.ts";
import type { useWebT, WebTranslationKey } from "../i18n/index.ts";
import { cardNeedsYouCount } from "../requests/needsYouCount.ts";
import type { AgentEntry, AgentLifecycle } from "./model.ts";

type Translate = ReturnType<typeof useWebT>;

function lineageStatus(lifecycle: AgentLifecycle): string {
  return lifecycle === "done" ? "completed" : lifecycle === "unknown" ? "idle" : lifecycle;
}

export function cardLineageStatus(card: ThreadCard, agent?: AgentEntry): string {
  if (card.fenced || card.workspace?.preparation === "failed" || (card.status === "failed" && !card.activeRunId)) return "failed";
  if (card.archivedAt === null && (card.status === "waiting" || cardNeedsYouCount(card) > 0)) return "waiting";
  const current = childLifecycle(card);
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
  return agent.needsYou || agent.waiting ? "waiting" : lineageStatus(agent.lifecycle);
}
