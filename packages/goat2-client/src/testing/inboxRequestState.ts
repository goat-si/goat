// Parity-Pair: crates/goat2-client-core/src/inbox_requests/actions.rs
// Parity-Pair: crates/goat2-client-core/src/inbox_requests/state.rs
// Reference twin of the phones' rules, run by the shared vectors only: which answers a request takes, how each is sent, and
// one request from its summary to its answer. Web has its own dock for this. Move a rule out of testing/ when it takes it.
import { isOwnerOnlyRequestId, type InboxRequestKind } from "../inboxRequests.ts";

/** How far a listed request is from being answered. "ownerOnly": only the app of the computer that asks takes the answer. */
export type InboxReadiness = "ready" | "needsLoading" | "ownerOnly" | "unsupported";

// ---- Answers ----

export type InboxAction =
  | "accept"
  | "acceptForSession"
  | "acceptAlways"
  | "decline"
  | "cancel"
  /** A question's answers, or typed words for a decision. */
  | "answer"
  /** One of a decision's options. */
  | "decide"
  | "resend"
  | "drop"
  /** Opens the browser tab or desktop that a handoff holds. The request stays open. */
  | "takeOver"
  | "save"
  | "saveLogin"
  | "saveCard"
  /** A secret that a password manager holds. Offered by the app when it has a provider. */
  | "reference";

export interface InboxRequestFacts {
  readonly kind: InboxRequestKind;
  /** The choices an approval names, as on the wire. Empty means the standard ones. */
  readonly approvalDecisions: readonly string[];
  readonly hasOptions: boolean;
  /** What a secret request asks for. Null while it is not known. */
  readonly secretKind: string | null;
}

export interface InboxActionCommand {
  readonly command: "resolve_request" | "answer_secret_request" | "handoff_take_over";
  readonly outcome: string | null;
  readonly answerType: string | null;
  /** The request stays open after the host accepted this. */
  readonly keepsOpen: boolean;
}

const STANDARD_APPROVAL: readonly InboxAction[] = ["accept", "acceptForSession", "decline", "cancel"];
// The host refuses "acceptAlways" for an approval, also when the engine names it.
const APPROVAL_DECISIONS: ReadonlySet<string> = new Set(STANDARD_APPROVAL);

/** The answers that can be sent now. Empty unless the request is ready and this device may operate the computer it goes to. */
export function availableInboxActions(facts: InboxRequestFacts, phase: InboxRequestPhase, canOperate: boolean): readonly InboxAction[] {
  if (phase !== "ready" || !canOperate) return [];
  switch (facts.kind) {
    case "approval":
      if (facts.approvalDecisions.length === 0) return STANDARD_APPROVAL;
      return [...new Set(facts.approvalDecisions)].filter((decision): decision is InboxAction => APPROVAL_DECISIONS.has(decision));
    case "question":
      return ["answer", "cancel"];
    case "decision":
      return facts.hasOptions ? ["decide", "answer", "cancel"] : ["answer", "cancel"];
    case "resend":
      return ["resend", "drop"];
    case "signin":
      return ["accept", "cancel"];
    case "handoff":
      return ["takeOver", "accept", "cancel"];
    case "secret":
      if (facts.secretKind === null) return ["decline"];
      return [facts.secretKind === "login" ? "saveLogin" : facts.secretKind === "card" ? "saveCard" : "save", "decline"];
    case "unsupported":
      return [];
  }
}

const resolveRequest = (outcome: string): InboxActionCommand => ({ command: "resolve_request", outcome, answerType: null, keepsOpen: false });
const answerSecret = (answerType: string): InboxActionCommand => ({ command: "answer_secret_request", outcome: null, answerType, keepsOpen: false });

const APPROVAL_COMMANDS: Partial<Record<InboxAction, InboxActionCommand>> = {
  accept: resolveRequest("accept"),
  acceptForSession: resolveRequest("acceptForSession"),
  decline: resolveRequest("decline"),
  cancel: resolveRequest("cancel"),
};

const COMMANDS: Record<InboxRequestKind, Partial<Record<InboxAction, InboxActionCommand>>> = {
  approval: APPROVAL_COMMANDS,
  signin: { ...APPROVAL_COMMANDS, acceptAlways: resolveRequest("acceptAlways") },
  question: { answer: resolveRequest("answered"), cancel: resolveRequest("cancel") },
  decision: { answer: resolveRequest("answered"), decide: resolveRequest("decided"), cancel: resolveRequest("cancel") },
  resend: { resend: resolveRequest("resend"), drop: resolveRequest("dropped") },
  handoff: {
    takeOver: { command: "handoff_take_over", outcome: null, answerType: null, keepsOpen: true },
    accept: resolveRequest("accept"),
    // A handoff has no "decline": the host takes only accept and cancel.
    decline: resolveRequest("cancel"),
    cancel: resolveRequest("cancel"),
  },
  secret: {
    save: answerSecret("save"),
    saveLogin: answerSecret("save_login"),
    saveCard: answerSecret("save_card"),
    reference: answerSecret("reference"),
    decline: answerSecret("decline"),
    cancel: answerSecret("decline"),
  },
  unsupported: {},
};

