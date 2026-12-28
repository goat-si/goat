// The two requests behind a chat's Google Workspace mark: which chats are marked, and a fresh look at one of them. Both go
// to this computer's own host, which takes them from its window and the owner's phone only.
import type { GoogleWorkspaceMark, GoogleWorkspaceMarkFinding, GoogleWorkspaceMarkReview, GoogleWorkspaceMarks } from "@goat2/contracts-rs";
import { connectorsRequest } from "../settings/connectors/connectorsStore.ts";

const PATH = "/api/connectors/google-workspace-marks";

/** Null: the host could not say, or is older than this. */
export async function readWorkspaceMarks(): Promise<readonly GoogleWorkspaceMark[] | null> {
  const answer = await connectorsRequest<GoogleWorkspaceMarks>(PATH);
  return answer.ok && Array.isArray(answer.body?.marks) ? answer.body.marks : null;
}

export type MarkAnswer =
  /** What the mark still says. Empty: the chat is no longer marked. */
  | { readonly kind: "findings"; readonly findings: readonly GoogleWorkspaceMarkFinding[] }
  /** Asked to clear something the chat really holds: nothing was cleared. */
  | { readonly kind: "kept"; readonly findings: readonly GoogleWorkspaceMarkFinding[] }
  | { readonly kind: "failed" };

/** Looks through the chat again. With `clear` it also takes those connectors off the mark. */
export async function reviewWorkspaceMark(threadId: string, clear: readonly string[] = [], acceptUnproven = false): Promise<MarkAnswer> {
  const answer = await connectorsRequest<GoogleWorkspaceMarkReview>(`${PATH}/review`, {
    threadId,
    ...(clear.length > 0 ? { clear } : {}),
    ...(acceptUnproven ? { acceptUnproven } : {}),
  });
  const findings = answer.body?.findings;
  if (!Array.isArray(findings)) return { kind: "failed" };
  return answer.ok ? { kind: "findings", findings } : { kind: "kept", findings };
}
