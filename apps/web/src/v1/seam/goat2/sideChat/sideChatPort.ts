// P3-T wp5b: the side chat's entry points for GOAT 2's thread view (@v1/surfaces). Adapted from v1
// components/sideChat/sideChatFromComposer.ts:8-15 (queueSideChatQuestion), ChatView.tsx:919-928 (sideChatAvailable,
// sideChatOpen, toggleSideChat) and the "sideChat.toggle" binding (packages/shared/src/keybindings.ts:180, mod+/ outside a
// focused terminal), on the side-chat surface of the right-panel seam (seam/rightPanelStore.ts) that P3-W's tab frame
// adopts; composerTextIsLocal is v1 ChatComposer.tsx:3776-3785 over the lifted composerSideChatPresentation.ts.
// Listed in docs/PROVENANCE.md (P3-T side chat).
import { ThreadId, type ScopedThreadRef } from "@goat/contracts";
import { scopeThreadRef, scopedThreadKey } from "@goat/client-runtime/environment";
import { DEFAULT_RESOLVED_KEYBINDINGS } from "@goat/shared/keybindings";
import { useStore } from "zustand";
import { resolveShortcutCommand, shortcutLabelForCommand } from "../../../keybindings";
import { isTerminalFocused } from "../../../lib/terminalFocus";
import { parseSideChatCommand } from "../../../components/sideChat/sideChat.logic";
import { useSideChatStore } from "../../../components/sideChat/sideChatStore";
import { composerSideChatIsLocal } from "../../../components/chat/composerSideChatPresentation";
import type { ChatComposerProps } from "../../../components/chat/ChatComposer";
import type { ComposerThreadDraftState } from "../../../composerDraftStore";
import { selectActiveRightPanel, useRightPanelStore } from "../../../rightPanelStore";
import { GOAT2_ENVIRONMENT_ID } from "../environment";

const refOf = (threadId: string): ScopedThreadRef => scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make(threadId));

/** v1 queueSideChatQuestion: opens the thread's side chat tab with `prompt` waiting to be asked there. */
export function openSideChat(threadId: string, prompt: string): void {
  const ref = refOf(threadId);
  if (prompt !== "") useSideChatStore.getState().setPendingPrompt(scopedThreadKey(ref), prompt);
  useRightPanelStore.getState().open(ref, "side-chat");
}

/** v1 useComposerSend.ts:800-818: `/side …` typed in a main thread's composer opens the side chat instead of sending. */
export function sideChatCommand(text: string): { readonly prompt: string } | null {
  return parseSideChatCommand(text.trim());
}

// GOAT 2's composer offers none of v1's other local commands (no /usage-limits handler, no /fork, no Codex /feedback),
// carries no attachments or contexts, and asks no question in the composer itself (the dock answers those).
const GOAT2_COMPOSER_PROPS: ChatComposerProps = {
  multipleModelSelections: null,
  onUsageLimitsCommand: undefined,
  forkCommand: undefined,
  activePendingProgress: null,
  editingQueuedAttachments: null,
};
const NO_FEEDBACK_PROVIDER = "";

function goat2Draft(prompt: string): ComposerThreadDraftState {
  return {
    prompt, images: [], files: [], nonPersistedImageIds: [], persistedAttachments: [], terminalContexts: [],
    previewAnnotations: [], reviewComments: [], threadContexts: [], replyTo: null, previewTabs: [],
    modelSelectionByProvider: {}, activeProvider: null, runtimeMode: null, interactionMode: null,
  };
}

/**
 * v1 ChatComposer.tsx:3776-3785: whether the composer's text is a local command (here only `/side …` in a thread that
 * offers a side chat). While a turn runs, such text keeps the plain Send button instead of Stop, since sending it
 * opens the side chat and never reaches the running turn.
 */
export function composerTextIsLocal(prompt: string, sideChatAvailable: boolean): boolean {
  const draft = goat2Draft(prompt);
  return composerSideChatIsLocal(prompt, sideChatAvailable, draft, draft, { props: GOAT2_COMPOSER_PROPS, selectedProvider: NO_FEEDBACK_PROVIDER });
}

export function toggleSideChat(threadId: string): void {
  useRightPanelStore.getState().toggle(refOf(threadId), "side-chat");
}

/** Whether the thread's right panel shows its side chat (v1 ChatView.tsx:921-925). */
export function useSideChatOpen(threadId: string | null): boolean {
  return useStore(useRightPanelStore, (state) =>
    threadId !== null && selectActiveRightPanel(state.byThreadKey, refOf(threadId)) === "side-chat");
}

/** v1's "sideChat.toggle" binding (mod+/, not while a terminal has focus). */
export function isSideChatToggleShortcut(event: KeyboardEvent): boolean {
  return resolveShortcutCommand(event, DEFAULT_RESOLVED_KEYBINDINGS, { context: { terminalFocus: isTerminalFocused() } }) === "sideChat.toggle";
}

export const sideChatShortcutLabel: string | null = shortcutLabelForCommand(DEFAULT_RESOLVED_KEYBINDINGS, "sideChat.toggle");
