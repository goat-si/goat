import { useSyncExternalStore } from "react";
import { nextMountedTerminals, reconcileLens, type LensTerminal, type MobileLens } from "@goat2/client";

/**
 * Per-thread lens state (Part 7 MUX-4): which side of the [chat | terminal] segment is shown, the active terminal, the
 * terminal views kept mounted, and when each terminal was last shown. It lives outside React so the header entry, the
 * segment and the lens host agree; the host clears a thread's entry when the thread screen goes away.
 */
export interface ThreadLensSnapshot {
  readonly lens: MobileLens;
  readonly activeTerminalId: string | null;
  readonly mounted: ReadonlyArray<string>;
  readonly lastActive: Readonly<Record<string, number>>;
}

export const EMPTY_THREAD_LENS: ThreadLensSnapshot = {
  lens: "chat",
  activeTerminalId: null,
  mounted: [],
  lastActive: {},
};

const states = new Map<string, ThreadLensSnapshot>();
const listeners = new Set<() => void>();

function publish(key: string, next: ThreadLensSnapshot) {
  if (states.get(key) === next) return;
  states.set(key, next);
  for (const listener of listeners) listener();
}

export function readThreadLens(key: string): ThreadLensSnapshot {
  return states.get(key) ?? EMPTY_THREAD_LENS;
}

export function subscribeThreadLens(listener: () => void): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

export function useThreadLens(key: string): ThreadLensSnapshot {
  return useSyncExternalStore(
    subscribeThreadLens,
    () => readThreadLens(key),
    () => EMPTY_THREAD_LENS,
  );
}

/** Shows a terminal: it becomes active and mounted; the views of other visited terminals stay mounted. */
export function showLensTerminal(
  key: string,
  terminalId: string,
  listedTerminalIds: ReadonlyArray<string>,
  now: number,
): void {
  const current = readThreadLens(key);
  // Mounted views the host has not listed yet (just opened here) stay; only reconcileThreadLens removes views.
  publish(key, {
    lens: "terminal",
    activeTerminalId: terminalId,
    mounted: nextMountedTerminals(current.mounted, terminalId, [...listedTerminalIds, ...current.mounted]),
    lastActive: { ...current.lastActive, [terminalId]: now },
  });
}

/** Shows the chat. Nothing is closed or unmounted: the terminal views stay, hidden. */
export function showLensChat(key: string): void {
  const current = readThreadLens(key);
  if (current.lens === "chat") return;
  publish(key, { ...current, lens: "chat" });
}

/**
 * The host's terminal list dropped `removedIds` (closed here or on another device): unmount them and move off a closed
 * active terminal. A terminal this phone just opened is not listed yet and is never in `removedIds`, so it stays.
 */
export function reconcileThreadLens(
  key: string,
  terminals: ReadonlyArray<LensTerminal>,
  removedIds: ReadonlyArray<string>,
): void {
  const current = readThreadLens(key);
  const removed = new Set(removedIds);
  const touched =
    (current.activeTerminalId !== null && removed.has(current.activeTerminalId)) ||
    current.mounted.some((id) => removed.has(id));
  if (!touched) return;
  const next =
    current.activeTerminalId !== null && removed.has(current.activeTerminalId)
      ? reconcileLens(current, terminals)
      : current;
  const mounted = current.mounted.filter((id) => !removed.has(id) && id !== next.activeTerminalId);
  publish(key, {
    ...current,
    lens: next.lens,
    activeTerminalId: next.activeTerminalId,
    mounted: next.activeTerminalId === null ? mounted : [...mounted, next.activeTerminalId],
  });
}

export function clearThreadLens(key: string): void {
  if (!states.has(key)) return;
  states.delete(key);
  for (const listener of listeners) listener();
}

export interface ListedTerminalsBaseline {
  readonly key: string;
  readonly ids: ReadonlyArray<string>;
}

/**
 * The terminals that left the host's list since the last list for the same thread. A list for another thread (the
 * screen moved to a different thread) only starts a new baseline: its ids are never "removed" from this one.
 */
export function terminalsRemovedSince(
  baseline: ListedTerminalsBaseline | null,
  key: string,
  ids: ReadonlyArray<string>,
): { readonly baseline: ListedTerminalsBaseline; readonly removed: ReadonlyArray<string> } {
  const next = { key, ids };
  if (baseline === null || baseline.key !== key) return { baseline: next, removed: [] };
  const listed = new Set(ids);
  return { baseline: next, removed: baseline.ids.filter((id) => !listed.has(id)) };
}

export function resetThreadLensStoreForTests(): void {
  states.clear();
}
