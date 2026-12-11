// Helpers of the live shell (shellMethod.ts) kept apart so that file stays small: value equality for project rows,
// one per-flush index of remote machines' cards and inbox items, and the throttle of the persisted baseline.
import type { OrchestrationProjectShell } from "@goat2/contracts";
import { createPersistThrottle } from "@goat2/client";
import type { DecisionItem, ThreadCard } from "@goat2/contracts-rs";
import { DateTime } from "effect";

import { makeLauncherOwnerIndex, type LauncherOwnerIndex, type LocalLauncherIds } from "./launcherOwner.ts";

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
  /** Which machine holds a card's launcher (launcherOwner.ts), over the same cards. */
  readonly launchers: LauncherOwnerIndex;
}

const EMPTY_CARDS: ReadonlyMap<string, ThreadCard> = new Map();
const EMPTY_INBOX: ReadonlyArray<DecisionItem> = [];

export function makeRemoteMachineScope(
  byKey: ReadonlyMap<string, ThreadCard>,
  inbox: ReadonlyArray<DecisionItem>,
  local: LocalLauncherIds = {},
): RemoteMachineScope {
  let cardsByNode: Map<string, Map<string, ThreadCard>> | undefined;
  let inboxByNode: Map<string, Array<DecisionItem>> | undefined;
  return {
    launchers: makeLauncherOwnerIndex(byKey.values(), local),
    cards: (nodeId) => {
      if (cardsByNode === undefined) {
        cardsByNode = new Map();
        for (const candidate of byKey.values()) {
          if (!candidate.machine) continue;
          const { machine, ...local } = candidate;
          let scoped = cardsByNode.get(machine.nodeId);
          if (scoped === undefined) cardsByNode.set(machine.nodeId, (scoped = new Map()));
          scoped.set(candidate.id, local);
        }
      }
      return cardsByNode.get(nodeId) ?? EMPTY_CARDS;
    },
    inbox: (nodeId) => {
      if (inboxByNode === undefined) {
        inboxByNode = new Map();
        for (const item of inbox) {
          if (!item.machine) continue;
          const { machine, ...local } = item;
          let scoped = inboxByNode.get(machine.nodeId);
          if (scoped === undefined) inboxByNode.set(machine.nodeId, (scoped = []));
          scoped.push(local);
        }
      }
      return inboxByNode.get(nodeId) ?? EMPTY_INBOX;
    },
  };
}

/** How often the live shell writes its baseline (cursor + every card) for a cold start, at most. */
export const SHELL_BASELINE_PERSIST_EVERY_MS = 15_000;

// Flushes of every open persist throttle (live shells and threads), so a backgrounding app writes what is pending.
const livePersistenceThrottles = new Set<() => void>();

/** Writes every pending throttled shell/thread baseline now (mobile calls it when the app leaves the foreground). */
export function flushGoat2PendingPersistence(): void {
  for (const flush of livePersistenceThrottles) flush();
}

/**
 * Runs "write" at once when idle, then at most once per "everyMs" while requests keep coming (the last request
 * of a window runs when it ends). Encoding the baseline is O(cards); a fleet advances the cursor several times a
 * second. Timers only, so it follows the clock the shell's own batching uses.
 */
export function makePersistThrottle(write: () => void, everyMs: number) {
  const throttle = createPersistThrottle<ReturnType<typeof setTimeout>>(write, everyMs, {
    setTimeout: (callback, ms) => setTimeout(callback, ms),
    clearTimeout: (handle) => clearTimeout(handle),
  });
  // close() writes a pending request and resets the window; a later request (threads close on a cursor reset and
  // keep going) writes at once and registers again.
  const flush = () => throttle.close();
  livePersistenceThrottles.add(flush);
  return {
    request: () => {
      livePersistenceThrottles.add(flush);
      throttle.request();
    },
    flush,
    close: () => {
      livePersistenceThrottles.delete(flush);
      throttle.close();
    },
  };
}
