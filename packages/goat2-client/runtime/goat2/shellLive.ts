// Helpers of the live shell (shellMethod.ts) kept apart so that file stays small: value equality for project rows and
// one per-flush index of remote machines' cards and inbox items.
import type { OrchestrationProjectShell } from "@goat2/contracts";
import { makeLauncherOwnerIndex, type LauncherOwnerIndex, type LocalLauncherIds } from "@goat2/client/card-sync";
import type { DecisionItem, ThreadCard } from "@goat2/contracts-rs";
import { DateTime } from "effect";

// The throttle of the persisted baseline needs timers, which this zone does not have.
export { flushGoat2PendingPersistence, makePersistThrottle, SHELL_BASELINE_PERSIST_EVERY_MS } from "@goat2/client/shell-persist-throttle";

export function valuesEqual(a: unknown, b: unknown): boolean {
  if (Object.is(a, b)) return true;
  if (a === null || b === null || typeof a !== "object" || typeof b !== "object") return false;
  if (DateTime.isDateTime(a) && DateTime.isDateTime(b)) {
    return DateTime.toEpochMillis(a) === DateTime.toEpochMillis(b);
  }
  if (Array.isArray(a) || Array.isArray(b)) {
    if (!Array.isArray(a) || !Array.isArray(b) || a.length !== b.length) return false;
    for (let i = 0; i < a.length; i++) {
      if (!valuesEqual(a[i], b[i])) return false;
    }
    return true;
  }
  const left = a as Record<string, unknown>;
  const right = b as Record<string, unknown>;
  const leftKeys = Object.keys(left);
  const rightKeys = Object.keys(right);
  if (leftKeys.length !== rightKeys.length) return false;
  for (const key of leftKeys) {
    if (!Object.prototype.hasOwnProperty.call(right, key)) return false;
    if (!valuesEqual(left[key], right[key])) return false;
  }
  return true;
}

export function projectShellEquals(
  a: OrchestrationProjectShell | undefined,
  b: OrchestrationProjectShell | undefined,
): boolean {
  if (a === b) return true;
  if (a === undefined || b === undefined) return false;
  return (
    a.id === b.id &&
    a.title === b.title &&
    a.hasCustomTitle === b.hasCustomTitle &&
    a.workspaceRoot === b.workspaceRoot &&
    a.defaultThreadEnvMode === b.defaultThreadEnvMode &&
    a.autoPull === b.autoPull &&
    a.faviconPath === b.faviconPath &&
    valuesEqual(a.createdAt, b.createdAt) &&
    valuesEqual(a.updatedAt, b.updatedAt) &&
    valuesEqual(a.pinnedAt, b.pinnedAt) &&
    valuesEqual(a.archivedAt, b.archivedAt) &&
    valuesEqual(a.defaultModelSelection, b.defaultModelSelection) &&
    valuesEqual(a.repositoryIdentity, b.repositoryIdentity) &&
    valuesEqual(a.projectIcon, b.projectIcon) &&
    valuesEqual(a.scripts, b.scripts)
  );
}

export const isPromiseLike = <T>(value: unknown): value is PromiseLike<T> =>
  value !== null &&
  (typeof value === "object" || typeof value === "function") &&
  "then" in value &&
  typeof (value as { then?: unknown }).then === "function";

/**
 * A remote machine's cards (without "machine", keyed by thread id) and inbox items, built once per flush on first
 * use. Projecting a remote card used to walk every card and every inbox item of every machine, so a flush of k
 * remote cards cost k x all cards (PERF fleet: O(machines^2) per second as the fleet grows).
 */
export interface RemoteMachineScope {
  readonly cards: (nodeId: string) => ReadonlyMap<string, ThreadCard>;
  readonly inbox: (nodeId: string) => ReadonlyArray<DecisionItem>;
  readonly inboxByThreadId?: (nodeId: string) => ReadonlyMap<string, DecisionItem>;
  /** Which machine holds a card's launcher (launcherOwner.ts), over the same cards. */
  readonly launchers: LauncherOwnerIndex;
}

