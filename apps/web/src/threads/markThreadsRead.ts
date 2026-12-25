// Marks threads read as one update (Mark all read, Clear read, opening and leaving a thread). Every thread's position is
// taken from one card snapshot and shown with one UI store update: that update writes the whole UI state to localStorage
// and makes the sidebar run its full list pass, so one update per thread froze the tab at 1,500 unread threads and more.
// The host's answers are settled together too: one more update, and only when an answer changes something.
import { attendRemoteReads } from "./remoteReadSync.ts";
import { sendReadMarks, type ReadMarkError } from "@goat2/client/read-marks";
import type { HostClient } from "../host/client.ts";
import { threadKeyParts } from "../host/threadIdentity.ts";
import type { UiState, UiStore } from "../ui-state/uiState.ts";
import { excerptKey, type ReadPosition, type ReadVisits } from "./readState.ts";
import { clearThreadsManualUnread, getManualUnreadThreadIds, isThreadManuallyUnread, markThreadsUnread } from "./useReadBaselines.ts";

/** Refusal reasons meaning the host does not serve mark_read at all (lane C: unavailable/not_available; the demo host). */
const HOST_WITHOUT_READ_STATE = new Set(["not_available", "fake_host_unsupported"]);

/** How long one read may take, and what each further read of a batch adds: the host takes them one after another. */
const READ_TIMEOUT_MS = 15_000;
const READ_TIMEOUT_PER_READ_MS = 20;

export interface ThreadReadPort {
  readonly client: Pick<HostClient, "command" | "getSnapshot" | "markReadMany" | "readAttended">;
  readonly visits: ReadVisits<ReadPosition>;
  /** The positions shown now: what a thread's first read goes back to when the host refuses it. */
  readonly readPositions: UiState["readPositions"];
  readonly setUi: UiStore["set"];
}

/** Only the host saying it does not serve read state lets the local position stand; offline (the client's not_connected)
 * and any other failure is a failed read. */
const isConfirmed = (error: ReadMarkError | null | undefined) =>
  error === null || (error?.code === "unavailable" && HOST_WITHOUT_READ_STATE.has(error.reason));

/** The first-seen answers without `ids`; an empty patch when none of them has one. */
function withoutFirstSeen(state: UiState, ids: Iterable<string>): Partial<UiState> {
  const spent = [...ids].filter((id) => state.firstSeenAnswers?.[id] !== undefined);
  if (spent.length === 0) return {};
  const firstSeenAnswers = { ...state.firstSeenAnswers };
  for (const id of spent) delete firstSeenAnswers[id];
  return { firstSeenAnswers };
}

/** The read positions with `next` applied (undefined removes one); an empty patch when they already are. */
function withPositions(state: UiState, next: ReadonlyMap<string, ReadPosition | undefined>): Partial<UiState> {
  const changed = [...next].filter(([id, position]) => {
    const now = state.readPositions?.[id];
    return now?.seq !== position?.seq || now?.excerpt !== position?.excerpt;
  });
  if (changed.length === 0) return {};
  const readPositions = { ...state.readPositions };
  for (const [id, position] of changed) {
    if (position === undefined) delete readPositions[id]; else readPositions[id] = position;
  }
  return { readPositions };
}

/**
 * Marks the threads with these store keys read and returns the keys that could not be marked. A thread of this machine is
 * marked once the host takes it (in one mark_read_many where the host has that, else its own mark_read); a refused one goes back to its last confirmed position (ReadVisits). A thread
 * of another machine reads as read here at once, and useRemoteReadSync sends it to the machine that owns it.
 * attended: a person did it; else the read leaves their phone alone.
 */
export async function markThreadsRead({ client, visits, readPositions, setUi }: ThreadReadPort, keys: readonly string[], attended = true): Promise<ReadonlySet<string>> {
  const ids = new Set(keys);
  const manuallyUnread = getManualUnreadThreadIds();
  clearThreadsManualUnread(ids);
  const { cards } = client.getSnapshot().state;
  const failed = new Set<string>();
  const shown = new Map<string, ReadPosition>();
  const remote: string[] = [];
  const local: Array<{ readonly id: string; readonly visit: number; readonly position: ReadPosition }> = [];
  for (const id of ids) {
    const card = cards[id];
    if (!card) {
      // A local id is nothing to mark; a remote key whose card is gone (machine offline) is not a confirmed read.
      if (threadKeyParts(id) !== null) failed.add(id);
      continue;
    }
    const position: ReadPosition = { seq: card.appliedSeq, excerpt: excerptKey(card.latestAnswerExcerpt) };
    shown.set(id, position);
    if (card.machine) remote.push(id);
    else local.push({ id, position, visit: visits.begin(id, readPositions?.[id]) });
  }
  if (shown.size === 0) return failed;
  attendRemoteReads(remote, attended);
  // First-seen answers only count while the host keeps no read state (isThreadUnread): with it they go now, without it
  // a refused read may still need its one.
  setUi((state) => ({ ...withPositions(state, shown), ...withoutFirstSeen(state, state.hostReadState ? shown.keys() : remote) }));
  if (local.length === 0) return failed;

  // All sent now, each with the position shown for it, so a message that arrives meanwhile stays unread. A read held back
  // here would be lost when the page closes: this device would keep showing it read, and nothing sends it again.
  const timeoutMs = READ_TIMEOUT_MS + READ_TIMEOUT_PER_READ_MS * (local.length - 1);
  const marks = local.map(({ id, position }) => ({ threadId: id, seq: position.seq }));
  const errors = await sendReadMarks(client, marks, { batch: client.markReadMany(), timeoutMs, unattended: !attended && client.readAttended() });
  const settled = new Map<string, ReadPosition | undefined>();
  const confirmed: string[] = [];
  const unreadAgain: string[] = [];
  errors.forEach((error, index) => {
    const read = local[index];
    if (!read) return;
    const { id, visit, position } = read;
    const taken = isConfirmed(error);
    const next = visits.settle(id, visit, taken, position);
    // Marked unread by the person meanwhile: that stands, whatever the host answered.
    if (next.restore && !isThreadManuallyUnread(id)) settled.set(id, next.position);
    if (taken) { confirmed.push(id); return; }
    failed.add(id);
    // A newer read of the thread (it was opened meanwhile) has taken the mark over.
    if (manuallyUnread.has(id) && visits.isNewest(id, visit)) unreadAgain.push(id);
  });
  markThreadsUnread(unreadAgain);
  const served = errors.some((error) => error === null);
  setUi((state) => ({
    ...(served && !state.hostReadState ? { hostReadState: true } : {}),
    ...withPositions(state, settled),
    // A confirmed read keeps a position for this thread from now on (ReadVisits), so its first-seen answer is not needed.
    ...withoutFirstSeen(state, confirmed),
  }));
  return failed;
}
