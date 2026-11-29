// Thread read state in thread mode (structure/71 O-4: unread is a bold row, never the blue dot; v1 unseen completions).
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
// The open thread is read.
export interface ReadPosition {
  readonly seq: number;
  readonly excerpt: string;
}

export interface ReadMarks {
  readonly positions: Readonly<Record<string, ReadPosition>>;
  /** Answer when first seen here (fallback only). */
  readonly firstSeen: Readonly<Record<string, string>>;
  readonly hostReadState: boolean;
}

export function isThreadUnread(
  card: { readonly id: string; readonly appliedSeq: number; readonly latestAnswerExcerpt: string; readonly unread?: boolean | undefined },
  activeThreadId: string | null,
  marks: ReadMarks,
): boolean {
  if (card.id === activeThreadId) return false;
  const read = marks.positions[card.id];
  if (marks.hostReadState) return card.unread === true && (read === undefined || card.appliedSeq > read.seq);
  const baseline = read?.excerpt ?? marks.firstSeen[card.id];
  return baseline !== undefined && baseline !== card.latestAnswerExcerpt;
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
}
