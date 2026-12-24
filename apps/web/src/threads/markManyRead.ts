// Mark all as read: the same reads as ThreadMode's markRead, sent as one batch and written to ui-state in two steps.
import type { ReadMarkError } from "@goat2/client/read-marks";
import type { ThreadCard } from "../host/wire.ts";
import { threadKeyParts } from "../host/threadIdentity.ts";
import type { UiState } from "../ui-state/uiState.ts";
import { excerptKey, type ReadPosition, type ReadVisits } from "./readState.ts";
import { clearThreadManualUnread, isThreadManuallyUnread, markThreadUnread } from "./useReadBaselines.ts";

/** Refusal reasons meaning the host does not serve mark_read at all (lane C: unavailable/not_available; the demo host). */
const HOST_WITHOUT_READ_STATE = new Set(["not_available", "fake_host_unsupported"]);

/** Marked, or a host without read state, where the local position stands. Any other refusal is a failed read. */
export function isReadConfirmed(error: Pick<ReadMarkError, "code" | "reason"> | null | undefined): boolean {
  return !error || (error.code === "unavailable" && HOST_WITHOUT_READ_STATE.has(error.reason));
}

interface MarkManyReadInput {
  readonly ids: readonly string[];
  readonly cards: Readonly<Record<string, ThreadCard>>;
  readonly ui: () => UiState;
  readonly setUi: (patch: (s: UiState) => Partial<UiState>) => void;
  readonly visits: ReadVisits<ReadPosition>;
  readonly send: (marks: ReadonlyArray<{ readonly threadId: string; readonly seq: number }>) => Promise<ReadonlyArray<ReadMarkError | null>>;
}

/** Whether each thread is read now, in the order of `ids`. Remote reads are sent by useRemoteReadSync. */
export async function markManyRead({ ids, cards, ui, setUi, visits, send }: MarkManyReadInput): Promise<boolean[]> {
  const local: Array<{ at: number; id: string; gen: number; position: ReadPosition; wasUnread: boolean }> = [];
  const shown: Record<string, ReadPosition> = {};
  const remoteIds: string[] = [];
  const read = ids.map((id, at) => {
    const wasUnread = isThreadManuallyUnread(id);
    clearThreadManualUnread(id);
    const card = cards[id];
    // No card: a local id is nothing to mark; a remote key whose card is gone (machine offline) is not a confirmed read.
    if (!card) return threadKeyParts(id) === null;
    const position: ReadPosition = { seq: card.appliedSeq, excerpt: excerptKey(card.latestAnswerExcerpt) };
    shown[id] = position;
    if (card.machine) remoteIds.push(id);
    else local.push({ at, id, gen: visits.begin(id, ui().readPositions?.[id]), position, wasUnread });
    return true;
  });
  const withoutFirstSeen = (s: UiState, done: readonly string[]) => {
    const firstSeenAnswers = { ...s.firstSeenAnswers };
    for (const id of done) delete firstSeenAnswers[id];
    return firstSeenAnswers;
  };
  if (Object.keys(shown).length > 0)
    setUi((s) => ({ readPositions: { ...s.readPositions, ...shown }, firstSeenAnswers: withoutFirstSeen(s, remoteIds) }));
  if (local.length === 0) return read;
  const errors = await send(local.map(({ id, position }) => ({ threadId: id, seq: position.seq })));
  const restored: Array<{ id: string; position: ReadPosition | undefined }> = [];
  const confirmedIds: string[] = [];
  local.forEach(({ at, id, gen, position, wasUnread }, i) => {
    const confirmed = isReadConfirmed(errors[i]);
    read[at] = confirmed;
    const next = visits.settle(id, gen, confirmed, position);
    if (next.restore) restored.push({ id, position: next.position });
    if (confirmed) confirmedIds.push(id);
    else if (wasUnread) markThreadUnread(id);
  });
  const hostTookOne = errors.some((error) => error === null);
  setUi((s) => {
    const readPositions = { ...s.readPositions };
    for (const { id, position } of restored)
      if (position === undefined) delete readPositions[id]; else readPositions[id] = position;
    return { readPositions, firstSeenAnswers: withoutFirstSeen(s, confirmedIds), ...(hostTookOne ? { hostReadState: true } : {}) };
  });
  return read;
}
