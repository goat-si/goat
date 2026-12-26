import type { ChatApprovalTargetBinding, RequestOpened } from "@goat2/contracts-rs";
import type { HostClient } from "../host/client.ts";
import { webT } from "../i18n/index.ts";

const ACCEPT_WORDS = new Set([
  "yes",
  "y",
  "yep",
  "approve",
  "approved",
  "승인",
  "허용",
  "응",
  "ㅇㅇ",
]);
const DECLINE_WORDS = new Set(["no", "n", "deny", "reject", "거절", "취소"]);
const CHAT_APPROVAL_WINDOW_MS = 10 * 60 * 1000;

export function normalizeChatApprovalText(text: string): string {
  return text.trim().replace(/[.!]+$/, "").trimEnd().toLowerCase();
}

export function classifyChatApproval(text: string): "accept" | "decline" | null {
  const normalized = normalizeChatApprovalText(text);
  if (ACCEPT_WORDS.has(normalized)) return "accept";
  if (DECLINE_WORDS.has(normalized)) return "decline";
  return null;
}

/** Chat can answer only the sole open request, and only a plain approval card. */
export function chatApprovalTarget(
  openRequests: ReadonlyArray<RequestOpened>,
): RequestOpened | null {
  if (openRequests.length !== 1) return null;
  const request = openRequests[0];
  if (
    !request ||
    request.kind !== "approval" ||
    request.computerUseApp !== undefined ||
    !request.openedAt
  ) {
    return null;
  }
  return request;
}

export async function computeChatApprovalBinding(
  request: RequestOpened,
): Promise<ChatApprovalTargetBinding> {
  if (!request.openedAt) throw new Error("An approval card needs its opening time.");
  const canonical = JSON.stringify([
    request.requestId,
    request.kind,
    request.summary,
    request.context ?? "",
    request.itemId ?? "",
    request.expiresAt ?? "",
  ]);
  const digest = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(canonical));
  const hex = Array.from(new Uint8Array(digest), (byte) => byte.toString(16).padStart(2, "0")).join(
    "",
  );
  const cardRevision = Math.floor(Date.parse(request.openedAt));
  return {
    requestId: request.requestId,
    approvalContentHash: `sha256:${hex}`,
    cardRevision,
    expiresAtMs: request.expiresAt
      ? Math.floor(Date.parse(request.expiresAt))
      : cardRevision + CHAT_APPROVAL_WINDOW_MS,
  };
}

/** What [answerFromChat] did: answered the card, refused (the text stays), or not a chat answer. */
export type ChatAnswer = "sent" | "refused" | "fallback";

/**
 * Lane W2-B12: a typed "yes"/"no" answers the one approval card shown, only when the message is
 * that word and nothing else (no attachments, no added context, as GOAT 1 refuses approval feedback
 * with added context), on this machine, one at a time. "fallback" means send it as a message.
 */
export async function answerFromChat(input: {
  readonly client: Pick<HostClient, "command">;
  readonly threadId: string;
  readonly remote: boolean;
  readonly text: string;
  readonly hasExtras: boolean;
  readonly openRequests: ReadonlyArray<RequestOpened>;
  readonly inFlight: { current: boolean };
  /** The card shows all of this request's text: a word never approves a command whose end the person cannot see. */
  readonly showsWhole: (requestId: string) => boolean;
  readonly confirm: () => boolean;
  readonly setError: (message: string | null) => void;
}): Promise<ChatAnswer> {
  const request =
    !input.remote && !input.hasExtras && !input.inFlight.current && classifyChatApproval(input.text)
      ? chatApprovalTarget(input.openRequests)
      : null;
  if (!request) return "fallback";
  if (classifyChatApproval(input.text) === "accept" && !input.showsWhole(request.requestId)) {
    input.setError(webT("dock.approval.incomplete"));
    return "refused";
  }
  input.inFlight.current = true;
  input.setError(null);
  const binding = await computeChatApprovalBinding(request).catch(() => null);
  if (!binding || !input.confirm()) {
    input.inFlight.current = false;
    if (!binding) input.setError(webT("appError.approvalCardChanged"));
    return "refused";
  }
  const result = await input.client
    .command({ type: "send_chat_approval", threadId: input.threadId, text: input.text, chatApprovalBinding: binding })
    .catch(() => null);
  input.inFlight.current = false;
  if (result?.ok) return "sent";
  if (result?.error?.reason === "invalid_params") return "fallback";
  input.setError(result?.error?.message ?? webT("appError.approvalCardChanged"));
  return "refused";
}
