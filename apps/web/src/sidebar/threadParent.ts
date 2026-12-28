// The display edge never changes launch provenance or a hidden task's owner. Keep this
// check pure so the demo host uses the same walk as the picker and the pointer sensor.
import { jobIdOfCard } from "../external-jobs/model.ts";
import { cloudRefOfRow } from "../ui-state/rowPlace.ts";
import type { Goat2SidebarCard } from "./cardShell.ts";

type Card = Pick<Goat2SidebarCard, "id" | "machine" | "archivedAt" | "parent" | "sideChatOf" | "launchedBy" | "organizedParentThreadId">;

export function isParentRow(card: Card): boolean {
  return card.archivedAt == null && card.sideChatOf == null && card.parent == null;
}

export function hasDisplayParent(card: Card): boolean {
  return card.organizedParentThreadId === undefined ? !!card.launchedBy : card.organizedParentThreadId !== null;
}

/** Has a parent or launcher on its own machine that a detach (#7242) cuts. A launch from another machine stays linked. */
export function canDetachThread(card: Pick<Card, "parent" | "sideChatOf" | "launchedBy">): boolean {
  return card.sideChatOf == null && (card.parent != null || (card.launchedBy != null && card.launchedBy.environmentId == null));
}

/** The frame that detaches a thread on the machine that owns it. */
export function detachThreadFrame(card: Pick<Card, "id" | "machine">) {
  return {
    type: "set_thread_parent" as const, threadId: card.id, parentThreadId: null, detach: true,
    ...(card.machine ? { machine: card.machine } : {}),
  };
}

export function canNestThread(source: Card, target: Card, lookup: (id: string) => Card | undefined, localNodeId?: string | null): boolean {
  // An external job or a cloud session is no thread: nothing nests under it, and it nests nowhere.
  if (cloudRefOfRow(source.id) || cloudRefOfRow(target.id)) return false;
  if (!isParentRow(source) || !isParentRow(target) || jobIdOfCard(source.id) !== null || jobIdOfCard(target.id) !== null) return false;
  const seen = new Set([source.id]);
  let at: Card | undefined = target;
  for (let depth = 0; at && depth < 256; depth++) {
    if (at.machine?.nodeId !== source.machine?.nodeId || seen.has(at.id)) return false;
    seen.add(at.id);
    let next: string | null | undefined = at.parent?.threadId ?? at.organizedParentThreadId;
    // A job's thread names the job as its launcher in the list only (external-jobs/jobCards.ts): it is a top-level thread.
    if (next === undefined && jobIdOfCard(at.launchedBy?.threadId ?? "") !== null) return true;
    if (next === undefined) {
      const machine = at.launchedBy?.environmentId;
      if (machine != null && machine !== (source.machine?.nodeId ?? localNodeId)) return false;
      next = at.launchedBy?.threadId ?? null;
    }
    if (next === null) return true;
    at = lookup(next);
    if (at?.id !== next) return false;
  }
  return false;
}