const EMPTY_CARDS: ReadonlyMap<string, ThreadCard> = new Map();
const EMPTY_INBOX: ReadonlyArray<DecisionItem> = [];
const EMPTY_INBOX_BY_THREAD_ID: ReadonlyMap<string, DecisionItem> = new Map();

export function makeRemoteMachineScope(
  byKey: ReadonlyMap<string, ThreadCard>,
  inbox: ReadonlyArray<DecisionItem>,
  local: LocalLauncherIds = {},
  /** An index already kept current over `byKey` (the live shell's): reused, where a new one walks every card. */
  launchers: LauncherOwnerIndex = makeLauncherOwnerIndex(byKey.values(), local),
  /** Optional incremental per-node remote card index maintained by `subscribeGoat2Shell`. */
  preindexedCardsByNode?: ReadonlyMap<string, ReadonlyMap<string, ThreadCard>>,
  /** Optional pre-indexed per-node remote inbox items maintained by `subscribeGoat2Shell`. */
  preindexedInboxByNode?: ReadonlyMap<string, ReadonlyArray<DecisionItem>>,
  /** Optional pre-indexed per-node open inbox map keyed by threadId. */
  preindexedInboxByThreadIdByNode?: ReadonlyMap<string, ReadonlyMap<string, DecisionItem>>,
): RemoteMachineScope {
  let cardsByNode: ReadonlyMap<string, ReadonlyMap<string, ThreadCard>> | undefined = preindexedCardsByNode;
  let inboxByNode: ReadonlyMap<string, ReadonlyArray<DecisionItem>> | undefined = preindexedInboxByNode;
  let inboxByThreadIdByNode: ReadonlyMap<string, ReadonlyMap<string, DecisionItem>> | undefined =
    preindexedInboxByThreadIdByNode;
  const ensureInboxIndexes = () => {
    if (inboxByNode !== undefined && inboxByThreadIdByNode !== undefined) return;
    const nextByNode = new Map<string, Array<DecisionItem>>();
    const nextByThread = new Map<string, Map<string, DecisionItem>>();
    for (const item of inbox) {
      if (!item.machine) continue;
      const { machine, ...local } = item;
      let scoped = nextByNode.get(machine.nodeId);
      if (scoped === undefined) nextByNode.set(machine.nodeId, (scoped = []));
      scoped.push(local);
      if (local.status === "open" && local.dock?.threadId && local.dock?.requestId) {
        let byThread = nextByThread.get(machine.nodeId);
        if (byThread === undefined) nextByThread.set(machine.nodeId, (byThread = new Map()));
        if (!byThread.has(local.dock.threadId)) byThread.set(local.dock.threadId, local);
      }
    }
    inboxByNode = nextByNode;
    inboxByThreadIdByNode = nextByThread;
  };
  return {
    launchers,
    cards: (nodeId) => {
      if (cardsByNode === undefined) {
        const nextByNode = new Map<string, Map<string, ThreadCard>>();
        for (const candidate of byKey.values()) {
          if (!candidate.machine) continue;
          const { machine, ...local } = candidate;
          let scoped = nextByNode.get(machine.nodeId);
          if (scoped === undefined) nextByNode.set(machine.nodeId, (scoped = new Map()));
          scoped.set(candidate.id, local);
        }
        cardsByNode = nextByNode;
      }
      return cardsByNode.get(nodeId) ?? EMPTY_CARDS;
    },
    inbox: (nodeId) => {
      ensureInboxIndexes();
      return inboxByNode?.get(nodeId) ?? EMPTY_INBOX;
    },
    inboxByThreadId: (nodeId) => {
      ensureInboxIndexes();
      return inboxByThreadIdByNode?.get(nodeId) ?? EMPTY_INBOX_BY_THREAD_ID;
    },
  };
}
