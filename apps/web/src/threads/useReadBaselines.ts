// Read baselines for thread read state (readState.ts), kept by the always-mounted workspace so they hold whatever mode the
// person is in: a card flagged unread shows the host keeps read state (its card.unread then decides). Until then, the
// fallback's baseline per thread: threads present at this client's first full card sync keep the answer they had then
// (history is not news); a thread that first appears later starts from no answer, so the answer it arrives with is
// unread, even if it arrived while the person was in bot home or settings.
import { useEffect, useSyncExternalStore } from "react";
import type { HostClient } from "../host/client.ts";
import { useClient } from "../host/HostProvider.tsx";
import { cardsSubscribeOf } from "../lib/cardsSubscribe.ts";
import { useWindowListener } from "../hooks/useGlobalListener.ts";
import { changedCardKeys } from "../host/cardRevisions.ts";
import type { UiState, UiStore } from "../ui-state/uiState.ts";
import { excerptKey, MAX_READ_POSITIONS, prunedReadState, type ReadPosition } from "./readState.ts";
import { cardsSettled, type HostState } from "../host/store.ts";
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
  markThreadsUnread([threadId]);
}

/** Marks threads unread on this client with one write. */
export function markThreadsUnread(threadIds: Iterable<string>): void {
  const current = ensureManualUnreadSnapshot();
  const next = new Set(current);
  for (const id of threadIds) next.add(id);
  if (next.size !== current.size) commitManualUnread(next);
}

/** Clears a manual unread mark (called when opening the thread). */
export function clearThreadManualUnread(threadId: string): void {
  clearThreadsManualUnread([threadId]);
}

