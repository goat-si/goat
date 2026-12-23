// Parity-Pair: crates/goat2-client-core/src/inbox_requests/fleet.rs
// Reference twin of the phones' rules, run by the shared vectors only: Web has one host, so it has one list. Move it out of
// testing/ when a TypeScript client pairs with several computers.
//
// The Inbox lists of every paired computer, kept apart, and the one list a person sees. The computer that asks lists the
// whole request, and a hub that follows it lists a summary with the same request id, so records are never keyed by request
// id alone.
import type { DecisionItem } from "@goat2/contracts-rs";
import { inboxRequestKind, isOwnerOnlyRequestId, type InboxRequestKind } from "../inboxRequests.ts";
import { decodeRemoteMachineThreadId } from "../threadIdentity.ts";
import type { InboxReadiness, InboxRequestFacts } from "./inboxRequestState.ts";

/** A computer this device is paired with. */
export interface InboxComputer {
  readonly environmentId: string;
  /** The id a hub uses for this computer. */
  readonly nodeId: string | null;
  readonly name: string | null;
  readonly isConnected: boolean;
}

export interface InboxMachineRef {
  readonly nodeId: string;
  readonly name: string;
}

/** One request, listed once however many computers know of it. */
export interface InboxRow {
  /** Names the request, whichever computer's record is shown. */
  readonly key: string;
  /** The computer whose record is shown, and the record's item id. */
  readonly environmentId: string;
  readonly itemId: string;
  /** The computer that asks: its environment id when this device is paired with it, else its node id. */
  readonly ownerId: string;
  readonly ownerName: string | null;
  /** The thread's id on the computer that asks. */
  readonly threadId: string;
  /** Null while only the thread names the request. */
  readonly requestId: string | null;
  readonly title: string;
  readonly createdAt: string;
  readonly readiness: InboxReadiness;
  /** Changes when a summary stands for the thread's next request. */
  readonly revision: string;
  readonly facts: InboxRequestFacts;
  /** Asked of the parent agent first, so it does not count as waiting for the person. */
  readonly routedToParent: boolean;
  /** The computer that takes the answer, and the `machine` the command names when that one is a hub. */
  readonly routeEnvironmentId: string;
  readonly routeMachine: InboxMachineRef | null;
  readonly isConnected: boolean;
}

/** What a card, a notification or a link knows about a request. */
export interface InboxRequestRef {
  readonly environmentId?: string | null;
  readonly threadId?: string | null;
  /** An item id. An id that names no item is read as a request id. */
  readonly itemId?: string | null;
  readonly requestId?: string | null;
}

export type InboxAnswerRefusal = "notFound" | "ambiguous" | "ownerOnly" | "needsLoading" | "requestChanged" | "unsupported";

export interface InboxAnswerTarget {
  readonly environmentId: string;
  readonly machine: InboxMachineRef | null;
  readonly threadId: string;
  readonly requestId: string;
  readonly key: string;
  readonly isConnected: boolean;
}

/** The last list of each computer, by environment id, and the paired computers. */
export interface InboxFleet {
  readonly computers: readonly InboxComputer[];
  readonly lists: ReadonlyMap<string, readonly DecisionItem[]>;
}

interface ListedRecord {
  readonly itemId: string;
  readonly threadId: string;
  readonly requestId: string | null;
  readonly title: string;
  readonly createdAt: string;
  readonly machine: DecisionItem["machine"];
  readonly readiness: InboxReadiness;
  readonly facts: InboxRequestFacts;
  readonly routedToParent: boolean;
}

interface View {
  readonly environmentId: string;
  readonly ownerId: string;
  readonly record: ListedRecord;
}

const trimmed = (text: string | null | undefined): string => text?.trim() ?? "";

/** An item without a request of its own is named by the item id. A durable decision's id holds its request id. */
function ownRequestId(requestId: string, itemId: string, threadId: string): string {
  if (requestId !== itemId || threadId === "") return requestId;
  for (const prefix of ["pending:" + threadId + ":", "decision:" + threadId + ":"]) {
    if (requestId.startsWith(prefix) && requestId.length > prefix.length) return requestId.slice(prefix.length);
  }
  return requestId;
}

