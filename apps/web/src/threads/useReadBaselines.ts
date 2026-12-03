// Read baselines for thread read state (readState.ts), kept by the always-mounted workspace so they hold whatever mode the
// person is in: a card flagged unread shows the host keeps read state (its card.unread then decides). Until then, the
// fallback's baseline per thread: threads present at this client's first full card sync keep the answer they had then
// (history is not news); a thread that first appears later starts from no answer, so the answer it arrives with is
// unread, even if it arrived while the person was in bot home or settings.
import { useEffect, useSyncExternalStore } from "react";
import { useHostSelector } from "../host/HostProvider.tsx";
import type { UiState, UiStore } from "../ui-state/uiState.ts";
import { excerptKey, prunedReadState } from "./readState.ts";
import { cardsSettled } from "../host/store.ts";
import { threadKeyParts } from "../host/threadIdentity.ts";

const MANUAL_UNREAD_STORAGE_KEY = "goat2:manual-unread-threads";
const manualUnreadListeners = new Set<() => void>();
let manualUnreadSnapshot: ReadonlySet<string> | null = null;

function readManualUnreadFromStorage(): ReadonlySet<string> {
  try {
    const raw = globalThis.localStorage?.getItem(MANUAL_UNREAD_STORAGE_KEY);
    if (!raw) return new Set();
    const parsed: unknown = JSON.parse(raw);
    if (!Array.isArray(parsed)) return new Set();
    return new Set(parsed.filter((entry): entry is string => typeof entry === "string" && entry.length > 0));
  } catch {
    return new Set();
  }
}

function writeManualUnreadToStorage(next: ReadonlySet<string>): void {
  try {
    if (next.size === 0) globalThis.localStorage?.removeItem(MANUAL_UNREAD_STORAGE_KEY);
    else globalThis.localStorage?.setItem(MANUAL_UNREAD_STORAGE_KEY, JSON.stringify([...next]));
  } catch {
    // Ignore storage write errors (e.g. private browsing or restricted storage).
  }
}

function ensureManualUnreadSnapshot(): ReadonlySet<string> {
  if (manualUnreadSnapshot === null) {
    manualUnreadSnapshot = readManualUnreadFromStorage();
  }
  return manualUnreadSnapshot;
}

function commitManualUnread(next: ReadonlySet<string>): void {
  manualUnreadSnapshot = next;
  writeManualUnreadToStorage(next);
  for (const listener of manualUnreadListeners) listener();
}

function subscribeManualUnread(listener: () => void): () => void {
  manualUnreadListeners.add(listener);
  return () => {
    manualUnreadListeners.delete(listener);
  };
}

/** Snapshot of threads explicitly marked unread on this client. */
export function getManualUnreadThreadIds(): ReadonlySet<string> {
  return ensureManualUnreadSnapshot();
}

/** Whether a thread is currently flagged manually unread on this client. */
export function isThreadManuallyUnread(threadId: string): boolean {
  return ensureManualUnreadSnapshot().has(threadId);
}

/** Marks a thread unread on this client and persists across reloads until opened or marked read. */
export function markThreadUnread(threadId: string): void {
  const current = ensureManualUnreadSnapshot();
  if (current.has(threadId)) return;
  const next = new Set(current);
  next.add(threadId);
  commitManualUnread(next);
}

/** Clears a manual unread mark (called when opening the thread or running Mark all read). */
export function clearThreadManualUnread(threadId: string): void {
  const current = ensureManualUnreadSnapshot();
  if (!current.has(threadId)) return;
  const next = new Set(current);
  next.delete(threadId);
  commitManualUnread(next);
}

/** Drops manual unread marks for threads the host no longer sends after a full card sync. */
export function pruneManualUnreadThreads(known: (id: string) => boolean): void {
  const current = ensureManualUnreadSnapshot();
  if (current.size === 0) return;
  let changed = false;
  const next = new Set<string>();
  for (const id of current) {
    if (known(id)) next.add(id);
    else changed = true;
  }
  if (changed) commitManualUnread(next);
}

/** Subscribes a React view to the client's manually marked unread thread IDs. */
export function useManualUnreadThreads(): ReadonlySet<string> {
  return useSyncExternalStore(subscribeManualUnread, getManualUnreadThreadIds, getManualUnreadThreadIds);
}

/** Tests only: clears in-memory and persisted manual unread state. */
export function resetManualUnreadForTests(): void {
  commitManualUnread(new Set());
}

export function useReadBaselines(ui: UiState, setUi: UiStore["set"]): void {
  // Settled, not just caught up: while a machine's cards are sent again after its reset (R-D) they are briefly missing,
  // and their read state must not be pruned.
  const snap = useHostSelector((s) => ({ cards: s.state.cards, cardsCaughtUp: cardsSettled(s.state), fromCache: s.fromCache }));
  useEffect(() => {
    // Keyed by the store key (threadKey): the prune below checks snap.cards[key], so a bare remote id here would be
    // added and pruned on every pass (an update loop that white-screened the app once a remote card was linked).
    const entries = Object.entries(snap.cards);
    const cards = entries.map(([, c]) => c);
    if (!ui.hostReadState && cards.some((c) => c.unread === true)) { setUi({ hostReadState: true }); return; }
    if (ui.hostReadState) return;
    const firstSync = !ui.readBaselineDone;
    if (firstSync && !(snap.cardsCaughtUp && !snap.fromCache)) return;
    const seen = ui.firstSeenAnswers ?? {};
    const fresh = entries.filter(([key, c]) => c.kind !== "bot" && seen[key] === undefined && ui.readPositions?.[key] === undefined);
    if (fresh.length === 0 && !firstSync) return;
    setUi((st) => ({
      readBaselineDone: true,
      firstSeenAnswers: { ...st.firstSeenAnswers, ...Object.fromEntries(fresh.map(([key, c]) => [key, firstSync ? excerptKey(c.latestAnswerExcerpt) : ""])) },
    }));
  }, [snap.cards, snap.cardsCaughtUp, snap.fromCache, ui.hostReadState, ui.firstSeenAnswers, ui.readPositions, ui.readBaselineDone, setUi]);
  // After a full card sync, read state of threads the host no longer sends is dropped (and the old readMarks map, which
  // nothing reads), so ui-state does not grow with every thread ever seen.
  useEffect(() => {
    if (!snap.cardsCaughtUp || snap.fromCache) return;
    // A remote machine with no cards right now (offline, left) keeps its read state, which lives only on this client.
    const present = new Set<string>();
    for (const card of Object.values(snap.cards)) if (card.machine) present.add(card.machine.nodeId);
    const known = (id: string) => {
      if (snap.cards[id] !== undefined) return true;
      const parts = threadKeyParts(id);
      return parts !== null && !present.has(parts.nodeId);
    };
    pruneManualUnreadThreads(known);
    if (prunedReadState(ui, known) === null) return;
    setUi((st) => prunedReadState(st, known) ?? {});
  }, [snap.cards, snap.cardsCaughtUp, snap.fromCache, ui.readPositions, ui.firstSeenAnswers, ui.readMarks, setUi]);
}
