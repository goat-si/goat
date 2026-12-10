// A side chat uses its host-scoped thread key in the same durable composer store as the main chat.
// Explicit tab closure discards its draft only after the corresponding host operation succeeds.
import { clearComposerDraft, setComposerDraftText, useComposerDraft } from "../composer/composerDraftStore.ts";

export const setSideChatDraft = setComposerDraftText;

export function clearSideChatDrafts(threadIds: readonly string[]): void {
  for (const threadId of threadIds) clearComposerDraft(threadId);
}

export function useSideChatDraft(threadId: string | null): readonly [string, (update: string | ((current: string) => string)) => void] {
  const { text, setText } = useComposerDraft(threadId);
  return [text, setText];
}