function kindOf(item: DecisionItem): InboxRequestKind | null {
  if (item.kind != null) return inboxRequestKind(item.kind);
  if (item.source === "decision") return "decision";
  // A host that predates `kind` still sends what it asks.
  if (item.pending?.questions?.length) return "question";
  return item.pending?.approval ? "approval" : "unsupported";
}

/** Null for an item that is no open Inbox request: a closed one, a usage limit, or one without an id. */
function readItem(item: DecisionItem): ListedRecord | null {
  const itemId = trimmed(item.id);
  const kind = kindOf(item);
  if (itemId === "" || kind === null || (item.status ?? "open") !== "open") return null;
  const { pending, dock } = item;
  const threadId = trimmed(pending?.threadId ?? dock?.threadId ?? item.from?.threadId);
  const isSynthesized = !pending && !dock && (item.source !== "decision" || itemId.includes(":remote-"));
  const named = isSynthesized ? "" : trimmed(pending?.requestId ?? dock?.requestId) || (item.source === "decision" ? itemId : "");
  const requestId = named === "" ? null : ownRequestId(named, itemId, threadId);
  const approvalKind = trimmed(pending?.approval?.kind).toLowerCase();
  // The list never says which fields a secret request wants, so its thread is read first.
  const isWhole = requestId !== null && item.truncated !== true && kind !== "secret" && (kind !== "question" || (pending?.questions?.length ?? 0) > 0);
  const readiness: InboxReadiness =
    (requestId !== null && isOwnerOnlyRequestId(requestId)) || approvalKind === "codex-hooks" || approvalKind === "codex_hooks"
      ? "ownerOnly"
      : kind === "unsupported" || threadId === ""
        ? "unsupported"
        : isWhole
          ? "ready"
          : "needsLoading";
  return {
    itemId,
    threadId,
    requestId,
    title: trimmed(item.title),
    createdAt: trimmed(item.createdAt),
    machine: item.machine,
    readiness,
    facts: {
      kind,
      approvalDecisions: (pending?.approval?.options ?? []).map((option) => option.decision),
      hasOptions: (item.options?.length ?? 0) > 0,
      secretKind: null,
    },
    routedToParent: item.routedTo === "parent",
  };
}

const compare = (a: string, b: string): number => (a < b ? -1 : a > b ? 1 : 0);

const environmentOf = (fleet: InboxFleet, node: string): string =>
  fleet.computers
    .filter((computer) => computer.environmentId === node || computer.nodeId === node)
    .map((computer) => computer.environmentId)
    .sort(compare)[0] ?? node;

/** A computer that is not in the list counts as connected when its Inbox list came: it came over a connection. */
const isConnected = (fleet: InboxFleet, environmentId: string): boolean =>
  fleet.computers.find((computer) => computer.environmentId === environmentId)?.isConnected ?? fleet.lists.has(environmentId);

function viewsOf(fleet: InboxFleet, connected: boolean): readonly View[] {
  const views: View[] = [];
  for (const [environmentId, items] of fleet.lists) {
    if (isConnected(fleet, environmentId) !== connected) continue;
    for (const item of items) {
      const record = readItem(item);
      if (record === null) continue;
      const node = trimmed(record.machine?.nodeId);
      views.push({ environmentId, ownerId: node === "" ? environmentId : environmentOf(fleet, node), record });
    }
  }
  return views;
}

const isDirect = (view: View): boolean => view.ownerId === view.environmentId;
const isWhole = (view: View): boolean => view.record.readiness === "ready";

function keyOf({ ownerId, record }: View): string {
  return [ownerId, record.threadId, ...(record.requestId === null ? ["", record.itemId] : [record.requestId])].join("\u001f");
}

