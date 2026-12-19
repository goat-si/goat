// Lane W2-B12: the fake host's check for send_chat_approval (the real host's rules, shortened).
import { classifyChatApproval } from "../../requests/chatApproval.ts";
import type { FakeThread } from "./types.ts";

type Refused = { readonly type: "command_result"; readonly ok: false; readonly error: { readonly code: "invalid_request" | "permission_denied"; readonly reason: string; readonly message: string; readonly retryable: false } };
const refused = (code: "invalid_request" | "permission_denied", reason: string, message: string): { readonly error: Refused } => ({
  error: { type: "command_result", ok: false, error: { code, reason, message, retryable: false } },
});

/** The request a typed word answers, or the refusal: one open plain approval, bound by its id. */
export function fakeChatApproval(
  t: FakeThread | undefined,
  frame: { readonly text: string; readonly chatApprovalBinding: { readonly requestId: string } },
  openIds: (t: FakeThread) => Set<string>,
): { readonly requestId: string; readonly outcome: "accept" | "decline" } | { readonly error: Refused } {
  if (!t) return refused("invalid_request", "thread_not_found", "No such thread.");
  const outcome = classifyChatApproval(frame.text);
  if (!outcome) return refused("invalid_request", "invalid_params", "Type an exact approval or denial word.");
  const open = openIds(t);
  const opened = t.lines.find((l) => l.type === "request.opened" && l.requestId === frame.chatApprovalBinding.requestId && open.has(l.requestId));
  if (open.size !== 1 || opened?.type !== "request.opened" || opened.kind !== "approval" || opened.computerUseApp !== undefined) {
    return refused("invalid_request", "invalid_request", "Approval card changed; tap the card to review.");
  }
  return { requestId: opened.requestId, outcome };
}
