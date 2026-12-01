// P3-T: the side chat's entry points for GOAT 2's thread view (@v1/surfaces), on P3-W's right panel tabs (lifted v1
// rightPanelStore.ts, recorded adaptation: one "side-chat:<threadId>" tab per side chat). Adapted from v1
// components/sideChat/sideChatFromComposer.ts:8-15 (queueSideChatQuestion), ChatView.tsx:919-928 (sideChatAvailable,
// sideChatOpen, toggleSideChat) and the "sideChat.toggle" binding (packages/shared/src/keybindings.ts:180, mod+/ outside a
// focused terminal); composerTextIsLocal is v1 ChatComposer.tsx:3776-3785 over the lifted composerSideChatPresentation.ts.
// PRD part3/side-chat.md sections 5-8 (side chat tabs): a new side chat is start_thread {sideChatOf,
// title "Side N"} in a new tab; "/side q" asks q in a new tab; "/side", mod+/ and the header toggle go to the last viewed
// tab (v1 findSideChatThread over selectedSideChats), starting Side 1 when there is none; mod+alt+S starts one and focuses
// its composer; shift+Esc goes back to the main composer; closing a tab (its x, mod+W, the tab menu) archives the side
// chat, asking first when it has a conversation, with "Don't ask again". Listed in docs/PROVENANCE.md (P3-T side chat).
import type { ScopedThreadRef } from "@goat/contracts";
import { scopedThreadKey } from "@goat/client-runtime/environment";
import type { EnvironmentThreadShell } from "@goat/client-runtime/state/models";
import {
  matchesKeybindingShortcut,
  parseKeybindingShortcut,
} from "@goat/shared/keybindings";
import type { ThreadCard } from "@goat2/contracts-rs";
import { useEffect, useMemo } from "react";
import { create } from "zustand";
import { useStore } from "zustand";
import type { HostClient } from "../../../../host/client.ts";
import { useClient } from "../../../../host/HostProvider.tsx";
import { followUpModeOf } from "../../../../host/followUpMode.ts";
import { formatShortcutLabel, resolveShortcutCommand, shortcutLabelForCommand } from "../../../keybindings";
import { getKeyboardLayoutMap } from "../../../keyboardLayout";
import { isTerminalFocused } from "../../../lib/terminalFocus";
import { findSideChatThread, parseSideChatCommand } from "../../../components/sideChat/sideChat.logic";
import { useSideChatStore } from "../../../components/sideChat/sideChatStore";
import { composerSideChatIsLocal } from "../../../components/chat/composerSideChatPresentation";
import type { ChatComposerProps } from "../../../components/chat/ChatComposer";
import type { ComposerThreadDraftState } from "../../../composerDraftStore";
import {
  selectActiveRightPanel,
  selectActiveRightPanelSurface,
  sideChatSurfaceId,
  useRightPanelStore,
} from "../../../rightPanelStore";
import { rightPanelThreadRef } from "../rightPanel/V1ThreadRightPanel";
import { getResolvedKeybindings, hasBlockingShortcutOverlay, useResolvedKeybindings } from "../keybindingsStore";
import { cardShell } from "../sidebar/cardShell";
import {
  listSideChatThreads,
  nextSideChatTitle,
  retireSideChatCommand,
  sideChatHasMessages,
} from "./sideChatTabs";
import { clearSideChatStart, sideChatStartPending, startSideChat, useSideChatStarts } from "./sideChatStarts";
import { clearSideChatDrafts } from "./sideChatDrafts";

export { useSideChatDraft } from "./sideChatDrafts";

type Client = Pick<HostClient, "command" | "getSnapshot">;
type Cards = Readonly<Record<string, ThreadCard>>;

/** The main thread's ref: its right panel (P3-W) and the side chat store's keys. */
const refOf = (threadId: string): ScopedThreadRef => rightPanelThreadRef(threadId);
const sideKey = (threadId: string) => scopedThreadKey(refOf(threadId));

// Side chats this client archived by closing their tab, until their card says so (closing never waits for the card). An
// id is added only while its card still looks live and dropped by the first pass that sees the card archived, so the
// order of the archive reply and the archived card does not matter.
const retired = new Set<string>();

function sideChatShells(cards: Cards, parentId: string): EnvironmentThreadShell[] {
  const out: EnvironmentThreadShell[] = [];
  for (const card of Object.values(cards)) {
    if (card.sideChatOf !== parentId) continue;
    if (card.archivedAt !== null) retired.delete(card.id);
    if (retired.has(card.id)) continue;
    const shell = cardShell(card, cards);
    if (shell) out.push(shell);
  }
  return out;
}

