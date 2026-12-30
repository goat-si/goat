// Map session and worker cards to v1 face inputs (goatBotFaceTasks, face.ts:276-299).
// The sidebar treats answer text as completion even after a stop. Only a completed
// latestRunOutcome should trigger a celebration.
import type { GoatBotFaceInput, GoatBotFaceShell, GoatBotFaceTasks } from "@goat2/client/runtime/goatBot/face";
import { cardShell, type Goat2SidebarCard } from "../sidebar/cardShell.ts";

export function botFaceShell(card: Goat2SidebarCard | null): GoatBotFaceShell | null {
  if (!card) return null;
  const shell = cardShell(card, { [card.id]: card })?.source ?? null;
  return shell?.status === "completed" && card.latestRunOutcome !== "completed" ? { ...shell, status: "idle" } : shell;
}

export function botFaceTasks(workers: ReadonlyArray<Goat2SidebarCard>): GoatBotFaceTasks | null {
  if (workers.length === 0) return null;
  let waiting = 0;
  let active = 0;
  let ended: GoatBotFaceTasks["ended"] = null;
  let activeSince: number | null = null;
  for (const card of workers) {
    const at = Date.parse(card.updatedAt);
    if (card.status === "needs_you") waiting++;
    else if (card.status === "queued" || card.status === "running") {
      active++;
      if (Number.isFinite(at) && (activeSince === null || at > activeSince)) activeSince = at;
    } else if (card.status === "failed" || card.latestAnswerExcerpt.length > 0 || endedOtherwise(card)) {
      const status = card.status === "failed" ? "failed" : card.latestRunOutcome === "completed" ? "completed" : "cancelled";
      if (Number.isFinite(at) && (ended === null || at > ended.at)) ended = { status, at };
    }
  }
  return { waiting, active, ended: waiting > 0 || active > 0 ? null : ended, activeSince };
}

/** The last run ended, and not by completing. It may have been stopped before it wrote anything. */
function endedOtherwise(card: Goat2SidebarCard): boolean {
  return Boolean(card.latestRunOutcome) && card.latestRunOutcome !== "completed";
}

export function botFaceInput(
  card: Goat2SidebarCard | null,
  workers: ReadonlyArray<Goat2SidebarCard>,
  waitingCount: number,
  reading: boolean,
  connecting = false,
): GoatBotFaceInput {
  return {
    activity: reading ? { state: "reading" } : null,
    waitingCount,
    shell: botFaceShell(card),
    tasks: botFaceTasks(workers),
    ...(connecting ? { connecting: true } : {}),
  };
}
