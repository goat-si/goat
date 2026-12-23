// Parity-Pair: crates/goat2-client-core/src/inbox_requests/matcher.rs
// Inbox requests: what one asks for, who may answer it, and which open request a listed summary stands for.

/** What a request asks for. "unsupported" is a kind this version does not know. */
export type InboxRequestKind = "approval" | "question" | "decision" | "resend" | "signin" | "secret" | "handoff" | "unsupported";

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