/** The main thread's live side chats, oldest first (sideChatTabs.ts listSideChatThreads). */
export function liveSideChats(cards: Cards, parentId: string): EnvironmentThreadShell[] {
  return listSideChatThreads(sideChatShells(cards, parentId), refOf(parentId));
}

/**
 * Starts the next "Side N" of the main thread in a new tab, unless one is still starting (one in flight per main
 * thread, sideChatStarts.ts). A prompt waits for the side chat under its own key (v1 sideChatStore pendingPrompts, keyed
 * by the new side thread) and useSideChats asks it once the side chat's card is here; focus moves to its composer once
 * it shows. Returns whether it started.
 */
export function newSideChat(client: Client, parentId: string, options: { readonly prompt?: string; readonly focus?: boolean } = {}): boolean {
  const { cards } = client.getSnapshot().state;
  const parent = cards[parentId];
  if (!parent || parent.sideChatOf) return false;
  if (sideChatStartPending(useSideChatStarts.getState().byParent[parentId], cards)) return false;
  const title = nextSideChatTitle(liveSideChats(cards, parentId));
  return startSideChat(parentId, async () => {
    const created = await client.command({ type: "start_thread", kind: "user", title, sideChatOf: parentId });
    const threadId = created.ok ? created.value?.threadId : undefined;
    if (!threadId) return { ok: false, message: created.error?.message ?? "Could not start the side chat." };
    if (options.prompt) {
      asking.add(threadId);
      useSideChatStore.getState().setPendingPrompt(sideKey(threadId), options.prompt);
    }
    if (options.focus) focusRequests.add(threadId);
    useRightPanelStore.getState().openSideChat(refOf(parentId), { threadId, title });
    return { ok: true, threadId };
  });
}

/** Shows the main thread's last viewed side chat tab (else its newest live one), or starts Side 1 when it has none. */
export function showSideChat(client: Client, parentId: string): void {
  const { cards } = client.getSnapshot().state;
  const ref = refOf(parentId);
  const shells = liveSideChats(cards, parentId);
  const last = findSideChatThread(shells, ref, useSideChatStore.getState().selectedSideChats[sideKey(parentId)]);
  if (last) {
    useRightPanelStore.getState().openSideChat(ref, { threadId: last.id, title: last.title });
    return;
  }
  newSideChat(client, parentId);
}

/** v1 toggleSideChat: hides the panel while a side chat tab is shown, else shows the last one. */
export function toggleSideChat(client: Client, parentId: string): void {
  const store = useRightPanelStore.getState();
  if (selectActiveRightPanel(store.byThreadKey, refOf(parentId)) === "side-chat") store.close(refOf(parentId));
  else showSideChat(client, parentId);
}

// Closing: side chats being archived (a second close of the same tab does nothing), the confirm waiting for an answer,
// and an archive the host refused (shown until dismissed).
const closing = new Set<string>();
const CONFIRM_KEY = "goat2:side-chat:close-without-asking";
export const useSideChatClose = create<{
  readonly confirm: { readonly parentId: string; readonly threadIds: readonly string[] } | null;
  readonly error: { readonly parentId: string; readonly message: string } | null;
}>(() => ({ confirm: null, error: null }));

function closeWithoutAsking(): boolean {
  try { return globalThis.localStorage?.getItem(CONFIRM_KEY) === "1"; } catch { return false; }
}

function retire(client: Client, parentId: string, threadIds: readonly string[]): void {
  for (const threadId of threadIds) {
    if (closing.has(threadId)) continue;
    closing.add(threadId);
    void client.command(retireSideChatCommand(threadId)).then((result) => {
      closing.delete(threadId);
      if (!result.ok) {
        useSideChatClose.setState({ error: { parentId, message: result.error?.message ?? "Could not close the side chat." } });
        return;
      }
      // An archived card that came before this reply already took the side chat out of the live list.
      if (client.getSnapshot().state.cards[threadId]?.archivedAt == null) retired.add(threadId);
      clearSideChatDrafts([threadId]);
      useRightPanelStore.getState().closeSurface(refOf(parentId), sideChatSurfaceId(threadId));
    });
  }
}

