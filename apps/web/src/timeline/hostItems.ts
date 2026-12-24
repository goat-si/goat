// GOAT 2 seam (P3-R 2b): the host client the lifted v1 inspector reads items through. V1ThreadTimeline installs it
// (as V1ThreadTerminal installs the terminal host, seam state/terminal.ts). v1 reads an item's full detail with
// orchestration.getTurnItem (contracts orchestrationV2.ts:4120-4130, state/queries.ts:487-507 @916b5ccc1b2); GOAT 2 has the
// same command, get_turn_item (goat2-contracts subscribe.rs:199 -> CommandValue.turnItem), answered by the host from the
// log line, its blob, or the engine's read_item. One request per (thread, item, revision) while the row is open.
import { OrchestrationV2TurnItem, type OrchestrationV2GetTurnItemResult } from "@goat2/contracts";
import { readToolOutputImage, toolOutputImageBlocks } from "@goat2/client/runtime/shared/toolOutput";
import { hostItemRef } from "./itemKeys.ts";
import type { HistoryAddress } from "./projectThread.ts";
import { OUTPUT_EMPTY, OUTPUT_NOT_KEPT, OUTPUT_OMITTED_DISK_PRESSURE, OUTPUT_OMITTED_TOO_LARGE } from "../components/chat/OutputLoadError.tsx";
import * as Cause from "effect/Cause";
import * as Schema from "effect/Schema";
import { AsyncResult, Atom } from "effect/reactivity";
import type { HostClient } from "../host/client.ts";
import { appAtomRegistry } from "../rpc/atomRegistry";
import { thisMachineEn } from "../i18n/machine.ts";
import { trimOldest } from "../lib/boundedMap.ts";
import { registerIdleReclaimer } from "../lib/idleMemoryReclaim.ts";

export type ToolOutputImageSource =
  | { readonly kind: "attachment"; readonly threadId: string; readonly attachmentId: string }
  | { readonly kind: "data-url"; readonly url: string };

const MAX_CACHED_TOOL_IMAGE_ITEMS = 256;
/** Inline images are held as data URLs; an item past this is read from the host again when its row is opened. */
export const MAX_CACHED_TOOL_IMAGE_CHARS = 16 * 1024 * 1024;
interface CachedToolImages {
  readonly revision: string | null;
  readonly sources: ReadonlyArray<ToolOutputImageSource | null>;
}
let toolImageSourcesByClient = new WeakMap<HostClient, Map<string, CachedToolImages>>();

registerIdleReclaimer(({ reason }) => {
  if (reason !== "memory-watchdog" && reason !== "window-hidden" && globalThis.document?.visibilityState !== "hidden") return;
  toolImageSourcesByClient = new WeakMap();
});

const inlineImageChars = ({ sources }: CachedToolImages): number =>
  sources.reduce((sum, source) => sum + (source?.kind === "data-url" ? source.url.length : 0), 0);

function toolImageCacheKey(threadId: string, itemId: string): string {
  return JSON.stringify([threadId, itemId]);
}

function getClientToolImageCache(client: HostClient): Map<string, CachedToolImages> {
  let cache = toolImageSourcesByClient.get(client);
  if (!cache) {
    cache = new Map();
    toolImageSourcesByClient.set(client, cache);
  }
  return cache;
}

function writeToolImageCache(
  client: HostClient,
  key: string,
  revision: string | null,
  sources: ReadonlyArray<ToolOutputImageSource | null>,
): void {
  const cache = getClientToolImageCache(client);
  cache.delete(key);
  cache.set(key, { revision, sources });
  trimOldest(cache, { max: MAX_CACHED_TOOL_IMAGE_ITEMS, maxWeight: MAX_CACHED_TOOL_IMAGE_CHARS, weigh: inlineImageChars });
}

function extractToolOutputImageSources(
  sourceThreadId: string,
  output: unknown,
): ReadonlyArray<ToolOutputImageSource | null> {
  return toolOutputImageBlocks(output).map((block): ToolOutputImageSource | null => {
    if (typeof block === "object" && block !== null && !Array.isArray(block)) {
      const attachmentId = (block as Record<string, unknown>)["attachmentId"];
      if (typeof attachmentId === "string" && attachmentId.trim().length > 0) {
        return { kind: "attachment", threadId: sourceThreadId, attachmentId: attachmentId.trim() };
      }
    }
    const image = readToolOutputImage(block);
    if (image?.data) {
      return { kind: "data-url", url: `data:${image.mimeType};base64,${image.data}` };
    }
    return null;
  });
}

