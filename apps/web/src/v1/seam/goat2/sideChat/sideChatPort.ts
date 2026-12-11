import { localizeHostError } from "../../../../i18n/hostErrors";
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
import type { ScopedThreadRef } from "@goat2/contracts";
import { scopedThreadKey } from "@goat2/client/scoped-refs";
import type { EnvironmentThreadShell } from "@goat2/client-runtime/state/models";
import { matchesKeybindingShortcut } from "@goat2/shared/keybindings";
import { parseKeybindingShortcut } from "@goat2/client/keybinding-shortcut";
import type { ComposerContextRecord, ThreadCard } from "@goat2/contracts-rs";
import { useEffect } from "react";
import { create } from "zustand";
import type { HostClient } from "../../../../host/client.ts";
import { useClient } from "../../../../host/HostProvider.tsx";
import { threadKey } from "../../../../host/threadIdentity.ts";
import { followUpModeOf } from "../../../../host/followUpMode.ts";
import { remoteThreadContextUnsupportedError } from "../../../../host/remoteThreadContextCapability.ts";
import { getWebLocale, webT } from "../../../../i18n/index.ts";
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
  selectThreadRightPanelState,
  sideChatSurfaceId,
  useRightPanelStore,
} from "../../../rightPanelStore";
import { toastManager } from "../../../components/ui/toast";
import { rightPanelThreadRef } from "../rightPanel/rightPanelControls.ts";
import { getResolvedKeybindings, hasBlockingShortcutOverlay, useResolvedKeybindings } from "../keybindingsStore";
import { cardShell } from "../sidebar/cardShell";
import {
  listSideChatThreads,
  nextSideChatTitle,
  permanentSideChatLabels,
  restoreSideChatCommand,
  retireSideChatCommand,
  sideChatHasMessages,
  sideChatNumber,
} from "./sideChatTabs";
import { clearSideChatStart, sideChatStartPending, startSideChat, useSideChatStarts } from "./sideChatStarts";
import { clearSideChatDrafts, setSideChatDraft } from "./sideChatDrafts";

export { useSideChatDraft } from "./sideChatDrafts";

type Client = Pick<HostClient, "command" | "getSnapshot"> & Partial<Pick<HostClient, "remoteSideChatFork">>;
type Cards = Readonly<Record<string, ThreadCard>>;

/**
 * The cards as the side chat code sees them for one main thread. A main thread on another machine is known by its
 * machine-scoped key (the cards map's key, as its right panel is), so its machine's cards are seen by their keys too,
 * with sideChatOf naming the parent's key: everything below then compares ids as it does for a local thread. A local
 * main thread sees this machine's cards only.
 */
export function sideChatCards(cards: Cards, parentId: string): Cards {
  const machine = cards[parentId]?.machine;
  const scoped: Record<string, ThreadCard> = {};
  if (!machine) {
    // A local main thread: only this machine's cards (a remote side chat whose parent has the same raw id is not one).
    for (const [key, card] of Object.entries(cards)) if (!card.machine) scoped[key] = card;
    return scoped;
  }
  for (const [key, card] of Object.entries(cards)) {
    if (card.machine?.nodeId !== machine.nodeId) continue;
    const { machine: _machine, ...rest } = card;
    scoped[key] = { ...rest, id: key, ...(card.sideChatOf ? { sideChatOf: threadKey(card.sideChatOf, card.machine) } : {}) };
  }
  return scoped;
}

/** The main thread's ref: its right panel (P3-W) and the side chat store's keys. */
const refOf = (threadId: string): ScopedThreadRef => rightPanelThreadRef(threadId);
const sideKey = (threadId: string) => scopedThreadKey(refOf(threadId));

// Side chats this client archived by closing their tab, until their card says so (closing never waits for the card). An
// id is added only while its card still looks live and dropped by the first pass that sees the card archived, so the
// order of the archive reply and the archived card does not matter.
const retired = new Set<string>();

// Remembers each side chat's permanent "Side N" tab label so a later host auto-title never overwrites the tab label.
const rememberedTabTitles = new Map<string, string>();