/** Closes side chat tabs: archives each side chat, asking first when one has a conversation (unless told not to). */
export function closeSideChats(client: Client, parentId: string, threadIds: readonly string[]): void {
  const ids = threadIds.filter((id) => !closing.has(id));
  if (ids.length === 0) return;
  const snapshot = client.getSnapshot();
  const talked = ids.some((id) => sideChatHasMessages(
    snapshot.state.cards[id], snapshot.state.threads[id]?.lines, snapshot.outbox.some((entry) => entry.target.threadId === id)));
  if (talked && !closeWithoutAsking()) {
    useSideChatClose.setState({ confirm: { parentId, threadIds: ids } });
    return;
  }
  retire(client, parentId, ids);
}

/** The confirm's answer: close (and maybe stop asking), or keep the tabs. */
export function answerCloseSideChats(client: Client, close: boolean, dontAskAgain: boolean): void {
  const pending = useSideChatClose.getState().confirm;
  useSideChatClose.setState({ confirm: null });
  if (!pending || !close) return;
  if (dontAskAgain) {
    try { globalThis.localStorage?.setItem(CONFIRM_KEY, "1"); } catch { /* the choice lasts this session only */ }
  }
  retire(client, pending.parentId, pending.threadIds);
}

// The host client of the thread view, for v1 callers outside React (queueSideChatQuestion).
let boundClient: Client | null = null;

/** v1 queueSideChatQuestion: a question asks in a new side chat tab; no question shows the last one. */
export function openSideChat(threadId: string, prompt: string): void {
  if (boundClient === null) return;
  if (prompt === "") showSideChat(boundClient, threadId);
  else newSideChat(boundClient, threadId, { prompt });
}

/** Composer focus asked for a side chat that is still starting (mod+alt+S); its composer takes it once it shows. */
const focusRequests = new Set<string>();
export function takeComposerFocus(threadId: string): boolean {
  return focusRequests.delete(threadId);
}

// Side chats started with a "/side" question that is not asked yet (the question waits in v1 sideChatStore pendingPrompts
// under the side thread's key).
const asking = new Set<string>();

/**
 * Asks each waiting "/side" question once its side chat's card is here, under the side thread's follow-up rule
 * (host/followUpMode.ts). Runs on any client or store change, so it does not wait for the side chat's tab to be on
 * screen (only the active tab of the shown thread is mounted).
 */
function askWaitingQuestions(client: Pick<HostClient, "getSnapshot" | "sendMessage">): void {
  if (asking.size === 0) return;
  const { cards } = client.getSnapshot().state;
  for (const threadId of [...asking]) {
    const card = cards[threadId];
    if (!card) continue;
    asking.delete(threadId);
    const prompt = useSideChatStore.getState().takePendingPrompt(sideKey(threadId));
    if (prompt !== null) client.sendMessage({ threadId }, prompt, followUpModeOf(card));
  }
}

/**
 * The main thread's side chats for its view (ThreadMode): keeps one tab per live side chat (reload brings the live
 * ones back with the same names; archived ones lose their tab, archiving the main thread archives them all), and binds
 * the actions to the host client, and asks "/side" questions as their side chats arrive, for any main thread. A refused
 * start or close is the notice, until dismissed.
 */
