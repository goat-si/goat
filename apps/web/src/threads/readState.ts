// Thread read state in thread mode (structure/71 O-4: unread is a bold row, never the blue dot; v1 unseen completions).
// This client remembers where it last read each thread: the card's log position (appliedSeq) and its answer
// (latestAnswerExcerpt).
// - The host's card.unread (omitted when false) counts, unless nothing happened in the thread since this client read
//   it (same position): its read mark may still be on its way, or the host may keep no read state.
// - Without a host flag, a thread is unread when a new answer arrived after this client last read it (the excerpt
//   changed), so renames, pins and other card updates never make it unread. Limit of this fallback: a new answer
//   with the same excerpt as the last one read here is not noticed (a host with read state flags it).
// A thread never read here and not flagged by the host is not unread (v1: a never-visited thread has no unseen
// completion). The open thread is read.
export interface ReadPosition {
  readonly seq: number;
  readonly excerpt: string;
}

export function isThreadUnread(
  card: { readonly id: string; readonly appliedSeq: number; readonly latestAnswerExcerpt: string; readonly unread?: boolean | undefined },
  activeThreadId: string | null,
  positions: Readonly<Record<string, ReadPosition>>,
): boolean {
  if (card.id === activeThreadId) return false;
  const read = positions[card.id];
  if (card.unread === true) return read === undefined || card.appliedSeq > read.seq;
  return read !== undefined && read.excerpt !== card.latestAnswerExcerpt;
}

/**
 * Overlapping reads of one thread (opening, leaving, Mark all read): each visit has a generation; the last confirmed
 * position is the baseline. A refusal restores the baseline only when it is the newest visit's; a confirmed visit becomes
 * the baseline (and is restored when a newer visit was already refused).
 */
export class ReadVisits<P> {
  private readonly state = new Map<string, { gen: number; pending: number; baseline: P | undefined; confirmedGen: number }>();

  begin(id: string, current: P | undefined): number {
    const st = this.state.get(id) ?? { gen: 0, pending: 0, baseline: current, confirmedGen: 0 };
    if (st.pending === 0) st.baseline = current;
    st.gen += 1;
    st.pending += 1;
    this.state.set(id, st);
    return st.gen;
  }

  /** What to show after a visit settles: `{ restore: true, position }` sets the thread's read position (undefined: none). */
  settle(id: string, gen: number, confirmed: boolean, applied: P): { readonly restore: boolean; readonly position: P | undefined } {
    const st = this.state.get(id);
    if (!st) return { restore: false, position: undefined };
    st.pending -= 1;
    if (confirmed) {
      // An older success never replaces a newer confirmed position.
      if (gen < st.confirmedGen) return { restore: false, position: undefined };
      st.confirmedGen = gen;
      st.baseline = applied;
      // Shown already unless a newer visit was refused and restored an older baseline.
      return st.pending === 0 && gen !== st.gen ? { restore: true, position: applied } : { restore: false, position: undefined };
    }
    return gen === st.gen ? { restore: true, position: st.baseline } : { restore: false, position: undefined };
  }
}