/** Pure read-only variant of permanent "Side N" labels (safe to call during render without mutating module state). */
export function readPermanentSideChatLabels(allCards: Cards, parentId: string): Map<string, string> {
  const cards = sideChatCards(allCards, parentId);
  const merged = new Map<string, string>(rememberedTabTitles);
  const existing = selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, refOf(parentId)).surfaces;
  for (const surface of existing) {
    if (surface.kind === "side-chat" && "threadId" in surface && sideChatNumber(surface.title) !== null) {
      merged.set(surface.threadId, surface.title);
    }
  }
  return permanentSideChatLabels(cards, parentId, merged);
}

/** Single shared permanent "Side N" label resolver for tabs, Undo toasts, and side-chat commands. */
export function resolvePermanentSideChatLabels(cards: Cards, parentId: string): Map<string, string> {
  const labels = readPermanentSideChatLabels(cards, parentId);
  for (const [id, label] of labels) rememberedTabTitles.set(id, label);
  return labels;
}

function resolvePermanentLabels(cards: Cards, parentId: string): Map<string, string> {
  return resolvePermanentSideChatLabels(cards, parentId);
}

function permanentLabelFor(allCards: Cards, parentId: string, threadId: string): string {
  const labels = resolvePermanentLabels(allCards, parentId);
  const cards = sideChatCards(allCards, parentId);
  const fromLabels = labels.get(threadId);
  if (fromLabels) return fromLabels;
  const remembered = rememberedTabTitles.get(threadId);
  if (remembered) return remembered;
  const cardTitle = cards[threadId]?.title;
  if (cardTitle && sideChatNumber(cardTitle) !== null) return cardTitle;
  return webT("sideChat.label");
}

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
  return listSideChatThreads(sideChatShells(sideChatCards(cards, parentId), parentId), refOf(parentId));
}

/**
 * Starts the next "Side N" of the main thread in a new tab, unless one is still starting (one in flight per main
 * thread, sideChatStarts.ts). A prompt waits for the side chat under its own key (v1 sideChatStore pendingPrompts, keyed
 * by the new side thread) and useSideChats asks it once the side chat's card is here; focus moves to its composer once
 * it shows. Returns whether it started.
 */