export function useSideChats(parentId: string | null, cards: Cards) {
  const client = useClient();
  useEffect(() => {
    boundClient = client;
  }, [client]);
  useEffect(() => {
    const ask = () => askWaitingQuestions(client);
    ask();
    const offClient = client.subscribe(ask);
    const offStore = useSideChatStore.subscribe(ask);
    return () => { offClient(); offStore(); };
  }, [client]);
  // Only side chat cards matter: a key of their ids, titles and live state, so other card frames do nothing here.
  const key = useMemo(() => {
    if (parentId === null) return "";
    const parts: string[] = [];
    for (const card of Object.values(cards)) {
      if (card.sideChatOf === parentId) parts.push(card.id + "\u0000" + card.title + "\u0000" + (card.archivedAt ?? ""));
    }
    return parts.sort().join("\u0001");
  }, [cards, parentId]);
  useEffect(() => {
    if (parentId === null) return;
    const { cards: now } = client.getSnapshot().state;
    const live = liveSideChats(now, parentId);
    const liveIds = new Set<string>(live.map((shell) => shell.id));
    const gone = new Set<string>();
    for (const card of Object.values(now)) if (card.sideChatOf === parentId && !liveIds.has(card.id)) gone.add(card.id);
    useRightPanelStore.getState().reconcileSideChatSurfaces(
      refOf(parentId), live.map((shell) => ({ threadId: shell.id, title: shell.title })), gone);
  }, [client, parentId, key]);
  const start = useStore(useSideChatStarts, (state) => (parentId === null ? undefined : state.byParent[parentId]));
  const closeError = useStore(useSideChatClose, (state) => (state.error?.parentId === parentId ? state.error.message : null));
  const notice = start?.state === "failed" ? start.message : closeError;
  return useMemo(() => ({
    notice,
    dismissNotice: () => {
      if (parentId !== null && useSideChatStarts.getState().byParent[parentId]?.state === "failed") clearSideChatStart(parentId);
      useSideChatClose.setState({ error: null });
    },
    newSideChat: (options?: { readonly prompt?: string; readonly focus?: boolean }) => parentId !== null && newSideChat(client, parentId, options),
    showSideChat: () => { if (parentId !== null) showSideChat(client, parentId); },
    toggleSideChat: () => { if (parentId !== null) toggleSideChat(client, parentId); },
    closeSideChats: (threadIds: readonly string[]) => { if (parentId !== null) closeSideChats(client, parentId, threadIds); },
    /** The side chat shown in the main thread's panel, if a side chat tab is the active one. */
    activeSideChat: () => {
      if (parentId === null) return null;
      const surface = selectActiveRightPanelSurface(useRightPanelStore.getState().byThreadKey, refOf(parentId));
      return surface?.kind === "side-chat" && "threadId" in surface ? surface.threadId : null;
    },
  }), [client, parentId, notice]);
}

/** v1 useComposerSend.ts:800-818: "/side" or "/side <question>" typed in a main thread's composer, else null. */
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
 * v1 ChatComposer.tsx:3776-3785: whether the composer's text is a local command (here only "/side ..." in a thread that
 * offers a side chat). While a turn runs, such text keeps the plain Send button instead of Stop, since sending it
 * opens a side chat and never reaches the running turn.
 */
export function composerTextIsLocal(prompt: string, sideChatAvailable: boolean): boolean {
  const draft = goat2Draft(prompt);
  return composerSideChatIsLocal(prompt, sideChatAvailable, draft, draft, { props: GOAT2_COMPOSER_PROPS, selectedProvider: NO_FEEDBACK_PROVIDER });
}

/** Whether the thread's right panel shows one of its side chats (v1 ChatView.tsx:921-925). */
export function useSideChatOpen(threadId: string | null): boolean {
  return useStore(useRightPanelStore, (state) =>
    threadId !== null && selectActiveRightPanel(state.byThreadKey, refOf(threadId)) === "side-chat");
}

const NEW_SIDE_CHAT = parseKeybindingShortcut("mod+alt+s")!;

/**
 * The side chat keys (PRD part3/side-chat.md section 6): v1's sideChat.toggle (mod+/) and rightPanel.close (mod+W),
 * both not while a terminal has focus as in v1; the PRD's new side chat (mod+alt+S, free in v1) and focus main composer
 * (shift+Esc).
 */
export function sideChatKey(event: KeyboardEvent): "toggle" | "close" | "new" | "focus-main" | null {
  if (event.isComposing || event.keyCode === 229) return null;
  if (event.target instanceof Element && event.target.closest("[data-keybinding-capture]") !== null) return null;
  if (hasBlockingShortcutOverlay()) return null;
  if (event.key === "Escape" && event.shiftKey && !event.metaKey && !event.ctrlKey && !event.altKey) return "focus-main";
  const terminalFocus = isTerminalFocused();
  if (!terminalFocus && matchesKeybindingShortcut(event, NEW_SIDE_CHAT, navigator.platform, getKeyboardLayoutMap())) return "new";
  const command = resolveShortcutCommand(event, getResolvedKeybindings(), { context: { terminalFocus } });
  return command === "sideChat.toggle" ? "toggle" : command === "rightPanel.close" ? "close" : null;
}

export function getSideChatShortcutLabel(): string | null {
  return shortcutLabelForCommand(getResolvedKeybindings(), "sideChat.toggle");
}

export function useSideChatShortcutLabel(): string | null {
  return shortcutLabelForCommand(useResolvedKeybindings(), "sideChat.toggle");
}

export const sideChatShortcutLabel: string | null = getSideChatShortcutLabel();
export const newSideChatShortcutLabel: string = formatShortcutLabel(NEW_SIDE_CHAT);
