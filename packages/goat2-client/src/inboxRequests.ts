// Parity-Pair: crates/goat2-client-core/src/inbox_requests/actions.rs
// Parity-Pair: crates/goat2-client-core/src/inbox_requests/matcher.rs
// Parity-Pair: crates/goat2-client-core/src/inbox_requests/state.rs
// Inbox requests: which open request a listed summary stands for, which answers it takes and how each is sent, and one
// request from its summary to its answer. inboxFleet.ts joins the lists of several computers.

/** What a request asks for. "unsupported" is a kind this version does not know. */
export type InboxRequestKind = "approval" | "question" | "decision" | "resend" | "signin" | "secret" | "handoff" | "unsupported";

/** How far a listed request is from being answered. "ownerOnly": only the app of the computer that asks takes the answer. */
export type InboxReadiness = "ready" | "needsLoading" | "ownerOnly" | "unsupported";

/** Reads a wire kind. A usage limit is never an Inbox request. */
export function inboxRequestKind(raw: string): InboxRequestKind | null {
  switch (raw) {
    case "approval":
    case "permission":
      return "approval";
    case "question":
    case "user_input":
      return "question";
    case "decision":
    case "resend":
    case "signin":
    case "secret":
    case "handoff":
      return raw;
    case "usage_limit":
      return null;
    default:
      return "unsupported";
  }
}

/** A full access escalation (host bot/escalation.rs): only a person in the app of the computer that asks may answer it. */
export const isOwnerOnlyRequestId = (requestId: string): boolean => requestId.startsWith("escalation_");

// ---- The request behind a summary ----

export interface InboxListedRequest {
  /** Null for a summary that does not name its request. */
  readonly requestId: string | null;
  readonly kind: InboxRequestKind;
  /** The words the list shows for it. A long text is cut and ends with "…". */
  readonly words: readonly string[];
}

export interface InboxOpenRequest {
  readonly requestId: string;
  readonly kind: InboxRequestKind;
  /** The texts a list can show for it, its summary first. */
  readonly texts: readonly string[];
}

const oneLine = (text: string): string => text.trim().replace(/\s+/g, " ");

function saysSame(listed: string, text: string): boolean {
  if (listed === text) return true;
  if (!listed.endsWith("…")) return false;
  const start = listed.slice(0, -1).trimEnd();
  return start.length > 0 && text.startsWith(start);
}

/**
 * The request that `listed` stands for among `open` (oldest first). A list that names a request means that one: no other
 * ever takes its place. Otherwise it is the request on screen (`keeping`) while that is open, else the newest of the kind
 * with the same words, else the newest of the kind, which is the one a computer lists. A request this device already
 * `answered` is never matched again.
 */
export function matchOpenRequest<T extends InboxOpenRequest>(
  listed: InboxListedRequest,
  open: readonly T[],
  keeping: string | null = null,
  answered: readonly string[] = [],
): T | null {
  const waiting = open.filter((request) => !answered.includes(request.requestId));
  if (listed.requestId) return waiting.find((request) => request.requestId === listed.requestId) ?? null;
  const sameKind = waiting.filter((request) => request.kind === listed.kind);
  const words = listed.words.map(oneLine).filter((text) => text.length > 0);
  return (
    sameKind.find((request) => request.requestId === keeping) ??
    sameKind.findLast((request) => request.texts.map(oneLine).some((text) => words.some((said) => saysSame(said, text)))) ??
    sameKind.at(-1) ??
    null
  );
}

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
}

const STANDARD_APPROVAL: readonly InboxAction[] = ["accept", "acceptForSession", "decline", "cancel"];
const APPROVAL_DECISIONS: ReadonlySet<string> = new Set([...STANDARD_APPROVAL, "acceptAlways"]);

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

const resolveRequest = (outcome: string): InboxActionCommand => ({ command: "resolve_request", outcome, answerType: null });
const answerSecret = (answerType: string): InboxActionCommand => ({ command: "answer_secret_request", outcome: null, answerType });

