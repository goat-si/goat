import type { ThreadCard } from "@goat2/contracts-rs";
import { isFailedStartHold } from "../host/cardSelectors.ts";
import type { useWebT, WebTranslationKey } from "../i18n/index.ts";
import type { AgentEntry } from "./model.ts";

type Translate = ReturnType<typeof useWebT>;

export function cardLineageStatus(card: ThreadCard): string {
  if (card.fenced !== undefined && card.fenced !== null) return "failed";
  if (card.workspace?.preparation === "failed") return "failed";
  if (card.status === "failed") return "failed";
  if (isFailedStartHold(card)) return "failed";
  if (card.status === "needs_you" || card.needsYou !== null) return "waiting";
  if (card.activeRunId || card.status === "running") return "running";
  if (card.status === "queued") return "queued";
  if (card.latestRunOutcome === "failed") return "failed";
  if (card.latestRunOutcome === "interrupted") return "interrupted";
  if (card.latestRunOutcome === "completed" || card.latestAnswerExcerpt.length > 0) return "completed";
  return "idle";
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
  if (agent.needsYou) return "waiting";
  switch (agent.lifecycle) {
    case "running":
      return "running";
    case "queued":
      return "queued";
    case "done":
      return "completed";
    case "failed":
      return "failed";
    case "interrupted":
      return "interrupted";
    default:
      return "idle";
  }
}