const isSameAsk = (a: View, b: View): boolean =>
  a.ownerId === b.ownerId && a.record.threadId === b.record.threadId && a.record.facts.kind === b.record.facts.kind;

/** The better record of one request first: a whole one, then the asking computer's own, then a fixed order. */
const rank = (a: View, b: View): number =>
  Number(isWhole(b)) - Number(isWhole(a)) ||
  Number(isDirect(b)) - Number(isDirect(a)) ||
  compare(a.environmentId, b.environmentId) ||
  compare(a.record.itemId, b.record.itemId);

/** A summary that another record already covers. The computer that asks speaks for its own threads, and of two hubs the one
 * that names the request wins. */
function isCovered(view: View, all: readonly View[]): boolean {
  if (isDirect(view) || isWhole(view)) return false;
  return all.some(
    (other) =>
      (isDirect(other) && other.ownerId === view.ownerId && other.record.threadId === view.record.threadId) ||
      (view.record.requestId === null && isSameAsk(view, other) && (other.record.requestId !== null || rank(other, view) < 0)),
  );
}

function rowOf(fleet: InboxFleet, view: View): InboxRow {
  const { record, ownerId } = view;
  const node = trimmed(record.machine?.nodeId);
  const machineName = trimmed(record.machine?.name) || null;
  const isDirectRoute = isDirect(view) || isConnected(fleet, ownerId);
  const routeEnvironmentId = isDirectRoute ? ownerId : view.environmentId;
  return {
    key: keyOf(view),
    environmentId: view.environmentId,
    itemId: record.itemId,
    ownerId,
    ownerName: fleet.computers.find((computer) => computer.environmentId === ownerId)?.name || machineName,
    threadId: record.threadId,
    requestId: record.requestId,
    title: record.title,
    createdAt: record.createdAt,
    readiness: record.readiness,
    revision: record.createdAt + "\u001f" + record.title,
    facts: record.facts,
    routedToParent: record.routedToParent,
    routeEnvironmentId,
    routeMachine: isDirectRoute || node === "" ? null : { nodeId: node, name: machineName ?? node },
    isConnected: isConnected(fleet, routeEnvironmentId),
  };
}

/** The open requests of all connected computers, each once, newest first. The order in which the lists came changes nothing. */
export function inboxFleetRows(fleet: InboxFleet): readonly InboxRow[] {
  const all = viewsOf(fleet, true);
  const best = new Map<string, View>();
  for (const view of all) {
    if (isCovered(view, all)) continue;
    const key = keyOf(view);
    const kept = best.get(key);
    if (kept === undefined || rank(view, kept) < 0) best.set(key, view);
  }
  return [...best.values()]
    .map((view) => rowOf(fleet, view))
    .sort((a, b) => compare(b.createdAt, a.createdAt) || compare(a.itemId, b.itemId) || compare(a.key, b.key));
}

/** False when an item id names another thread. A host writes `pending:<thread>:<request>` and `decision:<thread>:<request>`. */
function fitsItem(itemId: string, threadId: string): boolean {
  const prefix = ["pending:", "decision:"].find((start) => itemId.startsWith(start));
  return prefix === undefined || itemId.startsWith(prefix + threadId + ":");
}

