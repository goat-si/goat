// Seam (lane F, wp7 / Wave 3-3): replaces v1 apps/web/src/components/chat/composerReply.tsx @916b5cc.
// Enables Reply-to-Response when an environment is active and a live ComposerHandle is mounted in ComposerHandleContext.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import type { EnvironmentId, ThreadId } from "@goat/contracts";
import { useComposerHandleContext } from "../../composerHandleContext";

export function replyHolderIsHeld(
  threadId: ThreadId,
  holderThreadId: ThreadId,
  holderShell: { readonly deletedAt?: string | null | undefined } | null,
): boolean {
  return holderThreadId === threadId || (holderShell !== null && holderShell.deletedAt == null);
}

export function useReplyToResponseAvailable(environmentId: EnvironmentId | null): boolean {
  const composerRef = useComposerHandleContext();
  return environmentId !== null && Boolean(composerRef?.current);
}
