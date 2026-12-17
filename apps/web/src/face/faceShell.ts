// GOAT 2 seam (lane F, face engine): a GOAT 2 bot's activity as v1's face input (client-runtime goatBot/face.ts
// GoatBotFaceInput). The shell is the bot's session thread card as v1's thread shell (seam sidebar/cardShell.ts, its
// decoded source); the tasks are its worker threads' cards, read as v1 goatBotFaceTasks reads task chips (face.ts:276-299):
// needs_you = waiting on the person, queued / running = going (since = its card time), else the newest that ended
// (failed, or completed once it answered).
import type { GoatBotFaceInput, GoatBotFaceShell, GoatBotFaceTasks } from "@goat2/client-runtime/goatBot/face";
import { cardShell, type Goat2SidebarCard } from "../sidebar/cardShell.ts";

export function botFaceShell(card: Goat2SidebarCard | null): GoatBotFaceShell | null {
  if (!card) return null;
  return cardShell(card, { [card.id]: card })?.source ?? null;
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
    } else if (card.status === "failed" || card.latestAnswerExcerpt.length > 0) {
      const status = card.status === "failed" ? "failed" : "completed";
      if (Number.isFinite(at) && (ended === null || at > ended.at)) ended = { status, at };
    }
  }
  return { waiting, active, ended: waiting > 0 || active > 0 ? null : ended, activeSince };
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