/** The command for an answer, or null when the host takes no such answer for this kind. */
export const inboxActionCommand = (kind: InboxRequestKind, action: InboxAction): InboxActionCommand | null => COMMANDS[kind][action] ?? null;

// ---- One request on screen ----

export type InboxRequestPhase =
  /** The list holds a summary. The thread was not read yet. */
  | "needsLoading"
  | "loading"
  | "ready"
  | "submitting"
  /** This device answered it. The list may not have caught up. */
  | "resolved"
  /** Not open any more: answered elsewhere, withdrawn, or replaced by another one. */
  | "stale"
  /** Its thread could not be read. */
  | "unreachable"
  | "ownerOnly"
  | "unsupported";

export interface InboxRequestState {
  readonly phase: InboxRequestPhase;
  /** The request on screen. Every answer names it. */
  readonly requestId: string | null;
  /** The request the list names. Null for a summary that does not name one. */
  readonly listedRequestId: string | null;
  readonly isListed: boolean;
  /** The row's readiness and revision in the newest list. */
  readonly listedReadiness: InboxReadiness;
  readonly listedRevision: string;
  /** The revision that the request on screen belongs to. */
  readonly revision: string;
  /** Requests this device answered here, oldest first. They are never matched again. */
  readonly answeredRequestIds: readonly string[];
  /** The last answer may or may not have arrived. Send the same answer again with the same key. */
  readonly isUnconfirmed: boolean;
}

/** "closed": the request is not open any more. "refused": another answer can be sent. "unknown": nobody knows whether it arrived. */
export type InboxAnswerFailure = "closed" | "refused" | "unknown";

export type InboxRequestEvent =
  | { readonly type: "listed"; readonly requestId: string | null; readonly readiness: InboxReadiness; readonly revision: string }
  | { readonly type: "unlisted" }
  /** The person opened the card or asked to try again: its thread is being read. */
  | { readonly type: "load" }
  | { readonly type: "loaded"; readonly requestId: string; readonly readiness: InboxReadiness }
  /** The thread was read and has no such open request. */
  | { readonly type: "loadedNothing" }
  | { readonly type: "loadFailed" }
  | { readonly type: "submit"; readonly requestId: string }
  /** The host accepted it. `keepsOpen` is the one of its command. */
  | { readonly type: "accepted"; readonly keepsOpen: boolean }
  /** An answer that was taken for accepted was refused after all, for example by an outbox that sent it later. */
  | { readonly type: "reopened"; readonly requestId: string }
  | { readonly type: "failed"; readonly failure: InboxAnswerFailure };

export interface InboxTransition {
  readonly state: InboxRequestState;
  /** False when the event does not fit the state, which then stays as it was. Send only after a "submit" that was applied. */
  readonly isApplied: boolean;
}

export const INITIAL_INBOX_REQUEST_STATE: InboxRequestState = {
  phase: "needsLoading",
  requestId: null,
  listedRequestId: null,
  isListed: false,
  listedReadiness: "needsLoading",
  listedRevision: "",
  revision: "",
  answeredRequestIds: [],
  isUnconfirmed: false,
};

const MAX_ANSWERED = 32;
const UNKNOWN_OUTCOME: ReadonlySet<string> = new Set([
  "",
  "peer_unreachable",
  "remote_unreachable",
  "unknown_outcome",
  "outcome_unknown",
  "no_answer",
  "timeout",
  "timed_out",
]);

/** Reads the reason of a refused command. No reason means that no answer came back. */
export function classifyInboxAnswerFailure(reason: string | null | undefined): InboxAnswerFailure {
  const said = reason?.trim() ?? "";
  if (said === "request_not_found" || said === "thread_not_found") return "closed";
  return UNKNOWN_OUTCOME.has(said) ? "unknown" : "refused";
}

/** The list moved on to another request, or dropped the row. */
const isGone = (state: InboxRequestState): boolean => !state.isListed || (state.listedRequestId !== null && state.listedRequestId !== state.requestId);

/** A summary that names no request stands for the thread's next one now. What was on screen is over. */
const movedOn = (state: InboxRequestState): InboxRequestState => ({
  ...state,
  phase: "needsLoading",
  requestId: null,
  revision: state.listedRevision,
  isUnconfirmed: false,
});

const isOver = (phase: InboxRequestPhase): boolean => phase === "resolved" || phase === "stale" || phase === "ownerOnly" || phase === "unsupported";