const APPROVAL_COMMANDS: Partial<Record<InboxAction, InboxActionCommand>> = {
  accept: resolveRequest("accept"),
  acceptForSession: resolveRequest("acceptForSession"),
  acceptAlways: resolveRequest("acceptAlways"),
  decline: resolveRequest("decline"),
  cancel: resolveRequest("cancel"),
};

const COMMANDS: Record<InboxRequestKind, Partial<Record<InboxAction, InboxActionCommand>>> = {
  approval: APPROVAL_COMMANDS,
  signin: APPROVAL_COMMANDS,
  question: { answer: resolveRequest("answered"), cancel: resolveRequest("cancel") },
  decision: { answer: resolveRequest("answered"), decide: resolveRequest("decided"), cancel: resolveRequest("cancel") },
  resend: { resend: resolveRequest("resend"), drop: resolveRequest("dropped") },
  handoff: {
    takeOver: { command: "handoff_take_over", outcome: null, answerType: null },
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
  /** Requests this device answered here, oldest first. They are never matched again. */
  readonly answeredRequestIds: readonly string[];
  /** The last answer may or may not have arrived. Send the same answer again with the same key. */
  readonly isUnconfirmed: boolean;
}

/** "closed": the request is not open any more. "refused": another answer can be sent. "unknown": nobody knows whether it arrived. */
export type InboxAnswerFailure = "closed" | "refused" | "unknown";

export type InboxRequestEvent =
  | { readonly type: "listed"; readonly requestId: string | null; readonly readiness: InboxReadiness }
  | { readonly type: "unlisted" }
  /** The person opened the card or asked to try again: its thread is being read. */
  | { readonly type: "load" }
  | { readonly type: "loaded"; readonly requestId: string; readonly readiness: InboxReadiness }
  /** The thread was read and has no such open request. */
  | { readonly type: "loadedNothing" }
  | { readonly type: "loadFailed" }
  | { readonly type: "submit"; readonly requestId: string }
  | { readonly type: "accepted" }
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

function listed(state: InboxRequestState, requestId: string | null, readiness: InboxReadiness): InboxRequestState {
  const next = { ...state, isListed: true, listedRequestId: requestId };
  // The answer on its way belongs to the request it names, whatever the list says meanwhile.
  if (state.phase === "submitting") return next;
  if (requestId !== null && state.requestId !== requestId) {
    // A read that is under way goes on when the list names its request meanwhile.
    if (state.requestId !== null || state.phase !== "loading") next.phase = "needsLoading";
    next.requestId = requestId;
    next.isUnconfirmed = false;
  } else if (state.phase === "stale" && !state.isListed) {
    next.phase = "needsLoading";
  }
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
      return listed(state, event.requestId || null, event.readiness);
    case "unlisted": {
      const gone = { ...state, isListed: false, listedRequestId: null };
      return phase === "submitting" || phase === "resolved" ? gone : { ...gone, phase: "stale", isUnconfirmed: false };
    }
    case "load":
      if (!state.isListed) return null;
      if (phase === "needsLoading" || phase === "unreachable" || phase === "stale") return { ...state, phase: "loading" };
      // The summary may stand for the thread's next request.
      if ((phase === "resolved" || phase === "ownerOnly") && state.listedRequestId === null) {
        return { ...state, phase: "loading", requestId: null };
      }
      return null;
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
    case "accepted":
      if (phase !== "submitting") return null;
      return {
        ...state,
        phase: "resolved",
        isUnconfirmed: false,
        answeredRequestIds: state.requestId === null ? state.answeredRequestIds : [...state.answeredRequestIds, state.requestId].slice(-MAX_ANSWERED),
      };
    case "failed": {
      if (phase !== "submitting") return null;
      // While the answer was on its way the list moved on to another request, or dropped the row.
      const isGone = !state.isListed || (state.listedRequestId !== null && state.listedRequestId !== state.requestId);
      return {
        ...state,
        phase: isGone || event.failure === "closed" ? "stale" : "ready",
        isUnconfirmed: event.failure === "unknown" && !isGone,
      };
    }
  }
}

/** The state after an event. */
export function inboxRequestTransition(state: InboxRequestState, event: InboxRequestEvent): InboxTransition {
  const after = next(state, event);
  return after === null ? { state, isApplied: false } : { state: after, isApplied: true };
}
