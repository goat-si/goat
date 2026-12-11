// MUX-2 (Part 7 P1-26): the terminals Space panes hold, shared by the pane (muxSeam.tsx) and the thread drawer
// (PersistentThreadTerminals.tsx), apart from both so neither imports the other.
import { useSyncExternalStore } from "react";

// Terminals a Space pane holds, by thread: the drawer neither draws nor adopts them (as with a right-panel tab), so one
// PTY never has two views resizing its grid. Counted, so a pane remounting in the same commit keeps its hold.
const held = new Map<string, Map<string, number>>();
const heldListeners = new Set<() => void>();
const heldKeys = new Map<string, string>();

function publishHeld(threadId: string) {
  heldKeys.set(threadId, [...(held.get(threadId)?.keys() ?? [])].sort().join("\0"));
  for (const listener of heldListeners) listener();
}

/** A Space pane holds this terminal until the returned release. */
export function holdMuxTerminal(threadId: string, terminalId: string): () => void {
  const byTerminal = held.get(threadId) ?? new Map<string, number>();
  held.set(threadId, byTerminal);
  byTerminal.set(terminalId, (byTerminal.get(terminalId) ?? 0) + 1);
  publishHeld(threadId);
  let released = false;
  return () => {
    if (released) return;
    released = true;
    const count = (byTerminal.get(terminalId) ?? 1) - 1;
    if (count > 0) byTerminal.set(terminalId, count);
    else byTerminal.delete(terminalId);
    if (byTerminal.size === 0) held.delete(threadId);
    publishHeld(threadId);
  };
}

/** The thread's terminal ids Space panes hold now (stable between changes). */
export function muxHeldTerminalIds(threadId: string): ReadonlyArray<string> {
  const key = heldKeys.get(threadId) ?? "";
  return key === "" ? [] : key.split("\0");
}

/** The drawer's view of muxHeldTerminalIds. */
export function useMuxHeldTerminalKey(threadId: string): string {
  return useSyncExternalStore(
    (listener) => { heldListeners.add(listener); return () => { heldListeners.delete(listener); }; },
    () => heldKeys.get(threadId) ?? "",
    () => "",
  );
}

// A pane's hold is a subscription (useSyncExternalStore), so it needs no effect hook: subscribing holds the terminal,
// unsubscribing releases it. Releasing only drops the hold: it never writes the drawer layout, whose newThreadTerminal
// opens the drawer (React's StrictMode subscribe / unsubscribe / subscribe once opened it and the drawer, finding no
// terminal of its own, launched a second PTY). One stable subscribe per terminal.
const holdSubscriptions = new Map<string, () => () => void>();

export function muxTerminalHoldSubscription(threadId: string, terminalId: string): () => () => void {
  const key = threadId + "\0" + terminalId;
  const existing = holdSubscriptions.get(key);
  if (existing) return existing;
  const subscribe = () => holdMuxTerminal(threadId, terminalId);
  holdSubscriptions.set(key, subscribe);
  return subscribe;
}

