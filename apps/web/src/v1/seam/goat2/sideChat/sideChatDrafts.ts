import { pruneDraftChips, type ComposerDraftChips } from "../composer/composerDraftChips.ts";
// P3-T: each side chat's unsent composer text, kept per side thread id outside its tab. Only the active tab is mounted
// (P3-W renders the active surface only), so a side chat's column unmounts when another tab is shown; its draft waits
// here until the tab shows again. Sending empties it, and this client closing the tab (archiving the side chat) drops it;
// a side chat archived another way (its main thread's cascade, another client) keeps its draft in memory.
// Listed in docs/PROVENANCE.md (P3-T side chat).
import { create } from "zustand";
import { useStore } from "zustand";

export const useSideChatDrafts = create<{ readonly byThread: Readonly<Record<string, string>> }>(() => ({ byThread: {} }));

export type DraftUpdate = string | ((current: string) => string);

/** Sets a side chat's draft; an empty text removes it. */
export function setSideChatDraft(threadId: string, update: DraftUpdate): void {
  useSideChatDrafts.setState((state) => {
    const current = state.byThread[threadId] ?? "";
    const next = typeof update === "function" ? update(current) : update;
    if (next === current) return state;
    if (next === "") useSideDraftChips.setState((chips) => { const byThread = { ...chips.byThread }; delete byThread[threadId]; return { byThread }; });
    const { [threadId]: _old, ...rest } = state.byThread;
    return { byThread: next === "" ? rest : { ...rest, [threadId]: next } };
  });
}

/** Drops the drafts of side chats whose tabs closed. */
export function clearSideChatDrafts(threadIds: readonly string[]): void {
  for (const threadId of threadIds) {
    setSideChatDraft(threadId, "");
    useSideDraftChips.setState((state) => { const byThread = { ...state.byThread }; delete byThread[threadId]; return { byThread }; });
  }
}

/** The draft of one side chat (null: none, as for a main thread's column) and its setter. */
export function useSideChatDraft(threadId: string | null): readonly [string, (update: DraftUpdate) => void] {
  const draft = useStore(useSideChatDrafts, (state) => (threadId === null ? "" : state.byThread[threadId] ?? ""));
  return [draft, (update) => { if (threadId !== null) setSideChatDraft(threadId, update); }];
}

const useSideDraftChips = create<{ byThread: Record<string, ComposerDraftChips> }>(() => ({ byThread: {} }));
export function useSideChatDraftChips(threadId: string | null): ComposerDraftChips | undefined {
  return useSideDraftChips((state) => threadId ? state.byThread[threadId] : undefined);
}
export function setSideChatDraftChips(threadId: string, text: string, chips: ComposerDraftChips): void {
  useSideDraftChips.setState((state) => ({ byThread: { ...state.byThread, [threadId]: pruneDraftChips(text, chips) } }));
}