export async function resolveToolOutputImageSource(
  client: HostClient,
  threadId: string,
  itemId: string,
  index: number,
  options?: { readonly forceRefresh?: boolean; readonly revision?: string | null },
): Promise<ToolOutputImageSource | null> {
  if (!Number.isInteger(index) || index < 0) return null;
  const requestedRevision = options?.revision ?? null;
  if (!options?.forceRefresh) {
    const direct = getClientToolImageCache(client).get(toolImageCacheKey(threadId, itemId));
    if (direct !== undefined && (requestedRevision === null || direct.revision === requestedRevision)) {
      return direct.sources[index] ?? null;
    }
  }
  try {
    await fetchTurnItemDetail(client, threadId, itemId);
  } catch {
    return null;
  }
  // The read wrote into the cache of now: a reclaim pass may have replaced it while the host answered.
  return getClientToolImageCache(client).get(toolImageCacheKey(threadId, itemId))?.sources[index] ?? null;
}

export const timelineHostAtom = Atom.make<HostClient | null>(null).pipe(Atom.keepAlive);
export const activeTimelineThreadAtom = Atom.make<{ readonly threadId: string | null; readonly cwd: string | null }>({
  threadId: null,
  cwd: null,
}).pipe(Atom.keepAlive);
export const historyAddressRevisionAtom = Atom.make(0).pipe(Atom.keepAlive);
const hostAtom = timelineHostAtom;
const installedHosts = new Map<HostClient, number>();
const installedThreadScopes: Array<{ readonly token: symbol; readonly threadId: string; readonly cwd: string | null }> = [];
const historyAddresses = new Map<HostClient, Map<symbol, { ownerThreadId: string; addresses: ReadonlyMap<string, HistoryAddress> }>>();

export function installTimelineThreadScope(threadId: string, cwd: string | null): () => void {
  const token = Symbol(threadId);
  installedThreadScopes.push({ token, threadId, cwd });
  appAtomRegistry.set(activeTimelineThreadAtom, { threadId, cwd });
  return () => {
    const idx = installedThreadScopes.findIndex((entry) => entry.token === token);
    if (idx >= 0) installedThreadScopes.splice(idx, 1);
    const tail = installedThreadScopes.at(-1);
    appAtomRegistry.set(activeTimelineThreadAtom, tail ? { threadId: tail.threadId, cwd: tail.cwd } : { threadId: null, cwd: null });
  };
}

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
export function turnItemDetailErrorText(reason: string | undefined, message?: string | undefined): string {
  const lower = (message ?? "").toLowerCase();
  if (reason === "output_empty") return OUTPUT_EMPTY;
  if (reason === "payload_too_large" || lower.includes("too large") || lower.includes("size limit")) {
    return OUTPUT_OMITTED_TOO_LARGE;
  }
  if (reason === "disk_pressure" || lower.includes("no space left") || lower.includes("enospc") || lower.includes("disk full") || lower.includes("disk_pressure")) {
    return OUTPUT_OMITTED_DISK_PRESSURE;
  }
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
      return `Not connected to ${thisMachineEn()}'s GOAT.`;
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
  const sourceThreadId = address?.sourceThreadId ?? threadId;
  const result = await client.command({ type: "get_turn_item", threadId: sourceThreadId, itemId, ...(runId !== null ? { runId } : {}) });
  if (!result.ok) throw new TurnItemDetailError(turnItemDetailErrorText(result.error?.reason, result.error?.message));
  const raw = (result.value as { turnItem?: Record<string, unknown> } | undefined)?.turnItem;
  if (raw === undefined || raw === null) return { item: null };
  const exit = decodeItem({ ...raw, ...(key !== itemId ? { id: key } : {}), nodeId: null });
  if (exit._tag !== "Success") throw new TurnItemDetailError("This item's detail could not be read.");
  if (exit.value.type === "dynamic_tool" && exit.value.outputOmitted !== true) {
    const sources = extractToolOutputImageSources(sourceThreadId, exit.value.output);
    const updatedAt = typeof raw["updatedAt"] === "string" ? raw["updatedAt"] : null;
    writeToolImageCache(client, toolImageCacheKey(sourceThreadId, key), updatedAt, sources);
    if (threadId !== sourceThreadId) {
      writeToolImageCache(client, toolImageCacheKey(threadId, key), updatedAt, sources);
    }
    if (itemId !== key) {
      writeToolImageCache(client, toolImageCacheKey(sourceThreadId, itemId), updatedAt, sources);
    }
  }
  return { item: exit.value };
}

type DetailResult = AsyncResult.AsyncResult<OrchestrationV2GetTurnItemResult, TurnItemDetailError>;

/** One fetch per key; the atom lives while a mounted inspector reads it. */
export const turnItemDetailFamily = Atom.family((key: string) => {
  const [threadId = "", itemId = ""] = JSON.parse(key) as [string, string, string];
  return Atom.make((get): DetailResult => {
    // Read imperatively, as seam state/terminal.ts does: the installed client lives in appAtomRegistry.
    const client = appAtomRegistry.get(hostAtom);
    if (client === null) return AsyncResult.failure(Cause.fail(new TurnItemDetailError(`Not connected to ${thisMachineEn()}'s GOAT.`)));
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