export function newSideChat(
  client: Client,
  parentId: string,
  options: {
    readonly prompt?: string;
    readonly contextRecords?: ReadonlyArray<ComposerContextRecord>;
    readonly focus?: boolean;
  } = {},
): boolean {
  const { cards } = client.getSnapshot().state;
  const parent = cards[parentId];
  if (!parent || parent.sideChatOf) return false;
  if (sideChatStartPending(useSideChatStarts.getState().byParent[parentId], sideChatCards(cards, parentId))) return false;
  // A thread on another machine: its side chat starts there, next to it (GOAT 1 SideChatSurface.tsx:92-105 creates it
  // in the parent's environment), when this host forwards the start (host_status remoteSideChatFork).
  const machine = parent.machine ?? null;
  if (machine && client.remoteSideChatFork?.() !== true) {
    return startSideChat(parentId, async () => ({
      ok: false,
      message: webT("sideChat.remoteUpdateNeeded", { machine: machine.name || machine.nodeId }),
    }));
  }
  const labels = resolvePermanentLabels(cards, parentId);
  // Count ALL sibling side chats (including archived ones) so closing Side 1 never creates a duplicate Side 1.
  const allSiblings = Array.from(labels.values(), (title) => ({ title }));
  const title = nextSideChatTitle(allSiblings);
  const pendingContextRecords =
    options.contextRecords && options.contextRecords.length > 0
      ? [...options.contextRecords]
      : undefined;
  return startSideChat(parentId, async () => {
    const created = await client.command(machine
      ? { type: "start_thread", kind: "user", title, sideChatOf: parent.id, machine }
      : { type: "start_thread", kind: "user", title, sideChatOf: parentId });
    // The machine's own id comes back: the side chat is known here by its machine-scoped key.
    const threadId = created.ok && created.value?.threadId ? threadKey(created.value.threadId, machine) : undefined;
    if (!threadId) return { ok: false, message: created.error?.message ?? webT("sideChat.startFailed") };
    rememberedTabTitles.set(threadId, title);
    if (options.prompt) {
      asking.add(threadId);
      if (pendingContextRecords) {
        askingContextRecords.set(threadId, pendingContextRecords);
      } else {
        askingContextRecords.delete(threadId);
      }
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
    const title = permanentLabelFor(cards, parentId, last.id);
    useRightPanelStore.getState().openSideChat(ref, { threadId: last.id, title });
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

// Closing: side chats currently being archived (a second close of the same tab does nothing; Undo awaits the
// in-flight archive before sending archived:false), plus any host refusal error until dismissed.
const closing = new Map<string, Promise<void>>();
export const SIDE_CHAT_ARCHIVE_UNDO_TIMEOUT_MS = 5000;
export const useSideChatClose = create<{
  readonly confirm: { readonly parentId: string; readonly threadIds: readonly string[] } | null;
  readonly error: { readonly parentId: string; readonly message: string } | null;
}>(() => ({ confirm: null, error: null }));

interface SideChatArchiveEntry {
  readonly threadId: string;
  readonly title: string;
}

/** Unarchives and reopens archived side chat(s) cleanly (used by the 5s Undo toast and the archived drawer). */
export async function restoreSideChats(
  client: Client,
  parentId: string,
  entries: readonly SideChatArchiveEntry[],
): Promise<boolean> {
  let allOk = true;
  for (const { threadId, title } of entries) {
    const inFlight = closing.get(threadId);
    if (inFlight) await inFlight;
    retired.delete(threadId);
    const result = await client.command(restoreSideChatCommand(threadId));
    if (!result.ok) {
      allOk = false;
      useSideChatClose.setState({
        error: { parentId, message: (result.error?.message ? localizeHostError(result.error.message) : null) ?? webT("sideChat.restoreFailed") },
      });
      continue;
    }
    if (sideChatNumber(title) !== null) rememberedTabTitles.set(threadId, title);
    useRightPanelStore.getState().openSideChat(refOf(parentId), { threadId, title });
  }
  return allOk;
}

/** Unarchives and reopens a single archived side chat by id. */
export function restoreSideChat(
  client: Client,
  parentId: string,
  threadId: string,
  label?: string,
): Promise<boolean> {
  const title = label ?? permanentLabelFor(client.getSnapshot().state.cards, parentId, threadId);
  return restoreSideChats(client, parentId, [{ threadId, title }]);
}

function retire(client: Client, parentId: string, entries: readonly SideChatArchiveEntry[]): void {
  const firstEntry = entries[0];
  if (!firstEntry) return;
  const number = sideChatNumber(firstEntry.title);
  const displayTitle = number === null ? firstEntry.title : webT("sideChat.numbered", { number });
  const toastTitle =
    entries.length === 1
      ? webT("sideChat.toast.archivedOne", { title: displayTitle })
      : webT("sideChat.toast.archivedMany", { count: entries.length });
  let undone = false;
  const toastId = toastManager.add({
    title: toastTitle,
    timeout: SIDE_CHAT_ARCHIVE_UNDO_TIMEOUT_MS,
    actionProps: {
      children: webT("sideChat.toast.undo"),
      onClick: () => {
        if (undone) return;
        undone = true;
        toastManager.close(toastId);
        void restoreSideChats(client, parentId, entries);
      },
    },
  });

  let settledCount = 0;
  let failedCount = 0;
  for (const { threadId } of entries) {
    if (closing.has(threadId)) continue;
    // Cancel any unsent deferred /side question immediately so a late card cannot dispatch it while archiving.
    asking.delete(threadId);
    askingContextRecords.delete(threadId);
    useSideChatStore.getState().takePendingPrompt(sideKey(threadId));
    const task = client.command(retireSideChatCommand(threadId)).then((result) => {
      closing.delete(threadId);
      settledCount += 1;
      if (!result.ok) {
        failedCount += 1;
        useSideChatClose.setState({ error: { parentId, message: (result.error?.message ? localizeHostError(result.error.message) : null) ?? webT("sideChat.closeFailed") } });
        if (settledCount === entries.length && failedCount === entries.length) {
          toastManager.close(toastId);
        }
        return;
      }
      if (undone) return;
      // An archived card that came before this reply already took the side chat out of the live list.
      if (client.getSnapshot().state.cards[threadId]?.archivedAt == null) retired.add(threadId);
      clearSideChatDrafts([threadId]);
      useRightPanelStore.getState().closeSurface(refOf(parentId), sideChatSurfaceId(threadId));
    });
    closing.set(threadId, task);
  }
}

/**
 * Closes side chat tabs immediately (no confirmation modal):
 * - Empty tabs (never talked to, no messages or queued outbox input) delete the empty host thread quietly without archiving or popping a toast.
 * - Talked-to side chats archive immediately with a 5s Undo toast.
 */
export function closeSideChats(client: Client, parentId: string, threadIds: readonly string[]): void {
  const ids = threadIds.filter((id) => !closing.has(id));
  if (ids.length === 0) return;
  const snapshot = client.getSnapshot();
  const { cards, threads } = snapshot.state;
  const outbox = snapshot.outbox ?? [];
  const talkedToEntries: SideChatArchiveEntry[] = [];
  const emptyIds: string[] = [];
  for (const threadId of ids) {
    // An outbox entry names a remote side chat by its own id and machine; the tab knows it by its key.
    const unsent =
      asking.has(threadId) ||
      outbox.some((entry) => entry.target.threadId !== undefined && threadKey(entry.target.threadId, entry.target.machine) === threadId);
    if (sideChatHasMessages(cards[threadId], threads?.[threadId]?.lines, unsent)) {
      talkedToEntries.push({
        threadId,
        title: permanentLabelFor(cards, parentId, threadId),
      });
    } else {
      emptyIds.push(threadId);
    }
  }
  if (emptyIds.length > 0) {
    clearSideChatDrafts(emptyIds);
    for (const threadId of emptyIds) {
      asking.delete(threadId);
      askingContextRecords.delete(threadId);
      useSideChatStore.getState().takePendingPrompt(sideKey(threadId));
      retired.add(threadId);
      useRightPanelStore.getState().closeSurface(refOf(parentId), sideChatSurfaceId(threadId));
      const task = client
        .command({ type: "delete_thread", threadId })
        .then((result) => {
          closing.delete(threadId);
          if (!result.ok) {
            // If the host could not delete the empty thread, keep it retired locally and let reconciliation settle.
            return;
          }
          retired.delete(threadId);
        })
        .catch(() => {
          closing.delete(threadId);
        });
      closing.set(threadId, task);
    }
  }
  if (talkedToEntries.length > 0) {
    retire(client, parentId, talkedToEntries);
  }
}

/** Kept as a no-op compatibility helper; closing side chats no longer opens a confirmation modal. */
export function answerCloseSideChats(_client: Client, _close: boolean, _dontAskAgain: boolean): void {
  useSideChatClose.setState({ confirm: null });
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
// under the side thread's key; its structured contextRecords wait here in memory until sent).
const asking = new Set<string>();
const askingContextRecords = new Map<string, ReadonlyArray<ComposerContextRecord>>();

/**
 * Asks each waiting "/side" question once its side chat's card is here, under the side thread's follow-up rule
 * (host/followUpMode.ts). Runs on any client or store change, so it does not wait for the side chat's tab to be on
 * screen (only the active tab of the shown thread is mounted).
 */
export function askWaitingQuestions(
  client: Pick<HostClient, "getSnapshot" | "sendMessage"> & {
    readonly getRemoteThreadContextSupported?: () => boolean | null;
  },
): void {
  if (asking.size === 0) return;
  const { cards } = client.getSnapshot().state;
  for (const threadId of [...asking]) {
    if (closing.has(threadId) || retired.has(threadId)) {
      asking.delete(threadId);
      askingContextRecords.delete(threadId);
      useSideChatStore.getState().takePendingPrompt(sideKey(threadId));
      continue;
    }
    const card = cards[threadId];
    if (!card) continue;
    asking.delete(threadId);
    const contextRecords = askingContextRecords.get(threadId);
    askingContextRecords.delete(threadId);
    const prompt = useSideChatStore.getState().takePendingPrompt(sideKey(threadId));
    if (prompt !== null) {
      const unsupportedRemote = remoteThreadContextUnsupportedError(
        contextRecords ?? [],
        client.getRemoteThreadContextSupported?.() ?? null,
        getWebLocale(),
      );
      if (unsupportedRemote) {
        // Keep the user's prompt recoverable in the side chat composer and surface the notice instead of sending to a legacy host.
        setSideChatDraft(threadId, prompt);
        if (card.sideChatOf) {
          useSideChatClose.setState({ error: { parentId: threadKey(card.sideChatOf, card.machine), message: unsupportedRemote } });
        }
        continue;
      }
      // A side chat on another machine is asked there: its own id and machine (the outbox target), never its key.
      client.sendMessage(
        { threadId: card.id, ...(card.machine ? { machine: card.machine } : {}) },
        prompt,
        followUpModeOf(card),
        undefined,
        contextRecords && contextRecords.length > 0 ? contextRecords : undefined,
      );
    }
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
  const key = (() => {
    if (parentId === null) return "";
    const parts: string[] = [];
    for (const card of Object.values(sideChatCards(cards, parentId))) {
      if (card.sideChatOf === parentId) parts.push(card.id + "\u0000" + card.title + "\u0000" + (card.archivedAt ?? ""));
    }
    return parts.sort().join("\u0001");
  })();
  useEffect(() => {
    if (parentId === null) return;
    const { cards: now } = client.getSnapshot().state;
    const live = liveSideChats(now, parentId);
    const labels = resolvePermanentLabels(now, parentId);
    const liveIds = new Set<string>(live.map((shell) => shell.id));
    const gone = new Set<string>();
    for (const card of Object.values(sideChatCards(now, parentId))) if (card.sideChatOf === parentId && !liveIds.has(card.id)) gone.add(card.id);
    useRightPanelStore.getState().reconcileSideChatSurfaces(
      refOf(parentId), live.map((shell) => ({ threadId: shell.id, title: labels.get(shell.id) ?? shell.title })), gone);
  }, [client, parentId, key]);
  const start = useSideChatStarts((state) => (parentId === null ? undefined : state.byParent[parentId]));
  const closeError = useSideChatClose((state) => (state.error?.parentId === parentId ? state.error.message : null));
  const notice = start?.state === "failed" ? start.message : closeError;
  return ({
    notice,
    dismissNotice: () => {
      if (parentId !== null && useSideChatStarts.getState().byParent[parentId]?.state === "failed") clearSideChatStart(parentId);
      useSideChatClose.setState({ error: null });
    },
    newSideChat: (options?: {
      readonly prompt?: string;
      readonly contextRecords?: ReadonlyArray<ComposerContextRecord>;
      readonly focus?: boolean;
    }) => parentId !== null && newSideChat(client, parentId, options),
    showSideChat: () => { if (parentId !== null) showSideChat(client, parentId); },
    toggleSideChat: () => { if (parentId !== null) toggleSideChat(client, parentId); },
    closeSideChats: (threadIds: readonly string[]) => { if (parentId !== null) closeSideChats(client, parentId, threadIds); },
    /** The side chat shown in the main thread's panel, if a side chat tab is the active one. */
    activeSideChat: () => {
      if (parentId === null) return null;
      const surface = selectActiveRightPanelSurface(useRightPanelStore.getState().byThreadKey, refOf(parentId));
      return surface?.kind === "side-chat" && "threadId" in surface ? surface.threadId : null;
    },
  });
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
  return useRightPanelStore((state) =>
    threadId !== null && selectActiveRightPanel(state.byThreadKey, refOf(threadId)) === "side-chat");
}

const NEW_SIDE_CHAT = (() => {
  const shortcut = parseKeybindingShortcut("mod+alt+s");
  if (shortcut === null) throw new Error("The new side chat shortcut (mod+alt+s) does not parse.");
  return shortcut;
})();

/**
 * The side chat keys (PRD part3/side-chat.md section 6): v1's sideChat.toggle (mod+/) and rightPanel.close (mod+W),
 * both not while a terminal has focus as in v1; the PRD's new side chat (mod+alt+S, free in v1) and focus main composer
 * (shift+Esc).
 */
export function sideChatKey(event: KeyboardEvent): "toggle" | "close" | "new" | "focus-main" | null {
  if (!event.metaKey && !event.ctrlKey && (event.isComposing || event.keyCode === 229)) return null;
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
