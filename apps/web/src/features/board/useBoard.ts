// React access to a board store (Cycle 06): one useSyncExternalStore per board scope, so only the components showing
// that board re-render on its changes (no subscription to the whole card map or other boards).
import type { MachineRef } from "@goat2/contracts-rs";
import { useSyncExternalStore } from "react";
import { boardIdOf } from "./boardModel.ts";
import { boardStoreFor, type BoardSnapshot, type BoardStore } from "./boardState.ts";
import { isBoardSource } from "./boardSource.ts";

/** The store of a thread's own board on this host, or null when the client cannot serve boards. */
export function boardStoreOfThread(client: unknown, ownerThreadId: string, environmentId?: string | null, machine?: MachineRef | null): BoardStore | null {
  if (!isBoardSource(client)) return null;
  return boardStoreFor(client, { environmentId: environmentId ?? null, machine: machine ?? null, boardId: boardIdOf(ownerThreadId) });
}

const NOOP_SUBSCRIBE = () => () => {};
const nullSnapshot = () => null;

/** The live snapshot of a board; subscribing starts its watch, the last unsubscribe ends it after a grace. */
export function useBoard(store: BoardStore): BoardSnapshot;
export function useBoard(store: BoardStore | null): BoardSnapshot | null;
export function useBoard(store: BoardStore | null): BoardSnapshot | null {
  return useSyncExternalStore(store ? store.subscribe : NOOP_SUBSCRIBE, store ? store.getSnapshot : nullSnapshot, store ? store.getSnapshot : nullSnapshot);
}

/** One selected value of a board snapshot, compared with Object.is, so a component re-renders only when it changes. */
export function useBoardSelector<T>(store: BoardStore, select: (snapshot: BoardSnapshot) => T): T {
  return useSyncExternalStore(store.subscribe, () => select(store.getSnapshot()), () => select(store.getSnapshot()));
}