function listed(state: InboxRequestState, requestId: string | null, readiness: InboxReadiness, revision: string): InboxRequestState {
  let next = { ...state, isListed: true, listedRequestId: requestId, listedReadiness: readiness, listedRevision: revision };
  // The answer on its way belongs to the request it names, whatever the list says meanwhile.
  if (state.phase === "submitting") return next;
  if (requestId !== null && state.requestId !== requestId) {
    // A read that is under way goes on when the list names its request meanwhile.
    next = { ...next, requestId, isUnconfirmed: false, phase: state.requestId === null && state.phase === "loading" ? "loading" : "needsLoading" };
  } else if (requestId !== null) {
    if (state.phase === "stale" && !state.isListed) next = { ...next, phase: "needsLoading" };
  } else if (isOver(state.phase) && (!state.isListed || state.revision !== revision)) {
    next = movedOn(next);
  }
  if (requestId !== null || next.phase === "needsLoading") next = { ...next, revision };
  if (requestId !== null && state.answeredRequestIds.includes(requestId)) return { ...next, phase: "resolved" };
  if (readiness === "ownerOnly" || readiness === "unsupported") return { ...next, phase: readiness };
  // A list can still show a request that its computer already called closed.
  if (readiness === "ready" && requestId !== null && next.phase !== "stale") return { ...next, phase: "ready" };
  return next;
}

function loaded(state: InboxRequestState, requestId: string, readiness: InboxReadiness): InboxRequestState | null {
  if (
    requestId === "" ||
    readiness === "needsLoading" ||
    (state.phase !== "loading" && state.phase !== "ready") ||
    state.answeredRequestIds.includes(requestId) ||
    (state.listedRequestId !== null && state.listedRequestId !== requestId)
  ) {
    return null;
  }
  const isOther = state.requestId !== null && state.requestId !== requestId;
  if (state.phase === "ready" && isOther) return { ...state, phase: "stale", isUnconfirmed: false };
  return {
    ...state,
    requestId,
    isUnconfirmed: state.isUnconfirmed && !isOther,
    phase: isOwnerOnlyRequestId(requestId) ? "ownerOnly" : readiness,
  };
}

function next(state: InboxRequestState, event: InboxRequestEvent): InboxRequestState | null {
  const { phase } = state;
  switch (event.type) {
    case "listed":
      return listed(state, event.requestId || null, event.readiness, event.revision);
    case "unlisted": {
      const gone = { ...state, isListed: false, listedRequestId: null };
      return phase === "submitting" || phase === "resolved" ? gone : { ...gone, phase: "stale", isUnconfirmed: false };
    }
    case "load":
      if (!state.isListed) return null;
      if (phase === "needsLoading" || phase === "unreachable" || phase === "stale") return { ...state, phase: "loading", revision: state.listedRevision };
      // The summary may stand for the thread's next request.
      return isOver(phase) && state.listedRequestId === null ? { ...movedOn(state), phase: "loading" } : null;
    case "loaded":
      return loaded(state, event.requestId, event.readiness);
    case "loadedNothing":
      return phase === "loading" || phase === "ready" ? { ...state, phase: "stale", isUnconfirmed: false } : null;
    case "loadFailed":
      return phase === "loading" ? { ...state, phase: "unreachable" } : null;
    case "submit":
      return phase === "ready" && state.requestId === event.requestId && !isOwnerOnlyRequestId(event.requestId)
        ? { ...state, phase: "submitting" }
        : null;
    case "accepted": {
      if (phase !== "submitting") return null;
      if (event.keepsOpen) return { ...state, phase: isGone(state) ? "stale" : "ready", isUnconfirmed: false };
      const after: InboxRequestState = {
        ...state,
        phase: "resolved",
        isUnconfirmed: false,
        answeredRequestIds: state.requestId === null ? state.answeredRequestIds : [...state.answeredRequestIds, state.requestId].slice(-MAX_ANSWERED),
      };
      // The list moved on while the answer was on its way.
      if (isGone(state) && state.listedRequestId !== null) return listed(after, state.listedRequestId, state.listedReadiness, state.listedRevision);
      return state.isListed && state.listedRequestId === null && state.revision !== state.listedRevision ? movedOn(after) : after;
    }
    case "reopened": {
      const answeredRequestIds = state.answeredRequestIds.filter((id) => id !== event.requestId);
      if (answeredRequestIds.length === state.answeredRequestIds.length) return null;
      const isShown = phase === "resolved" && state.requestId === event.requestId;
      return { ...state, answeredRequestIds, phase: isShown ? (isGone(state) ? "stale" : "ready") : phase };
    }
    case "failed": {
      if (phase !== "submitting") return null;
      const gone = isGone(state);
      return {
        ...state,
        phase: gone || event.failure === "closed" ? "stale" : "ready",
        isUnconfirmed: event.failure === "unknown" && !gone,
      };
    }
  }
}

/** The state after an event. */
export function inboxRequestTransition(state: InboxRequestState, event: InboxRequestEvent): InboxTransition {
  const after = next(state, event);
  return after === null ? { state, isApplied: false } : { state: after, isApplied: true };
}
