// GOAT 2 seam (P3-R 2b): the host client the lifted v1 inspector reads items through. V1ThreadTimeline installs it
// (as V1ThreadTerminal installs the terminal host, seam state/terminal.ts). v1 reads an item's full detail with
// orchestration.getTurnItem (contracts orchestrationV2.ts:4120-4130, state/queries.ts:487-507 @916b5ccc1b2); GOAT 2 has the
// same command, get_turn_item (goat2-contracts subscribe.rs:199 -> CommandValue.turnItem), answered by the host from the
// log line, its blob, or the engine's read_item. One request per (thread, item, revision) while the row is open.
import { OrchestrationV2TurnItem, type OrchestrationV2GetTurnItemResult } from "@goat/contracts";
import { hostItemRef } from "./itemKeys.ts";
import type { HistoryAddress } from "./projectThread.ts";
import { OUTPUT_NOT_KEPT } from "../../components/chat/OutputLoadError.tsx";
import * as Cause from "effect/Cause";
import * as Schema from "effect/Schema";
import { AsyncResult, Atom } from "effect/reactivity";
import type { HostClient } from "../../../../host/client.ts";
import { appAtomRegistry } from "../../../rpc/atomRegistry";

export const timelineHostAtom = Atom.make<HostClient | null>(null).pipe(Atom.keepAlive);
export const historyAddressRevisionAtom = Atom.make(0).pipe(Atom.keepAlive);
const hostAtom = timelineHostAtom;
const installedHosts = new Map<HostClient, number>();
const historyAddresses = new Map<HostClient, Map<symbol, { ownerThreadId: string; addresses: ReadonlyMap<string, HistoryAddress> }>>();

export function findHistoryAddress(client: HostClient, sourceThreadId: string, key: string): { ownerThreadId: string; address: HistoryAddress } | undefined {
  for (const { ownerThreadId, addresses } of historyAddresses.get(client)?.values() ?? []) {
    const address = addresses.get(key);
    if (address?.sourceThreadId === sourceThreadId) return { ownerThreadId, address };
  }
  return undefined;
}

export function installHistoryAddresses(client: HostClient, threadId: string, addresses: ReadonlyMap<string, HistoryAddress>): () => void {
  let threads = historyAddresses.get(client);
  if (!threads) { threads = new Map(); historyAddresses.set(client, threads); }
  const token = Symbol(threadId);
  threads.set(token, { ownerThreadId: threadId, addresses });
  appAtomRegistry.set(historyAddressRevisionAtom, appAtomRegistry.get(historyAddressRevisionAtom) + 1);
  return () => {
    threads.delete(token);
    if (threads.size === 0) historyAddresses.delete(client);
    appAtomRegistry.set(historyAddressRevisionAtom, appAtomRegistry.get(historyAddressRevisionAtom) + 1);
  };
}

export function installTimelineHost(client: HostClient): () => void {
  installedHosts.set(client, (installedHosts.get(client) ?? 0) + 1);
  appAtomRegistry.set(hostAtom, client);
  return () => {
    const remaining = (installedHosts.get(client) ?? 1) - 1;
    if (remaining > 0) installedHosts.set(client, remaining);
    else installedHosts.delete(client);
    if (remaining <= 0 && appAtomRegistry.get(hostAtom) === client) appAtomRegistry.set(hostAtom, [...installedHosts.keys()].at(-1) ?? null);
  };
}

// GOAT 2 wire JSON (ISO dates) -> v1 item, with v1's own codec, as projectThread.ts decodes log items.
const decodeItem = Schema.decodeUnknownExit(Schema.toCodecJson(OrchestrationV2TurnItem));

export class TurnItemDetailError extends Error {}

/** What the person reads for a refused read (the host's own message is a note for logs, review P2 on 11c177e). */
export function turnItemDetailErrorText(reason: string | undefined): string {
  switch (reason) {
    case "not_available":
      // No blob and no engine copy: an older run's output was never kept (OutputLoadError shows it calmly).
      return OUTPUT_NOT_KEPT;
    case "request_not_found":
    case "thread_not_found":
      return "Output is no longer available.";
    case "not_connected":
    case "disconnected":
    case "no_answer":
      return "Not connected to this Mac's GOAT.";
    default:
      return "Couldn't load this item.";
  }
}

/** The item's full detail from the host; a refusal becomes a sentence for the person. */
export async function fetchTurnItemDetail(client: HostClient, threadId: string, key: string): Promise<OrchestrationV2GetTurnItemResult> {
  // A row is (runId, itemId) (itemKeys.ts): the read names the row's run, so a reused id reads that run's copy.
  const view = client.getSnapshot().state.threads[threadId];
  const address = findHistoryAddress(client, threadId, key)?.address;
  const { itemId, runId } = address ? { itemId: address.originalItemId, runId: address.originalRunId } : hostItemRef(key, view?.lines ?? []);
  const result = await client.command({ type: "get_turn_item", threadId: address?.sourceThreadId ?? threadId, itemId, ...(runId !== null ? { runId } : {}) });
  if (!result.ok) throw new TurnItemDetailError(turnItemDetailErrorText(result.error?.reason));
  const raw = (result.value as { turnItem?: Record<string, unknown> } | undefined)?.turnItem;
  if (raw === undefined || raw === null) return { item: null };
  const exit = decodeItem({ ...raw, ...(key !== itemId ? { id: key } : {}), nodeId: null });
  if (exit._tag !== "Success") throw new TurnItemDetailError("This item's detail could not be read.");
  return { item: exit.value };
}

type DetailResult = AsyncResult.AsyncResult<OrchestrationV2GetTurnItemResult, TurnItemDetailError>;

/** One fetch per key; the atom lives while a mounted inspector reads it. */
export const turnItemDetailFamily = Atom.family((key: string) => {
  const [threadId = "", itemId = ""] = JSON.parse(key) as [string, string, string];
  return Atom.make((get): DetailResult => {
    // Read imperatively, as seam state/terminal.ts does: the installed client lives in appAtomRegistry.
    const client = appAtomRegistry.get(hostAtom);
    if (client === null) return AsyncResult.failure(Cause.fail(new TurnItemDetailError("Not connected to this Mac's GOAT.")));
    let cancelled = false;
    get.addFinalizer(() => { cancelled = true; });
    fetchTurnItemDetail(client, threadId, itemId).then(
      (value) => { if (!cancelled) get.setSelf(AsyncResult.success(value)); },
      (error: unknown) => {
        if (!cancelled) get.setSelf(AsyncResult.failure(Cause.fail(error instanceof TurnItemDetailError ? error : new TurnItemDetailError(String(error)))));
      },
    );
    return AsyncResult.initial(true);
  });
});

export const turnItemDetailKey = (threadId: string, itemId: string, revision: string) => JSON.stringify([threadId, itemId, revision]);