/** Clears the manual unread marks of threads with one write (Mark all read). */
export function clearThreadsManualUnread(threadIds: Iterable<string>): void {
  const current = ensureManualUnreadSnapshot();
  if (current.size === 0) return;
  const next = new Set(current);
  for (const id of threadIds) next.delete(id);
  if (next.size !== current.size) commitManualUnread(next);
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

type Cards = HostState["cards"];

function baselinePatch(ui: UiState, cards: Cards, settled: boolean, changed: readonly string[] | null): Partial<UiState> | undefined {
  if (ui.hostReadState) return;
  const firstSync = !ui.readBaselineDone;
  const keys = (!firstSync && changed) || Object.keys(cards);
  if (keys.some((key) => cards[key]?.unread === true)) {
    return { hostReadState: true };
  }
  if (firstSync && !settled) return;
  const additions = new Map<string, string>();
  for (const key of keys) {
    const card = cards[key];
    if (card && card.kind !== "bot" && ui.firstSeenAnswers?.[key] === undefined && ui.readPositions?.[key] === undefined) {
      additions.set(key, firstSync ? excerptKey(card.latestAnswerExcerpt) : "");
    }
  }
  if (additions.size === 0 && !firstSync) return;
  let baselines = Object.fromEntries(additions);
  if (!firstSync && changed && additions.size > 1) {
    // Newly arrived threads all start at the empty baseline. Keep the full rebuild's key order.
    baselines = Object.fromEntries(Object.keys(cards).filter((key) => additions.has(key)).map((key) => [key, ""]));
  }
  return { readBaselineDone: true, firstSeenAnswers: { ...ui.firstSeenAnswers, ...baselines } };
}

const PRUNE_CONFIRMED_DEBOUNCE_MS = 500;

/** Whether no host confirmed this read yet. A thread whose machine is away has no card, and its read was never sent. */
const isReadPending = (cards: Cards, id: string, pos: ReadPosition): boolean => {
  const card = cards[id];
  return card === undefined ? threadKeyParts(id) !== null : card.unread === true && card.appliedSeq <= pos.seq;
};

function readPruneOptions(ui: UiState, cards: Cards) {
  if (!ui.hostReadState) return undefined;
  return {
    hostReadState: true,
    isConfirmedByHost: (id: string, pos: ReadPosition): boolean => {
      const card = cards[id];
      return card !== undefined && (card.unread !== true || card.appliedSeq > pos.seq);
    },
    isPendingLiveRead: (id: string, pos: ReadPosition): boolean => isReadPending(cards, id, pos),
    maxReadPositions: MAX_READ_POSITIONS,
  };
}

function pruneBaselines(ui: UiState, setUi: UiStore["set"], cards: Cards, partial = false, includeConfirmed = true) {
  let present: Set<string> | undefined;
  const known = partial
    ? () => true
    : (id: string) => {
        if (cards[id] !== undefined) return true;
        const parts = threadKeyParts(id);
        if (parts === null) return false;
        if (!present) {
          present = new Set<string>();
          for (const card of Object.values(cards)) if (card.machine) present.add(card.machine.nodeId);
        }
        return !present.has(parts.nodeId);
      };
  if (!partial) pruneManualUnreadThreads(known);
  const opts = includeConfirmed ? readPruneOptions(ui, cards) : undefined;
  if (prunedReadState(ui, known, opts)) {
    setUi((st) => prunedReadState(st, known, includeConfirmed ? readPruneOptions(st, cards) : undefined) ?? {});
  }
}

export function useReadBaselines(ui: UiState, setUi: UiStore["set"]): void {
  const client = useClient();
  useEffect(() => {
    let previous: { cards: Cards; caughtUp: boolean; fromCache: boolean; manual: ReadonlySet<string> } | undefined;
    let pruneTimer: ReturnType<typeof setTimeout> | null = null;
    const clearPruneTimer = () => {
      if (pruneTimer !== null) {
        clearTimeout(pruneTimer);
        pruneTimer = null;
      }
    };
    const schedulePrune = (partial: boolean) => {
      if (pruneTimer !== null) return;
      pruneTimer = setTimeout(() => {
        pruneTimer = null;
        const snap = client.getSnapshot();
        if (!cardsSettled(snap.state) || snap.fromCache) return;
        pruneBaselines(ui, setUi, snap.state.cards, partial, true);
      }, PRUNE_CONFIRMED_DEBOUNCE_MS);
    };
    const hasPrunableReadPositions = (cards: Cards): boolean => {
      if (!ui.hostReadState || !ui.readPositions) return false;
      const entries = Object.entries(ui.readPositions);
      if (entries.length === 0) return false;
      let nonPending = 0;
      for (const [id, pos] of entries) {
        const card = cards[id];
        if (card !== undefined && (card.unread !== true || card.appliedSeq > pos.seq)) return true;
        if (!isReadPending(cards, id, pos)) nonPending += 1;
      }
      return nonPending > MAX_READ_POSITIONS;
    };
    const check = () => {
      const { state, fromCache } = client.getSnapshot();
      const cards = state.cards;
      const caughtUp = cardsSettled(state);
      const last = previous;
      const sameSync = last && caughtUp === last.caughtUp && fromCache === last.fromCache;
      if (sameSync && cards === last.cards) return;
      const manual = getManualUnreadThreadIds();
      const changed = sameSync ? changedCardKeys(last.cards, cards) : null;
      previous = { cards, caughtUp, fromCache, manual };
      const settled = caughtUp && !fromCache;
      // Paged hosts serve authoritative read state. Loading a history page
      // must not make every old answer appear newly arrived.
      const patch = client.projectPages?.supported && !ui.hostReadState
        ? { hostReadState: true }
        : baselinePatch(ui, cards, settled, changed);
      if (patch) {
        // The UI store updates synchronously. A second card publication may precede React's next commit.
        setUi((current) => {
          if (current.hostReadState === ui.hostReadState && current.readBaselineDone === ui.readBaselineDone &&
              current.firstSeenAnswers === ui.firstSeenAnswers && current.readPositions === ui.readPositions) return patch;
          return baselinePatch(current, cards, settled, null) ?? {};
        });
      }
      if (!caughtUp || fromCache) return;
      if (client.projectPages?.partial) {
        if (!sameSync || last?.manual !== manual) {
          const missing = [...manual].filter(key => !cards[key]);
          if (missing.length) void client.lookupProjectCards(missing);
        }
        if (hasPrunableReadPositions(cards)) {
          if (sameSync) schedulePrune(true);
          else { clearPruneTimer(); pruneBaselines(ui, setUi, cards, true, true); }
        }
        return;
      }
      if (changed && last?.manual === manual && changed.every((key) =>
        last.cards[key]?.machine?.nodeId === cards[key]?.machine?.nodeId)) {
        // Coalesce confirmed-read pruning during incremental card bursts instead of firing setUi per batch.
        if (hasPrunableReadPositions(cards)) schedulePrune(false);
        return;
      }
      if (sameSync) {
        // Structural card change within the same sync: drop unknown ids now, coalesce confirmed-read pruning.
        pruneBaselines(ui, setUi, cards, false, false);
        if (hasPrunableReadPositions(cards)) schedulePrune(false);
      } else {
        clearPruneTimer();
        pruneBaselines(ui, setUi, cards, false, true);
      }
    };
    const stop = cardsSubscribeOf(client)(check);
    check();
    return () => {
      clearPruneTimer();
      stop();
    };
  }, [client, ui.hostReadState, ui.firstSeenAnswers, ui.readPositions, ui.readBaselineDone, ui.readMarks, setUi]);
}

/** The browser is handling an input of the person right now (a click that opened the conversation, say). A window that
 * marks its open conversation read without one moves the unread dot and leaves the phone's alert alone. */
export function readByPerson(client: HostClient, key: string): boolean {
  if (navigator.userActivation?.isActive) return true;
  attended?.forgetAttended(client, key);
  return false;
}

let attended: typeof import("./attendedReadWatch.ts") | undefined;

/** The code for it loads with the first input. */
function personInput(client: HostClient, key: string | null | undefined, event: Event): void {
  if (!key || !event.isTrusted || !document.hasFocus() || !client.readAttended()) return;
  // Taken now: what arrives while the code loads was not there to see.
  const seq = client.getSnapshot().state.cards[key]?.appliedSeq;
  if (seq === undefined) return;
  if (attended) attended.attendedInput(client, key, seq);
  else void import("./attendedReadWatch.ts").then((m) => (attended = m).attendedInput(client, key, seq));
}

/** Reads the open conversation once the person is really there: the first real input clears the phone. */
export function useAttendedRead(key: string | null | undefined): void {
  const client = useClient();
  const heard = (event: Event) => personInput(client, key, event);
  useWindowListener("pointerdown", heard, { capture: true });
  useWindowListener("keydown", heard, { capture: true });
  useWindowListener("wheel", heard, { capture: true });
}
