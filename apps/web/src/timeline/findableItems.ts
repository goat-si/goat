import type { OrchestrationV2ProjectedTurnItem } from "@goat2/contracts";
import type { MessagesTimelineRow } from "./messages-timeline/types.ts";

type RowsFilter = (rows: MessagesTimelineRow[]) => MessagesTimelineRow[];
type Items = ReadonlyArray<OrchestrationV2ProjectedTurnItem>;
const byFilter = new WeakMap<RowsFilter, WeakMap<Items, Items>>();

/** The items find looks through: another agent's message the surface leaves out (botChatRows.ts) is no match, since
 * there would be no row to show it on. */
export function findableItems(items: Items, rowsFilter: RowsFilter | undefined): Items {
  if (rowsFilter === undefined) return items;
  let cache = byFilter.get(rowsFilter);
  if (cache === undefined) byFilter.set(rowsFilter, (cache = new WeakMap()));
  let result = cache.get(items);
  if (result === undefined) {
    const kept = items.filter(({ item }) => {
      if (item.type !== "user_message" || item.createdBy !== "agent") return true;
      const message = { role: "user", text: item.text, createdBy: item.createdBy, creationSource: item.creationSource, senderThreadId: item.senderThreadId };
      return rowsFilter([{ kind: "message", id: item.id, message } as unknown as MessagesTimelineRow]).length > 0;
    });
    result = kept.length === items.length ? items : kept;
    cache.set(items, result);
  }
  return result;
}
