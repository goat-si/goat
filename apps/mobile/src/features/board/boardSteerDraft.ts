/**
 * Quick steer drafts for one board. Each draft belongs to the member it was typed for, so reopening the
 * sheet or a member leaving can never hand retained text to someone else. A send keeps its
 * clientRequestId until the text changes, so a retry after an uncertain answer is the same post to the
 * host (it answers a repeated id with the first event), and only one send per board is in flight.
 */
export interface BoardSteerAttempt {
  readonly memberId: string;
  /** The exact draft that was sent; a late answer clears only this text. */
  readonly draft: string;
  readonly text: string;
  readonly clientRequestId: string;
}

export interface BoardSteerState {
  /** The member the person picked or typed for; null until then (the first active member is shown). */
  readonly target: string | null;
  readonly drafts: Readonly<Record<string, string>>;
  readonly held: boolean;
  readonly pending: BoardSteerAttempt | null;
  /** The last send that did not get a clear answer, kept for a retry with the same id. */
  readonly failed: BoardSteerAttempt | null;
}

export const EMPTY_BOARD_STEER: BoardSteerState = {
  target: null,
  drafts: {},
  held: false,
  pending: null,
  failed: null,
};

export type BoardSteerRecipient =
  | { readonly kind: "member"; readonly memberId: string }
  | { readonly kind: "departed"; readonly memberId: string }
  | { readonly kind: "none" };

/** Who a send goes to now: the picked member while active, never a silent substitute once they left. */
export function steerRecipient(
  state: BoardSteerState,
  activeMemberIds: ReadonlyArray<string>,
): BoardSteerRecipient {
  if (state.target !== null) {
    return activeMemberIds.includes(state.target)
      ? { kind: "member", memberId: state.target }
      : { kind: "departed", memberId: state.target };
  }
  const first = activeMemberIds[0];
  return first === undefined ? { kind: "none" } : { kind: "member", memberId: first };
}

export function steerDraft(state: BoardSteerState, recipient: BoardSteerRecipient): string {
  return recipient.kind === "none" ? "" : (state.drafts[recipient.memberId] ?? "");
}

/** Typing binds the draft to the member it is shown for. */
export function editSteerDraft(state: BoardSteerState, memberId: string, draft: string): BoardSteerState {
  return { ...state, target: memberId, drafts: { ...state.drafts, [memberId]: draft } };
}

/**
 * Picking a member shows that member's draft. Text left for a member who has left moves only when the
 * person picks the new recipient and that member has no draft of their own.
 */
export function pickSteerTarget(
  state: BoardSteerState,
  memberId: string,
  activeMemberIds: ReadonlyArray<string>,
): BoardSteerState {
  const previous = state.target;
  const orphan =
    previous !== null && previous !== memberId && !activeMemberIds.includes(previous)
      ? (state.drafts[previous] ?? "")
      : "";
  if (orphan.trim() === "" || (state.drafts[memberId] ?? "").trim() !== "") {
    return { ...state, target: memberId };
  }
  const drafts = { ...state.drafts, [memberId]: orphan };
  delete drafts[previous!];
  return { ...state, target: memberId, drafts };
}

/** The attempt to send now, reusing the failed attempt's id when the same text goes to the same member. */
export function nextSteerAttempt(
  state: BoardSteerState,
  memberId: string,
  draft: string,
  newRequestId: () => string,
): BoardSteerAttempt | null {
  const text = draft.trim();
  if (state.pending !== null || text === "") return null;
  const failed = state.failed;
  const clientRequestId =
    failed !== null && failed.memberId === memberId && failed.text === text
      ? failed.clientRequestId
      : newRequestId();
  return { memberId, draft, text, clientRequestId };
}

export function beginSteerSend(state: BoardSteerState, attempt: BoardSteerAttempt): BoardSteerState {
  return { ...state, pending: attempt, failed: null };
}

/** Applies the answer to its own attempt only: text typed after the send stays. */
export function finishSteerSend(
  state: BoardSteerState,
  attempt: BoardSteerAttempt,
  ok: boolean,
): BoardSteerState {
  const pending = state.pending?.clientRequestId === attempt.clientRequestId ? null : state.pending;
  if (!ok) return { ...state, pending, failed: attempt };
  const failed = state.failed?.clientRequestId === attempt.clientRequestId ? null : state.failed;
  if (state.drafts[attempt.memberId] !== attempt.draft) return { ...state, pending, failed };
  const drafts = { ...state.drafts };
  delete drafts[attempt.memberId];
  return { ...state, pending, failed, drafts };
}
