// Thread read state in thread mode (structure/71 O-4: unread is a bold row, never the blue dot; v1 unseen completions).
// The host's card.unread (omitted when false) says the thread has news the person has not read. This client also
// remembers the answer it last read (latestAnswerExcerpt): a thread it read with no new answer since is read, whatever
// the card says (the host may not keep read state, or its read mark is still on its way); and with no word from the
// host, a thread is unread when a new answer arrived after this client last read it. Renames, pins and other card
// updates never change the answer, so they never make a thread unread. A thread never read here and not flagged by the
// host is not unread (v1: a never-visited thread has no unseen completion). The open thread is read.
export function isThreadUnread(
  card: { readonly id: string; readonly latestAnswerExcerpt: string; readonly unread?: boolean | undefined },
  activeThreadId: string | null,
  readAnswers: Readonly<Record<string, string>>,
): boolean {
  if (card.id === activeThreadId) return false;
  const read = readAnswers[card.id];
  const newAnswerSinceRead = read !== undefined && read !== card.latestAnswerExcerpt;
  return card.unread === true ? read === undefined || newAnswerSinceRead : newAnswerSinceRead;
}
