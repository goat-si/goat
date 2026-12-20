// A side chat uses its host-scoped thread key in the same durable composer store as the main chat.
// Explicit tab closure discards its draft only after the corresponding host operation succeeds.
import { clearComposerDraft, composerDraftKeyForThread, setComposerDraftText, useComposerDraft } from "../composer/composerDraftStore.ts";

export function setSideChatDraft(threadId: string, update: string | ((current: string) => string)): void {
  setComposerDraftText(composerDraftKeyForThread(threadId), update);
}

export function clearSideChatDrafts(threadIds: readonly string[]): void {
  for (const threadId of threadIds) clearComposerDraft(composerDraftKeyForThread(threadId));
}

export function useSideChatDraft(threadId: string | null): readonly [string, (update: string | ((current: string) => string)) => void] {
  const { text, setText } = useComposerDraft(threadId === null ? null : composerDraftKeyForThread(threadId));
  return [text, setText];
}