function findIn(fleet: InboxFleet, all: readonly View[], wanted: InboxRequestRef): InboxRow | InboxAnswerRefusal {
  const remote = wanted.threadId ? decodeRemoteMachineThreadId(wanted.threadId) : null;
  const thread = remote?.threadId ?? wanted.threadId ?? "";
  const owner = remote === null ? null : environmentOf(fleet, remote.nodeId);
  const fitting = all.filter((view) => (thread === "" || view.record.threadId === thread) && (owner === null || view.ownerId === owner));
  const byRequest = (id: string) => fitting.filter((view) => view.record.requestId === id);
  const byItem = fitting.filter((view) => view.record.itemId === wanted.itemId);

  let found: readonly View[] = [];
  if (wanted.requestId) {
    found = byRequest(wanted.requestId).filter((view) => fitsItem(wanted.itemId ?? "", view.record.threadId));
    // The item of a summary without a request id: its thread named the request.
    if (found.length === 0) found = byItem.filter((view) => view.record.requestId === null);
  } else if (wanted.itemId) {
    found = byItem.length > 0 ? byItem : byRequest(wanted.itemId);
  }

  if (wanted.environmentId) {
    // An id is only unique on its own computer. A thread id is unique everywhere.
    const asked = environmentOf(fleet, wanted.environmentId);
    const near = new Set(found.filter((view) => view.environmentId === asked || view.ownerId === asked).map(keyOf));
    if (near.size > 0 || thread === "") found = found.filter((view) => near.has(keyOf(view)));
  }

  // A summary without a request id leads to the one request it can stand for.
  const keys = new Set(
    found.map((view) => {
      if (view.record.requestId !== null) return keyOf(view);
      const [only, ...others] = new Set(all.filter((other) => other.record.requestId !== null && isSameAsk(view, other)).map(keyOf));
      return only !== undefined && others.length === 0 ? only : keyOf(view);
    }),
  );
  const [key] = keys;
  if (key === undefined) return "notFound";
  if (keys.size > 1) return "ambiguous";
  const [shown] = all.filter((view) => keyOf(view) === key).sort(rank);
  return shown === undefined ? "notFound" : rowOf(fleet, shown);
}

/** The row that a card, a notification or a link means. A hub's summary leads to the record of the computer that asks. A
 * request that only a disconnected computer listed is found too. */
export function findInboxRow(fleet: InboxFleet, wanted: InboxRequestRef): InboxRow | InboxAnswerRefusal {
  const connected = findIn(fleet, viewsOf(fleet, true), wanted);
  const away = connected === "notFound" || !(wanted.environmentId || wanted.threadId) ? findIn(fleet, viewsOf(fleet, false), wanted) : null;
  const row = connected === "notFound" && away !== null ? away : connected;
  if (typeof row === "string") return row;
  // The id alone may also name a request of a computer that is away.
  if (away === "ambiguous") return away;
  if (away !== null && typeof away !== "string" && (away.ownerId !== row.ownerId || away.threadId !== row.threadId)) return "ambiguous";
  // The summary that named no request leads to another one by now.
  return wanted.requestId && row.requestId !== null && row.requestId !== wanted.requestId ? "requestChanged" : row;
}

/**
 * Where an answer to `wanted` goes. `loadedRequestId` is the request that was read from the thread and is on screen, or null
 * when the person answers from the list. An answer goes to that very request or nowhere.
 */
export function inboxAnswerTarget(fleet: InboxFleet, wanted: InboxRequestRef, loadedRequestId: string | null = null): InboxAnswerTarget | InboxAnswerRefusal {
  if ([loadedRequestId, wanted.requestId, wanted.itemId].some((id) => id && isOwnerOnlyRequestId(id))) return "ownerOnly";
  const row = findInboxRow(fleet, wanted);
  if (typeof row === "string") return row;
  if (loadedRequestId && wanted.requestId && loadedRequestId !== wanted.requestId) return "requestChanged";
  if (row.readiness === "ownerOnly" || row.readiness === "unsupported") return row.readiness;
  if (row.readiness === "needsLoading" && !loadedRequestId) return "needsLoading";
  // The item id of a summary stays the same for the thread's next request, so it never says which one was on screen.
  if (!loadedRequestId && !wanted.requestId && wanted.itemId !== row.itemId && wanted.itemId !== row.requestId) return "needsLoading";
  if (row.requestId !== null && loadedRequestId && row.requestId !== loadedRequestId) return "requestChanged";
  const requestId = row.requestId ?? loadedRequestId;
  if (!requestId) return "needsLoading";
  return {
    environmentId: row.routeEnvironmentId,
    machine: row.routeMachine,
    threadId: row.threadId,
    requestId,
    key: row.key,
    isConnected: row.isConnected,
  };
}
