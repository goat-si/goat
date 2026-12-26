// Reads the item of an open approval that the loaded lines do not hold (get_turn_item, from the thread's own machine), so a
// person can see the whole request before they approve it. Kept while the composer is open; nothing is read by itself.
import { useState } from "react";
import { isKnownTurnItem, type MachineRef } from "@goat2/contracts-rs";
import { textWasCut } from "../dock/approvalText.ts";
import type { HostClient } from "../host/client.ts";
import type { RequestOpened, TurnItem } from "../host/wire.ts";

/** The item is the request's own: an engine can use an item id again in a later turn. */
function isItemOf(item: TurnItem | undefined, request: RequestOpened): item is TurnItem {
  if (!item || !isKnownTurnItem(item) || item.type !== "approval_request" || item.id !== request.itemId) return false;
  return request.runId === null ? item.requestId === request.requestId : item.runId === request.runId;
}

export function useWholeRequest(input: {
  readonly client: HostClient;
  readonly threadId: string | null;
  readonly machine: MachineRef | undefined;
  /** The thread's place in the store: an item never shows on another thread's request. */
  readonly scope: string | null;
  readonly openRequests: ReadonlyArray<RequestOpened>;
  readonly requestItems: Readonly<Record<string, TurnItem>>;
}): {
  readonly requestItems: Readonly<Record<string, TurnItem>>;
  /** Requests that were read and still lack a part: there is no more of them. */
  readonly noMore: ReadonlySet<string>;
  /** Resolves to false when the request could not be read. */
  readonly load: (requestId: string) => Promise<boolean>;
} {
  const { client, threadId, machine, scope, openRequests } = input;
  const [read, setRead] = useState<{ readonly scope: string | null; readonly items: Readonly<Record<string, TurnItem>> }>({ scope, items: {} });
  const own = openRequests.flatMap((request) => {
    const item = read.scope === scope ? read.items[request.requestId] : undefined;
    return isItemOf(item, request) ? [[request.requestId, item] as const] : [];
  });
  const requestItems = own.length === 0 ? input.requestItems : { ...input.requestItems, ...Object.fromEntries(own) };
  const noMore = new Set(own.flatMap(([requestId, item]) => (isKnownTurnItem(item) && item.type === "approval_request" && (textWasCut(item.prompt) || textWasCut(item.reason)) ? [requestId] : [])));
  const load = async (requestId: string): Promise<boolean> => {
    const request = openRequests.find((open) => open.requestId === requestId);
    if (!threadId || !request?.itemId) return false;
    const result = await client
      .command({ type: "get_turn_item", threadId, itemId: request.itemId, ...(request.runId ? { runId: request.runId } : {}), ...(machine ? { machine } : {}) })
      .catch(() => null);
    const item = result?.ok ? (result.value as { readonly turnItem?: TurnItem } | undefined)?.turnItem : undefined;
    if (!isItemOf(item, request)) return false;
    setRead((before) => ({ scope, items: { ...(before.scope === scope ? before.items : {}), [requestId]: item } }));
    return true;
  };
  return { requestItems, noMore, load };
}
