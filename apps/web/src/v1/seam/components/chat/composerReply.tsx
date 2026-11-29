// Seam (lane F, wp7 / message markdown): replaces v1 apps/web/src/components/chat/composerReply.tsx @916b5cc. No reply-to-response in GOAT 2 (v1 offers it only when the environment advertises replyToResponse). replyHolderIsHeld is v1's.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import type { EnvironmentId, ThreadId } from "@goat/contracts";

export function replyHolderIsHeld(
  threadId: ThreadId,
  holderThreadId: ThreadId,
  holderShell: { readonly deletedAt?: string | null | undefined } | null,
): boolean {
  return holderThreadId === threadId || (holderShell !== null && holderShell.deletedAt == null);
}

export function useReplyToResponseAvailable(_environmentId: EnvironmentId | null): boolean {
  return false;
}
