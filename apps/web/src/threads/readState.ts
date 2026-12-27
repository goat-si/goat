// Thread read state in thread mode (docs/structure/71 O-4: unread is a bold row, never the blue dot; v1 unseen completions).
// This client remembers where it read each thread (the card's appliedSeq and latestAnswerExcerpt) and, while the host
// keeps no read state, the answer each thread had when this client first saw it.
// - A host with read state (it accepted a mark_read, or sent a card flagged unread) decides: card.unread, omitted when
//   the thread is read, also when another client read it. Only a read here that has not reached the host yet (nothing
//   happened since, same position) overrides its flag.
// - Without host read state, a thread is unread when a new answer arrived after this client read it, or, if it never
//   read it here, after it first saw it (the excerpt changed). Threads present at this client's first full sync are
//   seen with the answer they had (history is not news); a thread first seen later is seen with no answer, so the answer
//   it arrives with is unread (ThreadMode records these baselines). Renames, pins and other card updates never make a thread
//   unread. Limit of this fallback: a new answer with the same excerpt as the last one is not noticed.
// The open thread is read. Answers are remembered as excerptKey (a short hash), so ui-state stays small; ids the host no
// longer sends are pruned after each full card sync, and a thread's first-seen answer goes once a read of it is confirmed
// (threads/useReadBaselines.ts, ThreadMode).
import { isSuppressedBotAssistantReply } from "../bot-home/botReplySanitizer.ts";
import { threadKey } from "../host/threadIdentity.ts";

/** The one key of a thread's read state (positions, first-seen answers, manual unread): the store's card key, so a
 * remote thread never shares or loses read state through a bare id (a local card's key is its id). */
export function readKeyOf(card: { readonly id: string; readonly machine?: { readonly nodeId: string } | null | undefined }): string {
  return threadKey(card.id, card.machine);
}

export interface ReadPosition {
  readonly seq: number;
  /** excerptKey of the card's latestAnswerExcerpt (older builds stored the excerpt itself). */
  readonly excerpt: string;
}

/** A short stand-in for an answer excerpt: its length and FNV-1a 32-bit hash; no answer stays "". */
export function excerptKey(excerpt: string): string {
  if (excerpt === "") return "";
  let h = 0x811c9dc5;
  for (let i = 0; i < excerpt.length; i++) h = Math.imul(h ^ excerpt.charCodeAt(i), 0x01000193) >>> 0;
  return "#" + excerpt.length.toString(36) + "." + h.toString(36);
}
/** Stored read state, as ui-state keeps it. */
export interface StoredReadState {
  readonly readPositions?: Record<string, ReadPosition> | undefined;
  readonly firstSeenAnswers?: Record<string, string> | undefined;
  readonly readMarks?: Record<string, string> | undefined;
}
/** Maximum off-page/settled readPositions entries retained in UiState when hostReadState is true (P1-1). */
export const MAX_READ_POSITIONS = 100;

/** Keeps at most the `max` newest entries (JS object insertion order) of a readPositions map. */
export function capReadPositions(
  positions: Record<string, ReadPosition> | undefined,
  max = MAX_READ_POSITIONS,
): Record<string, ReadPosition> | undefined {
  if (!positions) return positions;
  const keys = Object.keys(positions);
  if (keys.length <= max) return positions;
  const kept: Record<string, ReadPosition> = {};
  for (const key of keys.slice(-max)) {
    const val = positions[key];
    if (val !== undefined) kept[key] = val;
  }
  return kept;
}

export interface PrunedReadStateOptions {
  readonly hostReadState?: boolean;
  /** True when the host card already reflects or supersedes this local read position. */
  readonly isConfirmedByHost?: (id: string, pos: ReadPosition) => boolean;
  /** True when a live loaded card still needs this local read override (exempt from the settled cap). */
  readonly isPendingLiveRead?: (id: string, pos: ReadPosition) => boolean;
  readonly maxReadPositions?: number;
}

/**
 * After a full card sync: the stored read state without threads the host no longer sends, without the old readMarks
 * map (nothing reads it), and when `hostReadState` is true without host-confirmed `readPositions` (plus an LRU cap
 * on excess non-pending entries); null when nothing changes.
 */
