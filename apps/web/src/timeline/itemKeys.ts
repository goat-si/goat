// GOAT 2 seam (lane F, owner P1 2026-11-30: Jun's Antigravity thread showed a new turn's rows inside the previous turn).
// An engine can reuse an item id in later runs: ACP numbered its items per engine process, so a relaunched agent on the
// same session wrote acp-turn-<session>-2:assistant:2 again in a new run. The log keeps them apart (every item.completed
// names its run), so an item is (runId, itemId). v1's timeline keys a row by its item id alone, so the timeline gets one
// id per (run, item): the first run that completes an id keeps it as is (every thread without reuse is unchanged), and a
// later run's item with the same id becomes <itemId>@run:<runId>. Whatever asks the host about a row parses it back.
import { isItemOfWork, type SubagentItem } from "@goat2/client/ending-work";
import type { LiveWorkItem } from "@goat2/contracts-rs";
import { threadKeyParts } from "../host/threadIdentity.ts";

const RUN_SEPARATOR = "@run:";

/** A later run's id for an item id an earlier run already used. */
export function qualifiedItemId(itemId: string, runId: string): string {
  return itemId + RUN_SEPARATOR + runId;
}

export function matchesWorkflowWork(
  threadId: string,
  item: Pick<SubagentItem, "id" | "threadId" | "runId" | "driver" | "subagentId">,
  work: Pick<LiveWorkItem, "driver" | "taskId" | "runId" | "itemId">,
): boolean {
  if (work.taskId !== item.subagentId || (item.threadId !== threadId && item.threadId !== threadKeyParts(threadId)?.threadId)) return false;
  if (isItemOfWork(work, item)) return true;
  const { runId, itemId } = work;
  if (runId === undefined) return false;
  // Recreate the projected address exactly. A host item id can itself contain "@run:".
  const fork = item.runId === JSON.stringify([threadId, runId]);
  if (!fork && item.runId !== runId) return false;
  if (itemId !== undefined && item.id !== (fork ? JSON.stringify([threadId, itemId, runId]) : qualifiedItemId(itemId, runId))) return false;
  return isItemOfWork(work, { driver: item.driver, id: itemId ?? item.id, runId });
}

/** A timeline row's item id as the host knows it, with the run it names (null: the run that used the id first). */
export function parseItemKey(key: string): { readonly itemId: string; readonly runId: string | null } {
  const at = key.lastIndexOf(RUN_SEPARATOR);
  return at < 0 ? { itemId: key, runId: null } : { itemId: key.slice(0, at), runId: key.slice(at + RUN_SEPARATOR.length) };
}

/** The host's address of a row's item (get_turn_item itemId + runId, C5-27): a qualified id names its run; a plain id is
 * the run that first completed it in the thread's lines (the host answers a read without runId with the newest copy,
 * which for a plain row of a reused id is another run's). Unknown (not in the lines): no runId. */
export function hostItemRef(key: string, lines: ReadonlyArray<{ readonly type: string; readonly runId?: string | null; readonly item?: { readonly id: string } }>): { readonly itemId: string; readonly runId: string | null } {
  const parsed = parseItemKey(key);
  if (parsed.runId !== null) return parsed;
  for (const line of lines) if (line.type === "item.completed" && line.item?.id === parsed.itemId && line.runId) return { itemId: parsed.itemId, runId: line.runId };
  return parsed;
}

export class ItemIdOwners {
  private readonly owners = new Map<string, string>();

  /** An item.completed line in log order: the first run to complete an id owns it. */
  claim(itemId: string, runId: string): string {
    if (!this.owners.has(itemId)) this.owners.set(itemId, runId);
    return this.key(itemId, runId);
  }

  key(itemId: string, runId: string | null): string {
    const owner = this.owners.get(itemId);
    return owner === undefined || runId === null || owner === runId ? itemId : qualifiedItemId(itemId, runId);
  }
}