export function prunedReadState(
  st: StoredReadState,
  known: (id: string) => boolean,
  options?: PrunedReadStateOptions,
): Required<StoredReadState> | null {
  const hostRead = options?.hostReadState === true;
  const maxPos = options?.maxReadPositions ?? MAX_READ_POSITIONS;
  const posInput = st.readPositions ?? {};
  const firstInput = st.firstSeenAnswers ?? {};
  let changed = Object.keys(st.readMarks ?? {}).length > 0;

  const firstSeenAnswers: Record<string, string> = {};
  for (const [id, val] of Object.entries(firstInput)) {
    if (known(id)) firstSeenAnswers[id] = val;
    else changed = true;
  }

  const keptPositions: Array<[string, ReadPosition, boolean]> = [];
  for (const [id, pos] of Object.entries(posInput)) {
    if (!known(id)) {
      changed = true;
      continue;
    }
    if (hostRead && options?.isConfirmedByHost?.(id, pos)) {
      changed = true;
      continue;
    }
    const pendingLive = hostRead && (options?.isPendingLiveRead?.(id, pos) ?? false);
    keptPositions.push([id, pos, pendingLive]);
  }

  // Enforce the LRU cap only on non-pending entries when hostReadState is true (live unconfirmed reads stay exempt).
  let readPositions: Record<string, ReadPosition>;
  if (hostRead) {
    const nonPendingCount = keptPositions.reduce((n, [, , pending]) => n + (pending ? 0 : 1), 0);
    let dropNonPending = Math.max(0, nonPendingCount - maxPos);
    if (dropNonPending > 0) changed = true;
    readPositions = {};
    for (const [id, pos, pending] of keptPositions) {
      if (!pending && dropNonPending > 0) {
        dropNonPending -= 1;
        continue;
      }
      readPositions[id] = pos;
    }
  } else {
    readPositions = {};
    for (const [id, pos] of keptPositions) readPositions[id] = pos;
  }

  if (!changed) return null;
  return { readPositions, firstSeenAnswers, readMarks: {} };
}

/** A remembered answer matches the card's: its key, or the excerpt itself as older builds stored it. */
const sameAnswer = (stored: string, excerpt: string) => stored === excerptKey(excerpt) || stored === excerpt;

export interface ReadMarks {
  readonly positions: Readonly<Record<string, ReadPosition>>;
  /** Answer (excerptKey) when first seen here (fallback only). */
  readonly firstSeen: Readonly<Record<string, string>>;
  readonly hostReadState: boolean;
}

export function isThreadUnread(
  card: { readonly id: string; readonly kind?: string; readonly machine?: { readonly nodeId: string } | null | undefined; readonly appliedSeq: number; readonly latestAnswerExcerpt: string; readonly unread?: boolean | undefined },
  activeThreadId: string | null,
  marks: ReadMarks,
): boolean {
  const key = readKeyOf(card);
  if (key === activeThreadId) return false;
  const read = marks.positions[key];
  if (marks.hostReadState) return card.unread === true && (read === undefined || card.appliedSeq > read.seq);
  if (card.kind === "bot" && isSuppressedBotAssistantReply(card.latestAnswerExcerpt)) return false;
  const baseline = read?.excerpt ?? marks.firstSeen[key];
  return baseline !== undefined && !sameAnswer(baseline, card.latestAnswerExcerpt);
}

/**
 * Overlapping reads of one thread (opening, leaving, Mark all read). Each visit shows its position at once; while the
 * newest visit is pending its position stays shown; once the newest has settled, the thread shows the newest confirmed
 * position (an older success never replaces a newer one), whatever order the visits settle in.
 */
export class ReadVisits<P> {
  private readonly state = new Map<string, { gen: number; latestPending: boolean; baseline: P | undefined; confirmedGen: number }>();

  begin(id: string, current: P | undefined): number {
    const st = this.state.get(id);
    if (!st) {
      this.state.set(id, { gen: 1, latestPending: true, baseline: current, confirmedGen: 0 });
      return 1;
    }
    st.gen += 1;
    st.latestPending = true;
    return st.gen;
  }

  /** What to show after a visit settles: `{ restore: true, position }` sets the thread's read position (undefined: none). */
  settle(id: string, gen: number, confirmed: boolean, applied: P): { readonly restore: boolean; readonly position: P | undefined } {
    const st = this.state.get(id);
    if (!st) return { restore: false, position: undefined };
    if (confirmed && gen > st.confirmedGen) {
      st.confirmedGen = gen;
      st.baseline = applied;
    }
    if (gen === st.gen) st.latestPending = false;
    return st.latestPending ? { restore: false, position: undefined } : { restore: true, position: st.baseline };
  }

  /** Whether no later visit of the thread has begun since this one. */
  isNewest(id: string, gen: number): boolean {
    return this.state.get(id)?.gen === gen;
  }
}
