import { beginNewThreadDraft } from "../newThreadDraft.ts";
import { usePendingProjectCard } from "./usePendingProjectCard.ts";
import { useLatestRef } from "../lib/useLatest.ts";
import { useWindowListener } from "../hooks/useGlobalListener.ts";
import { localizeHostError } from "../i18n/hostErrors";
import { effectiveThreadCwd, effectiveWritableThreadCwd } from "../host/threadCwd.ts";
import { forgetInferredThreadKey, isInferredThreadKey, markInferredThreadKey } from "./inferredThreadKeys.ts";
import { useLocalNodeId } from "../fleet/fleetSnapshot.ts";
// Thread mode (T0 1N65-1, T1 1NEM-1, T4 1OXX-1). The boards were redrawn from GOAT v1 code
// (origin/dev 916b5ccc: Sidebar Activity view, ChatHeader, MessagesTimeline, TimelineWorkGroupRows, WorkLog,
// TurnFoldLabel, ChatComposer/ComposerSurface, QueuedRunsControl), so the generated parts carry v1's
// resolved look; this file maps GOAT 2 data onto them.
import { Suspense, useEffect, useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { useThreadFindShortcut } from "./threadFindShortcut.ts";
import * as P from "../paper/parts.tsx";
import { ThreadFrame } from "./ThreadFrame.tsx";
import { RAIL_WIDTH, SharedTitlebarControls, useTitlebarLeftLayout } from "../shell/TopBar.tsx";
import { useCardsSelector, useClient, useHostSelector } from "../host/HostProvider.tsx";
import { keyMachine, resolveLauncherOwnerKey, resolveThreadOpenKey, THREAD_LINK_AMBIGUOUS, threadKey, threadKeyNodeId, threadKeyParts } from "../host/threadIdentity.ts";
import { confirmDialog, getThreadConfirmations, isConfirmDialogActive, openCommandPalette, SidebarResizeHandle, useSidebarActivityShortcutLabel, useSidebarActivityToggle, useThreadRightPanel, useThreadSidebarWidth, useThreadTerminalDrawer, V1Boundary, V1ThreadRightPanel, V1ThreadTerminal, shortcutActionToast, pushSidebarUndo, notifyDeleteReceiptsChanged, showThreadDeletedUndoToast } from "../surfaces.ts";
import { NewThreadCanvas, NewThreadDetailsToggle, prepareThreadShells, SidebarOrganizeProvider, sideChat, ThreadHeaderBreadcrumb, ThreadSidebarHeader, V1AgentsDetailsSection, V1SideChatCloseConfirm, V1SideChatSurface, V1SideChatToggle, V1StartedThreadCanvas, V1StartedThreadDetailsProvider, V1ThreadDetailsPopover } from "../surfaces.threads.ts";
import type { ComposerContextRecord } from "@goat2/contracts-rs";
import { useProviderEntries } from "../providers/context.tsx";
import { useHostProjects } from "../host/useHostProjects.ts";
import { threadProjectLabel } from "./threadProject.ts";
import type { ThreadCard } from "../host/wire.ts";
import { threadScopedCardsEqual } from "./threadScopedCards.ts";
import { listCardOf, marksOf } from "./listCards.ts";
export { listCardsOf } from "./listCards.ts";
import { cardsSettled } from "../host/store.ts";
import { SETTINGS_COMPUTER_USE_PATH, SETTINGS_PROJECTS_PATH } from "../settings/SettingsMode.tsx";
import { readShowBotConversationsInThreads, useShowBotConversationsInThreads } from "../settings/bot/botThreadsVisibility.ts";
import { BotCodingFold } from "./BotCodingFold.tsx";
import { useBotCodingFoldKeys } from "./useBotCodingFoldKeys.ts";
import { cloudRefOfRow, cloudRowKey } from "../ui-state/rowPlace.ts";
import { isNewChatOpen, panelKeyOf, type UiState } from "../ui-state/uiState.ts";
import { CloudBreadcrumbSlot, CloudPageButtonSlot, CloudThreadSlot } from "../cloud-agents/CloudSlots.tsx";
import { cloudSessionPlace } from "../cloud-agents/openCloudSession.ts";
import { JobMissionControlSlot, jobPullRequestSource } from "../external-jobs/jobSlots.tsx";
import { jobIdOfCard } from "../external-jobs/model.ts";
import { useKnownJob } from "../external-jobs/jobsStore.ts";
import { RootErrorBoundary } from "../components/RootErrorBoundary.tsx";
import { replaceNextThreadRedirect } from "../ui-state/history.ts";
import { isImeComposingEvent } from "../ui-state/ime.ts";
import { useNeedsYouCount } from "../requests/inboxCountFeed.ts";
import { markThreadsRead } from "./markThreadsRead.ts";
import { ReadVisits, type ReadPosition } from "./readState.ts";
import {
  getManualUnreadThreadIds,
  isThreadManuallyUnread,
  markThreadUnread,
  readByPerson,
  useAttendedRead,
  useManualUnreadThreads,
} from "./useReadBaselines.ts";
import { runWithThreadConfirmation } from "./threadConfirmations.ts";
import { useSidebarSyncStatus } from "./sidebarSyncStatus.ts";
import { askText, NEW_THREAD_COMPOSER, useMainComposer } from "./mainComposer.ts";
import { useAgentsSelect } from "../agents/useAgents.ts";
import { useWebLocale, webT, useWebT, type WebTranslationKey } from "../i18n/index.ts";
import { AgentHistoryRecovery } from "../agents/agentHistory.ts";
import { agentName as agentTitleName } from "../agents/agentTitle.ts";
import type { AgentEntry } from "../agents/model.ts";
import { EMPTY_CARDS } from "./thread-mode/constants.ts";
import { RemoteThreadPending } from "./thread-mode/remotePending.tsx";
import { ThreadNotFound } from "./thread-mode/threadNotFound.tsx";
import { forgetLinkedThreadKey, isLinkedThreadKey } from "./linkedThreadKeys.ts";
import { clearComposerDraft, composerDraftKeyForThread, getComposerDraft, setComposerDraft, useComposerDraft } from "../composer/composerDraftStore.ts";
import { deletingHere, forgetDeletedHere, wasDeletedHere } from "./threadsDeletedHere.ts";
import { LazyAgentsPanel, LazyNativeAgentView } from "./thread-mode/agentsPanelLazy.tsx";
import { projectNamesOf, ThreadSidebarCards } from "./thread-mode/sidebarCards.tsx";
import { PanelThreadContext } from "../rightPanel/panelThreadContext.ts";
import { ThreadColumn } from "./thread-mode/ThreadColumn.tsx";
import { useThreadMux } from "./thread-mode/useThreadMux.tsx";
import { PopOutThreadButton } from "../desktop/PopOutThreadButton.tsx";
import { threadPopoutsBridge } from "../desktop/threadPopouts.ts";
import { LazyBoard, useBoardCapability } from "../board/lazy.ts";
import { openThreadBoard, toggleThreadBoard, useThreadBoardShown } from "../board/boardPanel.ts";
import "../i18n/groups/threadView.ts";

export { FROM_SIDE_CHAT_PREFIX } from "./thread-mode/constants.ts";
export { remotePendingRedirectKey, RemoteThreadPending } from "./thread-mode/remotePending.tsx";
export { executeReturnToBotAction, resolveThreadEmergencyStopState, sendComputerUseControl, type ScopedRemoteCuaStop } from "./thread-mode/computerUse.ts";
export { ThreadColumn } from "./thread-mode/ThreadColumn.tsx";

const HIDDEN_PREPARE_MS = 1000;

/** Takes the unsent message of a thread that is gone into the new-thread composer, after what is written there already. */
function moveDraftToNewThread(threadId: string, unsent: string) {
  const from = composerDraftKeyForThread(threadId), to = composerDraftKeyForThread(null);
  const waiting = getComposerDraft(to);
  setComposerDraft(to, {
    text: waiting.text.trim() === "" ? unsent : waiting.text + "\n\n" + unsent,
    contextRecords: [...(waiting.contextRecords ?? []), ...(getComposerDraft(from).contextRecords ?? [])],
  });
  clearComposerDraft(from);
}

const btn = (label: string, onClick: () => void, extra: P.El = {}): P.El => ({
  role: "button", tabIndex: 0, "aria-label": label, onClick, onKeyDown: (e) => { if (isImeComposingEvent(e)) return; if (e.key === "Enter" || e.key === " ") { e.preventDefault(); onClick(); } }, ...extra,
});

// Thread frame geometry lives in shell/TopBar.tsx (RAIL_WIDTH = 44; on macOS the toggle's left edge follows the page
// zoom and native full screen through useTitlebarLeftLayout, TITLEBAR_CONTROLS_LEFT = 94 at 100% on Tahoe),
// shared across every screen so sidebar width and collapsed inset never jump between modes.

// Read visits outlive thread mode: a read still in flight when the view unmounts settles against the same generations as
// reads made after it comes back (readState.ts ReadVisits).
const visits = new ReadVisits<ReadPosition>();

const MAIN_COMPOSER_SELECTORS = [
  '[data-chat-column] [data-chat-composer-area] [data-goat2-composer-editor="true"]',
  '[data-chat-column] [data-chat-composer-area] [role="textbox"]',
  '[data-chat-column] [data-chat-composer-area] textarea',
  '[data-chat-column] [data-goat2-composer-editor="true"]',
  '[data-chat-column] [role="textbox"]',
  '[data-chat-column] textarea.goat2-input',
  '[data-chat-column] textarea',
] as const;

export function queryMainComposerInput(): HTMLElement | null {
  if (typeof document === "undefined") return null;
  for (const selector of MAIN_COMPOSER_SELECTORS) {
    for (const candidate of document.querySelectorAll<HTMLElement>(selector)) {
      if (!candidate.closest("[data-side-chat-surface]")) return candidate;
    }
  }
  return null;
}

export function ThreadMode({ ui, setUi, rail, lights, stamp, toggleSidebar, sidebarOpen: sidebarOpenProp, sidebarOverlay = false, onDismissOverlay, sidebarWidth: sidebarWidthProp, bellCount: bellCountProp, activityActive: activityActiveProp, onToggleActivity: onToggleActivityProp, activityShortcutLabel: activityShortcutLabelProp }: {
  ui: UiState; setUi: (p: Partial<UiState> | ((s: UiState) => Partial<UiState>)) => void; rail: ReactNode; lights: ReactNode; stamp: ReactNode; toggleSidebar: () => void;
  sidebarOpen?: boolean; sidebarOverlay?: boolean; onDismissOverlay?: () => void;
  sidebarWidth?: ReturnType<typeof useThreadSidebarWidth> | undefined;
  bellCount?: number | undefined;
  activityActive?: boolean | undefined;
  onToggleActivity?: (() => void) | undefined;
  activityShortcutLabel?: string | null | undefined;
}) {
  const t = useWebT();
  const sidebarActivity = useSidebarActivityToggle();
  const fallbackActivityShortcutLabel = useSidebarActivityShortcutLabel();
  const effectiveActivityActive = activityActiveProp ?? sidebarActivity.activityActive;
  const effectiveToggleActivity = onToggleActivityProp ?? (() => { void sidebarActivity.toggleActivity(); });
  const effectiveActivityShortcutLabel = activityShortcutLabelProp === undefined ? fallbackActivityShortcutLabel : activityShortcutLabelProp;
  const effectiveSidebarOpen = sidebarOpenProp ?? ui.sidebarOpen;
  // Only what the sidebar and header read (not streamed text): useHostSelector re-renders on these alone.
  // Settled, not just caught up (R-D): while a machine's cards are sent again after its reset, an open thread of that
  // machine is missing for a moment and must show as opening, never as a new-thread draft.
  // PERF-P0-05: no subscription to the whole cards map here. The open card, the thread-scoped cards (threadScopedCards.ts:
  // they change only with a card related to the open thread) and the sidebar's own subscription (ThreadSidebarCards)
  // keep another thread's card frame from re-rendering the open timeline.
  const snap = useHostSelector((s) => ({ cardsCaughtUp: cardsSettled(s.state), localCardsCaughtUp: s.state.cardsCaughtUp, fromCache: s.fromCache, connection: s.connection }));
  const sidebarSyncStatus = useSidebarSyncStatus({
    connection: snap.connection,
    localCardsCaughtUp: snap.localCardsCaughtUp,
    fromCache: snap.fromCache,
  });
  const modeLocale = useWebLocale();
  const selected = useCardsSelector((s) => ui.threadId ? s.state.cards[ui.threadId] ?? null : null, Object.is);
  // A true new-thread draft has no thread relationships to resolve; the sidebar subscribes separately.
  // Keep the full map while an id is pending so remote handoff and selection can resolve as cards arrive.
  const threadCards = useCardsSelector((s) => ui.threadId === null ? EMPTY_CARDS : s.state.cards, threadScopedCardsEqual(selected));
  // The machine of an open remote thread whose card has not arrived (RemoteThreadPending), by value.
  const pendingMachine = useCardsSelector((s) => ui.threadId === null ? null : keyMachine(s.state.cards, ui.threadId), (a, b) => a?.nodeId === b?.nodeId && a?.name === b?.name);
  const selectedKey = selected ? threadKey(selected.id, selected.machine) : null;
  // This machine's node id: a launcher another machine names never resolves to a same-id thread here (breadcrumb,
  // list lineage, shells).
  const localNodeId = useLocalNodeId();
  const localNodeIdRef = useLatestRef(localNodeId);
  // An open thread on another machine whose card has not arrived: its machine and raw id (RemoteThreadPending).
  const pendingParts = selected === null && ui.threadId !== null ? threadKeyParts(ui.threadId) : null;
  const pendingRemote = pendingParts !== null && pendingMachine !== null ? { machine: pendingMachine, threadId: pendingParts.threadId } : null;
  const manualUnread = useManualUnreadThreads();
  const bellCountOwn = useNeedsYouCount(bellCountProp === undefined);
  const bellCount = bellCountProp ?? bellCountOwn;
  const titlebarLayout = useTitlebarLeftLayout();
  const fallbackSidebarWidth = useThreadSidebarWidth({ insetLeft: titlebarLayout.insetLeft, railWidth: RAIL_WIDTH, bellCount });
  const sidebarWidth = sidebarWidthProp ?? fallbackSidebarWidth;
  const client = useClient();
  const boardCapable = useBoardCapability(client, Boolean(selected?.machine));
  const [sidebarError, setSidebarError] = useState<string | null>(null);
  // Reading threads (markThreadsRead.ts): this client's read positions and the host's (mark_read), in one update however
  // many threads are read. A host without read state refuses as unavailable / not_available and the local position stands;
  // any other refusal restores the last confirmed position (only the newest visit's refusal does, ReadVisits) and names
  // the thread as failed, so v1's markPriorityRead brings its row back.
  const uiRef = useLatestRef(ui);
  const markUnread = (id: string) => {
    if (!id) return;
    markThreadUnread(id);
    setUi((s) => {
      const readPositions = { ...s.readPositions };
      delete readPositions[id];
      return { readPositions };
    });
  };
  const markUnreadRef = useLatestRef(markUnread);
  useWindowListener("goat2-open-find-thread", (event) => setUi({ threadId: (event as CustomEvent<string>).detail }));
  useWindowListener("goat2-mark-thread-unread", (event) => markUnreadRef.current((event as CustomEvent<string>).detail));
  // Cmd+F / Ctrl+F: find in the open thread, keyed like its timeline (a remote thread's key carries its machine).
  useThreadFindShortcut(selectedKey);
  const markRead = (ids: readonly string[], attended?: boolean) =>
    markThreadsRead({ client, visits, readPositions: uiRef.current.readPositions, setUi }, ids, attended);
  // The open thread is read whichever way it was opened (sidebar, link, history, worker panel): marked when it opens
  // (again once its card arrives) and when the person leaves it, so what arrived while it was open is read too.
  // If the person explicitly marked the open thread unread, leaving it keeps that manual unread mark intact.
  const markReadRef = useLatestRef(markRead);
  const selectedLoaded = selected !== null;
  const lookup = usePendingProjectCard(client, selectedLoaded ? null : ui.threadId, snap.cardsCaughtUp);
  const selectionSettled = snap.cardsCaughtUp && lookup !== "pending";
  // The open thread went away and the person did not delete it here: ThreadNotFound says so, with their unsent message.
  // A message left in the composer of a thread that is gone by the time it is opened again counts as well.
  const [loadedThreadId, setLoadedThreadId] = useState<string | null>(null);
  if (selectedLoaded && loadedThreadId !== ui.threadId) setLoadedThreadId(ui.threadId);
  const leftDraft = useComposerDraft(selectedLoaded || ui.threadId === null ? null : composerDraftKeyForThread(ui.threadId));
  const wasOpen = loadedThreadId === ui.threadId || leftDraft.text !== "" || leftDraft.largePastes.length > 0;
  const gone = ui.threadId !== null && !selectedLoaded && selectionSettled && wasOpen && !wasDeletedHere(ui.threadId);
  // The open thread id that already showed the new-thread hero (cards caught up, no card for it): a later cards_reset
  // keeps that draft on screen instead of showing it as opening (opening is only for a card that has not arrived yet).
  // Cleared once the card is there, so a thread whose card came after its start_thread result is never a draft again.
  const [draftThreadId, setDraftThreadId] = useState<string | null>(null);
  // Settled during render, so the frame that loses the card already knows whether it showed the draft.
  if (selectedLoaded) {
    if (draftThreadId !== null) setDraftThreadId(null);
  } else if (ui.threadId !== null && selectionSettled && lookup !== "failed" && draftThreadId !== ui.threadId && !gone) {
    setDraftThreadId(ui.threadId);
  }
  const opening = ui.threadId !== null && !selectedLoaded && !selectionSettled && draftThreadId !== ui.threadId;
  // The started canvas's key: the open card's, or while it is opening the thread id it will have (the same key).
  const canvasKey = selectedKey ?? (opening && ui.threadId !== null ? ui.threadId : null);
  useEffect(() => {
    const id = ui.threadId;
    if (!id) return;
    void markReadRef.current([id], readByPerson(client, id));
    if (selectedLoaded) forgetDeletedHere(id);
    return () => {
      if (!isThreadManuallyUnread(id)) void markReadRef.current([id], readByPerson(client, id));
    };
  }, [client, ui.threadId, selectedLoaded]);
  useAttendedRead(ui.threadId);
  const parentColumn = useRef<HTMLDivElement>(null);
  const parentScroll = useRef<{ threadId: string; offset: number; atEnd: boolean } | null>(null);
  // MUX-2: a Space's chat panes are split thread columns; the thread opened in the single view stays the canvas below.
  const mux = useThreadMux({
    onShowTerminal: sidebarOverlay ? onDismissOverlay : undefined,
    ui, setUi, selectedKey, writableCwd: effectiveWritableThreadCwd(selected).cwd, cardsSettled: snap.cardsCaughtUp,
    renderChat: (key, card, machine, cards, hidden) => <ThreadColumn key={key} card={card} cards={cards} onStarted={open} onOpenThreadKey={openThreadKey}
      onOpenComputerUseSettings={() => setUi({ mode: "settings", settingsPath: SETTINGS_COMPUTER_USE_PATH, settingsSearch: {} })} splitPane hidden={hidden}
      {...(card === null ? { pendingThread: { id: threadKeyParts(key)?.threadId ?? key, machine } } : {})} />,
  });
  const open = (id: string) => { mux.openThread(id); setUi({ threadId: id, nativeAgent: null }); if (sidebarOverlay) onDismissOverlay?.(); };
  // A thread id opened from the open thread's own surfaces (its timeline, agents panel, right panel, details): on that
  // thread's machine first, then on the one other machine holding it, else on that machine (a thread on another
  // machine starts its children there; owner bug 2026-12-04, GOAT 1 resolveThreadLinkRef threadLinks.ts:171).
  // Two other machines holding the id open neither (fail closed, as GOAT 1's resolver returns null).
  const openFromThread = (id: string) => {
    const resolved = resolveThreadOpenKey(client.getSnapshot().state.cards, id, threadKeyNodeId(ui.threadId));
    if (resolved.ambiguous) { shortcutActionToast("error", THREAD_LINK_AMBIGUOUS); return; }
    // No card names the id and it opens on the source thread's machine by inference: RemoteThreadPending may move it
    // to the machine locate_thread names (inferredThreadKeys.ts).
    if (!resolved.held && threadKeyNodeId(resolved.key) !== null) markInferredThreadKey(resolved.key);
    else forgetInferredThreadKey(resolved.key);
    open(resolved.key);
  };
  // A store key a surface already resolved (a space's thread, the breadcrumb's launcher, an agents lineage row, a
  // banner's child): opened as it is. A local thread's key (its raw id) seen from a remote thread stays on this machine,
  // where openFromThread would place it on the remote one.
  const openThreadKey = (key: string) => {
    forgetInferredThreadKey(key);
    open(key);
  };
  // sideThreadId: the side chat whose agents the panel lists; its native agent opens in that thread.
  const openAgent = (agent: AgentEntry, sideThreadId?: string) => {
    if (agent.origin === "app_owned" && agent.childThreadId) setUi({ threadId: agent.viewThreadId ?? agent.childThreadId, nativeAgent: null });
    else if (agent.origin === "provider_native") {
      const scroll = parentColumn.current?.querySelector<HTMLElement>(".messages-timeline-scroll");
      if (scroll && sideThreadId === undefined) {
        parentScroll.current = {
          threadId: agent.parentThreadId,
          offset: scroll.scrollTop,
          atEnd: scroll.scrollHeight - scroll.scrollTop - scroll.clientHeight <= 40,
        };
      }
      setUi({ ...(sideThreadId === undefined ? {} : { threadId: sideThreadId }), nativeAgent: { parentThreadId: agent.parentThreadId, key: agent.key } });
    }
  };
  // Side chats (P3-T, PRD part3/side-chat.md; v1 ChatView.tsx:919-928, 3236-3242): a main thread's side chats are tabs
  // of its right panel (P3-W), "Side 1", "Side 2", ...; a side chat has none of its own (v1 canOpenSideChat).
  const sideChatAvailable = selected !== null && !selected.sideChatOf;
  // By the thread's key (its machine-scoped key on another machine), as the right panel is: a remote thread's side
  // chats start on its machine (host_status remoteSideChatFork) and are its tabs here.
  const sideChats = sideChat.useSideChats(sideChatAvailable ? selectedKey : null, threadCards);
  const sideChatShown = sideChat.useSideChatOpen(selectedKey) && sideChatAvailable;
  const sideChatShortcutLabel = sideChat.useSideChatShortcutLabel();
  const sideChatsRef = useLatestRef(sideChats);
  const sideChatAvailableRef = useLatestRef(sideChatAvailable);
  useWindowListener("keydown", (event) => {
    // The TipTap composer's ProseMirror view prevents the default of every Escape typed in it (prosemirror-view
    // captureKeyDown), so a prevented Escape from inside an editor still reaches shift+Esc.
    const editorEscape = event.key === "Escape" && event.target instanceof Element && event.target.closest(".ProseMirror") !== null;
    if ((event.defaultPrevented && !editorEscape) || event.repeat || isImeComposingEvent(event)) return;
    const key = sideChat.sideChatKey(event);
    if (key === null) return;
    const chats = sideChatsRef.current;
    if (key === "focus-main") {
      // PRD part3/side-chat.md section 6 (shift+Esc): from anywhere in a side chat tab back to the main composer.
      const at = document.activeElement;
      const main = queryMainComposerInput();
      if (!(at instanceof Element) || !at.closest("[data-side-chat-surface]") || !main) return;
      event.preventDefault();
      main.focus();
      return;
    }
    if (key === "close") {
      // v1 rightPanel.close (mod+W) on a side chat tab. On any other tab mod+W does nothing yet: the merged P3-W frame
      // binds no rightPanel.close, and the desktop menu leaves Cmd+W to the renderer.
      const id = chats.activeSideChat();
      if (id === null) return;
      event.preventDefault();
      chats.closeSideChats([id]);
      return;
    }
    if (!sideChatAvailableRef.current) return;
    event.preventDefault();
    if (key === "toggle") chats.toggleSideChat();
    else chats.newSideChat({ focus: true });
  });
  const providers = useProviderEntries();
  const hostProjects = useHostProjects();
  const peerProjects = useHostProjects(selected?.machine, { enabled: Boolean(selected?.machine && selected.projectId) });
  const sidebarProjects = hostProjects.projects.length ? hostProjects.projects : client.sidebarProjects ?? hostProjects.projects;
  // P3-W: v1's right panel for the open thread (tab list per thread, kept on this device by v1's rightPanelStore).
  // An open external job has no thread: threadId is null then, and its own panel shows (external-jobs/).
  const jobId = ui.externalJobId ?? null;
  // Nor has an open cloud session (cloud-agents/).
  const cloudRef = ui.cloudSessionRef ?? null;
  const cloudKey = cloudRef ? panelKeyOf(ui) : null;
  const openCloud = (ref: NonNullable<UiState["cloudSessionRef"]>) => { setUi(cloudSessionPlace(ref)); if (sidebarOverlay) onDismissOverlay?.(); };
  const newChat = () => { beginNewThreadDraft({ intent: "default" }); setUi({ threadId: null }); };
  const job = useKnownJob(client, jobId);
  const jobProject = job ? hostProjects.projects.find((project) => project.id === job.projectId)?.title ?? job.repo?.split("/").pop() ?? null : null;
  const openJob = (id: string) => { setUi({ mode: "threads", threadId: null, externalJobId: id, nativeAgent: null }); if (sidebarOverlay) onDismissOverlay?.(); };
  const rightPanel = useThreadRightPanel(panelKeyOf(ui));
  const boardHere = boardCapable && selected !== null;
  const boardShown = useThreadBoardShown(ui.threadId);
  const nativePlace = ui.nativeAgent?.parentThreadId === ui.threadId ? ui.nativeAgent : null;
  // Part 3 #4: only what this screen draws from the agents projection (the count, the open native agent), so a thread
  // with 30 running children does not re-render here with each agents publish (ThreadColumn reads the full list).
  const nativeKey = nativePlace?.key ?? null;
  const panelAgents = useAgentsSelect(client, ui.threadId, (projection) => ({
    total: projection.counts.total,
    complete: projection.complete,
    nativeAgent: nativeKey === null ? undefined : projection.entries.find(entry => entry.key === nativeKey && entry.origin === "provider_native"),
  }), (a, b) => a.total === b.total && a.complete === b.complete && a.nativeAgent === b.nativeAgent);
  const nativeAgent = panelAgents.nativeAgent;
  const [nativeHistoryError, setNativeHistoryError] = useState<string | null>(null);
  useEffect(() => {
    if (!nativePlace) return;
    setNativeHistoryError(null);
    const recovery = new AgentHistoryRecovery(client, nativePlace.parentThreadId, error => setNativeHistoryError(error.message));
    recovery.start();
    return () => recovery.close();
  }, [client, nativePlace?.parentThreadId]);
  useLayoutEffect(() => {
    if (nativePlace || parentScroll.current?.threadId !== ui.threadId || parentScroll.current.atEnd) return;
    const scroll = parentColumn.current?.querySelector<HTMLElement>(".messages-timeline-scroll");
    if (scroll) scroll.scrollTop = parentScroll.current.offset;
  }, [nativePlace, ui.threadId]);
  // P3-B: a Browser tab's Ask puts its page into the open thread's composer (published by ThreadColumn); no composer, no Ask.
  const threadComposer = useMainComposer(ui.threadId ?? (isNewChatOpen(ui) ? NEW_THREAD_COMPOSER : null));
  // P3-T: the header's terminal button is v1's "Toggle terminal drawer" (PanelLayoutControls) on the drawer state the
  // mod+j binding toggles (V1ThreadTerminal), with v1's shortcut label.
  const drawerThread = mux.standalone ? null : selectedKey;
  const terminalDrawer = useThreadTerminalDrawer(drawerThread, effectiveWritableThreadCwd(selected).cwd);
  const [workspaceRow, setWorkspaceRow] = useState<HTMLDivElement | null>(null);
  // G34: the open thread's composer area, measured by the terminal drawer for its height cap (v1 composerReservedHeight).
  const [composerArea, setComposerArea] = useState<HTMLDivElement | null>(null);
  const panelInline = rightPanel.open && !rightPanel.sheet;
  // The list's cards (docs/structure/72): thread cards, not archived ones (bot conversations only when this device opts in),
  // with unread from readState.ts + manual unread.
  const showBotConversations = useShowBotConversationsInThreads();
  // The "Bots · N running" fold's membership, read by the fold and the list alike (useBotCodingFoldKeys.ts).
  const botFoldKeys = useBotCodingFoldKeys();
  const botFoldKeysRef = useLatestRef(botFoldKeys);
  const projectNames = projectNamesOf(sidebarProjects);
  // A hidden window does not render (the store wakes React only on animation frames), so the cards that change while it
  // is hidden would all be turned into v1 shells in the one draw when it shows again (mesh-30 return phase). While hidden,
  // a card watcher (HostClient.watchCards, woken without animation frames, at most once a second) prepares the shells of
  // the cards that changed, as the list will show them (cached per card object; a second of churn is a few ms).
  useEffect(() => {
    let stop: (() => void) | null = null;
    const sync = () => {
      if (document.visibilityState !== "hidden") {
        stop?.();
        stop = null;
        return;
      }
      stop = stop ?? client.watchCards((changes) => {
        const cards = client.getSnapshot().state.cards;
        const ui = uiRef.current;
        const marks = marksOf(ui);
        const manual = getManualUnreadThreadIds();
        const shown: Record<string, ThreadCard> = {};
        for (const id of changes.all ? Object.keys(cards) : changes.ids) {
          const card = cards[id];
          const listed = card === undefined ? null : listCardOf(card, ui, marks, manual, readShowBotConversationsInThreads(), cards, card, botFoldKeysRef.current, localNodeIdRef.current);
          if (listed !== null) shown[id] = listed;
        }
        prepareThreadShells(shown, cards, localNodeIdRef.current);
      }, { intervalMs: HIDDEN_PREPARE_MS });
    };
    sync();
    document.addEventListener("visibilitychange", sync);
    return () => {
      document.removeEventListener("visibilitychange", sync);
      stop?.();
    };
  }, [client]);
  // Read baselines (readState.ts) are kept by the workspace in every mode: threads/useReadBaselines.ts.
  // Pin, unpin and rename answer with command_result; a refusal shows under the sidebar's top.
  const refusal = (error: { readonly message?: string | undefined } | undefined): string => (error?.message ? localizeHostError(error.message) : webT("threadView.hostRefusedLower"));
  const command = (body: Parameters<typeof client.command>[0], what: WebTranslationKey) => {
    setSidebarError(null);
    void client.command(body).then((r) => { if (!r.ok) setSidebarError(webT("threadView.withReason", { what: webT(what), reason: refusal(r.error) })); });
  };
  // Regenerate title (v1 Sidebar.tsx:2620-2629, threadTitleRegenerationToast.ts): the host answers once the request
  // is recorded and writes the outcome on the card later. Each request watches the store for an outcome newer than the
  // card's last one and shows v1's failure or "Title kept" message (in the sidebar's message line).
  const titleWatch = useRef(new Map<string, () => void>());
  const [endTitleWatches] = useState(() => (screen: HTMLElement | null) => (screen ? () => { for (const stop of [...titleWatch.current.values()]) stop(); } : undefined));
  const watchTitle = (threadId: string) => {
    titleWatch.current.get(threadId)?.();
    const before = client.getSnapshot().state.cards[threadId]?.lastTitleRegeneration?.requestId ?? null;
    const unsubscribe = client.subscribe(() => {
      const card = client.getSnapshot().state.cards[threadId];
      const last = card?.lastTitleRegeneration;
      if (card && (card.titleRegeneration || !last || last.requestId === before)) return;
      stop();
      if (last?.outcome === "failed") setSidebarError(webT("threadView.titleFailedReason", { reason: last.message ?? webT("threadView.titleFailed") }));
      else if (last?.outcome === "unchanged") setSidebarError(webT("threadView.titleKept"));
    });
    const stop = () => {
      unsubscribe();
      if (titleWatch.current.get(threadId) === stop) titleWatch.current.delete(threadId);
    };
    titleWatch.current.set(threadId, stop);
    return stop;
  };
  const regenerateTitle = (threadId: string) => {
    setSidebarError(null);
    const stop = watchTitle(threadId);
    void client.command({ type: "regenerate_thread_title", threadId }).then((r) => {
      if (r.ok) return;
      stop();
      setSidebarError(webT("threadView.titleFailedReason", { reason: refusal(r.error) }));
    });
  };
  // Unpin, archive, and delete honor ClientSettings confirmThreadUnpin / confirmThreadArchive / confirmThreadDelete
  // via the themed confirmDialog (v1 useThreadActions.ts:168-186, :945-974; Sidebar.tsx:2307-2312).
  const inFlightConfirmations = useRef(new Set<string>());
  const unpinThread = (threadId: string) => {
    const title = client.getSnapshot().state.cards[threadId]?.title ?? webT("threadView.thisThread");
    runWithThreadConfirmation({
      action: "unpin",
      key: threadId,
      title,
      settings: getThreadConfirmations(),
      confirm: confirmDialog,
      isDialogActive: isConfirmDialogActive,
      inFlight: inFlightConfirmations.current,
      onConfirmed: () => command({ type: "unpin_thread", threadId }, "threadView.unpinFailed"),
    });
  };
  const archiveThread = (threadId: string) => {
    const title = client.getSnapshot().state.cards[threadId]?.title ?? webT("threadView.thisThread");
    // A thread on another machine is archived there (host_status.remoteDeleteArchive, HostClient scopes it).
    const machine = client.getSnapshot().state.cards[threadId]?.machine;
    const scope = machine ? { machine } : {};
    runWithThreadConfirmation({
      action: "archive",
      key: threadId,
      title,
      settings: getThreadConfirmations(),
      confirm: confirmDialog,
      isDialogActive: isConfirmDialogActive,
      inFlight: inFlightConfirmations.current,
      deleteContext: { machine: machine ?? null },
      onConfirmed: () => {
        setSidebarError(null);
        void client.command({ type: "archive_thread", threadId, archived: true, ...scope }).then((r) => {
          if (!r.ok) {
            setSidebarError(webT("threadView.withReason", { what: webT("threadView.archiveFailed"), reason: refusal(r.error) }));
            return;
          }
          pushSidebarUndo({
            kind: "archive",
            summary: t("threadView.archivedNamed", { title }),
            onUndo: async () => {
              const restored = await client.command({ type: "archive_thread", threadId, archived: false, ...scope });
              if (!restored.ok) {
                setSidebarError(webT("threadView.withReason", { what: webT("threadView.restoreFailed"), reason: refusal(restored.error) }));
              }
            },
          });
        });
      },
    });
  };
  const deleteThread = (threadId: string) => {
    const title = client.getSnapshot().state.cards[threadId]?.title ?? webT("threadView.thisThread");
    const machine = client.getSnapshot().state.cards[threadId]?.machine;
    const wasSelected = ui.threadId === threadId;
    runWithThreadConfirmation({
      action: "delete",
      key: threadId,
      title,
      settings: getThreadConfirmations(),
      confirm: confirmDialog,
      isDialogActive: isConfirmDialogActive,
      inFlight: inFlightConfirmations.current,
      deleteContext: { softDeleteReceipts: client.softDeleteReceipts(), machine: machine ?? null },
      onConfirmed: () => {
        setSidebarError(null);
        void deletingHere(threadId, () => client.deleteThread(threadId, machine)).then((r) => {
          if (!r.ok) { setSidebarError(webT("threadView.withReason", { what: webT("thread.action.deleteFailed"), reason: refusal(r.error) })); return; }
          // Decided on the view as it is when the host answers: a thread opened meanwhile stays open.
          setUi((s) => (s.threadId === threadId ? { threadId: null } : {}));
          notifyDeleteReceiptsChanged();
          if (r.value?.deleteReceipt) {
            showThreadDeletedUndoToast({
              client,
              receipt: r.value.deleteReceipt,
              title,
              onRestored: (restoredId) => {
                if (wasSelected) open(restoredId);
              },
            });
          }
        });
      },
    });
  };
  const sidebar = effectiveSidebarOpen ? (
    <P.ThreadSidebarCol
      top={<>
        <div style={{ height: 40, flexShrink: 0 }} aria-hidden="true" />
        {sidebarError && <div role="alert" data-sidebar-error="" style={{ color: "var(--goat2-muted, #5D5D5D)", fontFamily: "var(--font-sans)", fontSize: 12, lineHeight: "16px", padding: "0 12px 6px" }}>{sidebarError}</div>}
      </>}
      search={<><V1Boundary data-thread-sidebar-header="" style={{ padding: "6px 4px" }}>
        {/* Row 1: Search + Folder scope; Row 2: + New chat keycap CTA + Activity View toggle. */}
        <ThreadSidebarHeader
          projects={hostProjects.projects}
          projectsUnavailable={hostProjects.unavailable}
          onNewThread={() => { newChat(); if (sidebarOverlay) onDismissOverlay?.(); }}
          onOpenThread={(key) => { const found = jobIdOfCard(key); const cloud = cloudRefOfRow(key); if (cloud) openCloud(cloud); else if (found === null) open(key); else openJob(found); }}
          quickTerminal={mux.quickTerminalButton}
        />
      </V1Boundary>
      {/* D5: every bot's running coding work as one collapsed line above the list (BotCodingFold.tsx). */}
      <BotCodingFold activeThreadId={ui.threadId} foldKeys={botFoldKeys} projectNames={projectNames} onOpenThread={open} /></>}
      list={<>{mux.spacesSection}<V1Boundary data-thread-sidebar-list="" style={{ display: "flex", flex: 1, flexDirection: "column", minHeight: 0, minWidth: 0, overflow: "hidden" }}>
        <SidebarOrganizeProvider activityActive={effectiveActivityActive} onToggleActivity={effectiveToggleActivity} activityShortcutLabel={effectiveActivityShortcutLabel}>
        {/* Decisions are listed only in the rail Inbox (owner 2026-11-29), so v1's decision row is not drawn here. */}
        <ThreadSidebarCards ui={ui} manualUnread={manualUnread} showBotConversations={showBotConversations} botFoldKeys={botFoldKeys} activeThreadId={cloudRef ? cloudRowKey(cloudRef) : ui.threadId} onOpenCloud={openCloud} providers={providers} projects={sidebarProjects}
          sidebarView={effectiveActivityActive ? "activity" : "projects"}
          foldOpen={ui.threadsFoldOpen ?? false} onFoldOpenChange={(threadsFoldOpen) => setUi({ threadsFoldOpen })}
          snoozedOpen={ui.snoozedShelfOpen ?? false} onSnoozedOpenChange={(snoozedShelfOpen) => setUi({ snoozedShelfOpen })}
          openJobId={jobId} onOpenJob={openJob}
          onOpenThread={open}
          onPin={(threadId, orderKey) => command(orderKey !== null ? { type: "pin_thread", threadId, orderKey } : { type: "pin_thread", threadId }, "threadView.pinFailed")}
          onUnpin={unpinThread}
          onReorderPinned={(threadId, orderKey) => {
            setSidebarError(null);
            // v1's toast title for a refused pinned reorder (Sidebar.tsx:1935).
            return client.command({ type: "reorder_pinned_thread", threadId, orderKey }).then((r) => {
              if (!r.ok) setSidebarError(webT("threadView.withReason", { what: webT("threadView.reorderFailed"), reason: refusal(r.error) }));
              return r.ok;
            });
          }}
          onRename={(threadId, title) => command({ type: "rename_thread", threadId, title }, "threadView.renameFailed")}
          onSettle={(threadId) => command({ type: "settle_thread", threadId }, "threadView.doneFailed")}
          onUnsettle={(threadId) => command({ type: "unsettle_thread", threadId }, "threadView.reopenFailed")}
          onSnooze={(threadId, snoozedUntil) => command({ type: "snooze_thread", threadId, snoozedUntil }, "threadView.snoozeFailed")}
          onUnsnooze={(threadId) => command({ type: "unsnooze_thread", threadId }, "threadView.wakeFailed")}
          onSetAutoSettle={(threadId, enabled) => command({ type: "set_auto_settle", threadId, enabled }, "threadView.autoSettleFailed")}
          onArchive={archiveThread}
          onRegenerateTitle={regenerateTitle}
          onDelete={deleteThread}
          onOpenProjectSettings={(projectId) => {
            setUi({
              mode: "settings",
              settingsPath: SETTINGS_PROJECTS_PATH,
              settingsSearch: projectId ? { projectId } : {},
            });
            if (sidebarOverlay) onDismissOverlay?.();
          }}
          onNewThreadInProject={() => {
            setUi({ threadId: null });
            if (sidebarOverlay) onDismissOverlay?.();
          }}
          onAddProject={() => {
            openCommandPalette({ open: "add-project" });
            if (sidebarOverlay) onDismissOverlay?.();
          }}
          onError={setSidebarError}
          onMarkThreadsRead={(ids) => markRead(ids)} />
        </SidebarOrganizeProvider>
      </V1Boundary>
      {mux.terminalsDock}
      {sidebarSyncStatus !== null && (
        <div
          data-sidebar-sync-status={sidebarSyncStatus}
          role="status"
          aria-live="polite"
          style={{
            borderTop: "0.5px solid var(--goat2-card-border, #E2E2E2)",
            flexShrink: 0,
          }}
        >
          <P.UpdatingLine text={webT(sidebarSyncStatus === "disconnected" ? "thread.opening.notConnected" : "thread.opening.updating", undefined, modeLocale)} />
        </div>
      )}</>}
    />
  ) : null;
  const inlineSidebarOpen = effectiveSidebarOpen && !sidebarOverlay;
  return (
    <V1StartedThreadDetailsProvider>
    <ThreadFrame rail={rail} lights={lights} sidebar={sidebar} stamp={null}
      sidebarWidth={effectiveSidebarOpen ? sidebarWidth.width : 0}
      sidebarOverlay={sidebarOverlay && effectiveSidebarOpen}
      onDismissOverlay={onDismissOverlay}
      sidebarResizeHandle={inlineSidebarOpen ? (
        <SidebarResizeHandle
          width={sidebarWidth.width}
          minWidth={sidebarWidth.minWidth}
          maxWidth={sidebarWidth.maxWidth}
          onCommitWidth={sidebarWidth.setWidth}
          onReset={sidebarWidth.resetWidth}
        />
      ) : null}
      headerInset={inlineSidebarOpen ? undefined : sidebarWidth.collapsedInset}
      collapsedInset={sidebarWidth.collapsedInset}
      controlsLeft={titlebarLayout.controlsLeft}
      rowRef={setWorkspaceRow} navigationKey={cloudKey ?? ui.threadId ?? ""} panelInline={panelInline} chatAway={panelInline && rightPanel.maximized}
      rightPanel={<V1Boundary data-right-panel-column="" style={{ display: "flex", flex: panelInline && rightPanel.maximized ? "1 1 0%" : "none", height: "100%", minWidth: 0, ["--workspace-topbar-height" as string]: "40px" }}>
        <div data-sidebar-state={inlineSidebarOpen ? "expanded" : "collapsed"} style={{ display: "contents" }}>
        <V1ThreadRightPanel threadId={ui.threadId} {...(cloudKey === null ? {} : { panelKey: cloudKey })} {...(jobId === null ? {} : { panelKey: panelKeyOf(ui) ?? undefined, pullRequestSource: (at: { host?: string | undefined; repository: string; number: number }) => jobPullRequestSource(client, jobId, at) })} cwd={effectiveThreadCwd(selected)} container={workspaceRow} onOpenThread={openFromThread} onOpenThreadKey={openThreadKey}
          agentsCount={panelAgents.total}
          {...(boardHere && selected ? {
            boardSurface: (visible: boolean) => <Suspense fallback={null}><LazyBoard part="panel" key={selectedKey} client={client} threadId={selected.id} machine={selected.machine} visible={visible} onOpenThread={openThreadKey} /></Suspense>,
            boardBadge: (id: string) => <Suspense fallback={null}><LazyBoard part="count" placement="tab" id={id} client={client} threadId={selected.id} machine={selected.machine} /></Suspense>,
            boardChip: <Suspense fallback={null}><LazyBoard part="count" placement="chip" client={client} threadId={selected.id} machine={selected.machine} onOpen={() => openThreadBoard(ui.threadId)} /></Suspense>,
          } : {})}
          agentsSurface={ui.threadId === null ? undefined : (key, revision, sourceThreadId) => {
            const threadId = sourceThreadId ?? ui.threadId;
            return threadId === null ? null : <Suspense fallback={null}><LazyAgentsPanel key={threadId} threadId={threadId} client={client} selectedAgentKey={key} selectionRevision={revision} onOpenThread={openFromThread} onOpenAgent={(agent) => openAgent(agent, sourceThreadId)} /></Suspense>;
          }}
          onAsk={threadComposer && jobId === null && cloudRef === null ? (page) => threadComposer.insert(askText(page)) : undefined}
          // A side chat tab's page (P3-T; v1 ChatView.tsx:3236-3242): nothing when the thread offers no side chat.
          sideChat={sideChatAvailable ? (id: string) => (
            <V1SideChatSurface key={id} parent={selected} threadId={id} cards={threadCards}
              renderThread={(sideId, empty) => <ThreadColumn key={sideId} card={threadCards[sideId] ?? null} cards={threadCards} onStarted={open} onOpenComputerUseSettings={() => setUi({ mode: "settings", settingsPath: SETTINGS_COMPUTER_USE_PATH, settingsSearch: {} })} sideChatOf={selected} empty={empty} />} />
          ) : null}
          onCloseSideChats={sideChats.closeSideChats} onOpenSideChatThread={open}
          onNewSideChat={sideChatAvailable ? () => { sideChats.newSideChat({ focus: true }); } : undefined}
          newSideChatShortcut={sideChat.newSideChatShortcutLabel} sideChatParent={sideChatAvailable ? { card: selected, cards: threadCards } : null} />
        <V1SideChatCloseConfirm />
        </div>
      </V1Boundary>}
      toggle={
        <SharedTitlebarControls
          sidebarOpen={effectiveSidebarOpen}
          wordmark={false}
          onToggleSidebar={toggleSidebar}
          onOpenGoat={() => setUi({ mode: "bots", botId: "main", panelThreadId: null })}
          width={inlineSidebarOpen ? RAIL_WIDTH + sidebarWidth.width - titlebarLayout.controlsLeft - 12 : undefined}
          probe={sidebarWidthProp ? undefined : fallbackSidebarWidth.probe}
        />
      }
      bottom={cloudKey !== null ? null : btn(t("threadView.toggleTerminal"), terminalDrawer.toggle, {
        "aria-pressed": terminalDrawer.open, "aria-disabled": !terminalDrawer.available, "data-terminal-drawer-toggle": "",
      })}
      bottomHint={terminalDrawer.available ? `${t("threadView.toggleTerminal")}${terminalDrawer.shortcutLabel ? ` (${terminalDrawer.shortcutLabel})` : ""}` : t("threadView.terminalUnavailable")}
      panel={btn(webT("nav.toggleRightPanel", undefined, modeLocale), rightPanel.toggle, { "aria-pressed": rightPanel.open, "data-right-panel-toggle": "", ...(boardHere && !boardShown ? { "aria-describedby": "board-panel-toggle-count" } : {}) })}
      panelHint={webT("nav.toggleRightPanel", undefined, modeLocale)}
      panelBadge={boardHere && selected && !boardShown ? <Suspense fallback={null}><LazyBoard part="count" placement="toggle" id="board-panel-toggle-count" client={client} threadId={selected.id} machine={selected.machine} /></Suspense> : null}
      sideChat={sideChatAvailable ? <V1SideChatToggle pressed={sideChatShown} onToggle={sideChats.toggleSideChat} shortcutLabel={sideChatShortcutLabel} /> : null}
      threadPanel={selected && selectedKey ? <V1ThreadDetailsPopover key={selectedKey} threadId={selectedKey} card={selected} cards={threadCards} /> : cloudKey !== null ? <V1ThreadDetailsPopover key={cloudKey} threadId={cloudKey} /> : !opening && jobId === null ? <NewThreadDetailsToggle /> : undefined}
      headerActions={selected && !nativePlace && threadPopoutsBridge() ? <PopOutThreadButton card={selected} /> : cloudRef ? <CloudPageButtonSlot client={client} sessionRef={cloudRef} /> : undefined}
      header={selected ? (() => {
        const breadcrumbParent = nativePlace
          ? { threadId: threadKey(selected.id, selected.machine), title: selected.title }
          : selected.parent
            ? { threadId: threadKey(selected.parent.threadId, selected.machine), title: threadCards[threadKey(selected.parent.threadId, selected.machine)]?.title ?? webT("thread.parentFallbackTitle", undefined, modeLocale) }
            : selected.launchedBy?.threadId
              ? (() => {
                  const launcherKey = resolveLauncherOwnerKey(selected, selected.launchedBy, threadCards, localNodeId);
                  return {
                    threadId: launcherKey,
                    title: threadCards[launcherKey]?.title ?? selected.launchedBy.threadTitle ?? webT("thread.parentFallbackTitle", undefined, modeLocale),
                  };
                })()
              : null;
        return (
          <ThreadHeaderBreadcrumb
            project={threadProjectLabel(selected, selected.machine ? peerProjects.projects : hostProjects.projects)}
            title={nativePlace ? (nativeAgent ? agentTitleName(nativeAgent, 0) : webT("agents.fallbackName", undefined, modeLocale)) : selected.title}
            parent={breadcrumbParent}
            onOpenThread={openThreadKey}
          />
        );
      })() : cloudRef ? <CloudBreadcrumbSlot client={client} sessionRef={cloudRef} /> : job ? <ThreadHeaderBreadcrumb project={jobProject ?? job.client.label} title={job.title} /> : null}
      main={<div ref={endTitleWatches} style={{ backgroundColor: "var(--goat2-canvas, #FFFFFF)", color: "var(--goat2-ink, #0D0D0D)", containerType: "inline-size", display: "flex", flexDirection: "column", height: "100%", minHeight: 0, minWidth: 0, overflow: "clip", position: "relative", width: "100%" }}>
        {/* An open thread whose card has not arrived yet (cold start without a cache, hosted, or after cards_reset): its
            canvas says it is opening above its own composer until the cards catch up, never the new-thread hero; once
            caught up a thread id with no card is a new thread. */}
        <div ref={parentColumn} onScrollCapture={(event) => {
          if (!nativePlace && ui.threadId && event.target instanceof HTMLElement && event.target.classList.contains("messages-timeline-scroll")) {
            const scroller = event.target;
            parentScroll.current = {
              threadId: ui.threadId,
              offset: scroller.scrollTop,
              atEnd: scroller.scrollHeight - scroller.scrollTop - scroller.clientHeight <= 40,
            };
          }
        }} style={{ display: "flex", flex: 1, flexDirection: "column", minHeight: 0, visibility: nativePlace ? "hidden" : "visible" }}>
        {/* P4-C frame 1: an opening thread renders the started canvas with the thread's own composer (ThreadColumn
            pendingThread), keyed like the loaded view, so text typed before the card arrives stays in the same editor. */}
        {mux.stage(cloudRef !== null
          ? <RootErrorBoundary key={cloudKey} route={"cloud:" + cloudRef.id}><V1Boundary style={{ display: "flex", flex: 1, flexDirection: "column", minHeight: 0, minWidth: 0 }}><CloudThreadSlot client={client} sessionRef={cloudRef} onStartNew={newChat} /></V1Boundary></RootErrorBoundary>
          : jobId !== null
          ? <RootErrorBoundary key={jobId} route={"job:" + jobId}><V1Boundary style={{ display: "flex", flex: 1, flexDirection: "column", minHeight: 0, minWidth: 0 }}><JobMissionControlSlot client={client} jobId={jobId} projectName={jobProject} onOpenThread={openThreadKey}
              onNewChat={newChat} /></V1Boundary></RootErrorBoundary>
          : gone && ui.threadId !== null
          ? <ThreadNotFound key={ui.threadId} threadId={ui.threadId} wasOpen
              onRedirect={(key) => { replaceNextThreadRedirect(); setUi({ threadId: key, nativeAgent: null }); }}
              onNewThread={(unsent) => {
                beginNewThreadDraft({ intent: "default" });
                if (unsent !== "" && ui.threadId !== null) moveDraftToNewThread(ui.threadId, unsent);
                setUi({ threadId: null, nativeAgent: null });
              }} />
          : !opening && selected === null && pendingRemote !== null
          ? <RemoteThreadPending key={ui.threadId} machine={pendingRemote.machine} threadId={pendingRemote.threadId} settled={snap.cardsCaughtUp} inferred={isInferredThreadKey(ui.threadId)}
              onRedirect={(key) => { replaceNextThreadRedirect(); setUi({ threadId: key, nativeAgent: null }); }} />
          : selected === null && pendingRemote === null && ui.threadId !== null && (lookup === "failed" || isLinkedThreadKey(ui.threadId)) && lookup !== "pending"
          ? <ThreadNotFound key={ui.threadId} threadId={ui.threadId}
              onRedirect={(key) => { replaceNextThreadRedirect(); setUi({ threadId: key, nativeAgent: null }); }}
              onNewThread={() => { beginNewThreadDraft({ intent: "default" }); forgetLinkedThreadKey(ui.threadId); setUi({ threadId: null, nativeAgent: null }); }} />
          : canvasKey === null
          ? <NewThreadCanvas key="new"><ThreadColumn card={null} cards={threadCards} onStarted={open} onOpenComputerUseSettings={() => setUi({ mode: "settings", settingsPath: SETTINGS_COMPUTER_USE_PATH, settingsSearch: {} })} /></NewThreadCanvas>
          : <V1StartedThreadCanvas key={canvasKey} threadId={canvasKey} card={selected} cards={threadCards} stamp={stamp}
              {...(selected ? { agents: <V1AgentsDetailsSection threadId={canvasKey} card={selected} cards={threadCards} onOpenThread={openThreadKey} /> } : {})}>
            <ThreadColumn card={selected} cards={threadCards} onStarted={openFromThread} onOpenThreadKey={openThreadKey} onDeleteThread={() => deleteThread(canvasKey)} onOpenComputerUseSettings={() => setUi({ mode: "settings", settingsPath: SETTINGS_COMPUTER_USE_PATH, settingsSearch: {} })} hidden={nativePlace !== null} composerAreaRef={setComposerArea}
            {...(boardHere ? { onOpenBoard: () => toggleThreadBoard(ui.threadId) } : {})}
            {...(selected === null ? { pendingThread: { id: threadKeyParts(canvasKey)?.threadId ?? canvasKey, machine: pendingMachine } } : {})}
            {...(sideChatAvailable ? { onSideCommand: (prompt: string, contextRecords?: ReadonlyArray<ComposerContextRecord>) => {
              // "/side <question>" asks in a new Side tab; plain "/side" goes to the last one (PRD part3/side-chat.md section 5).
              if (prompt === "") { sideChats.showSideChat(); return true; }
              return sideChats.newSideChat({
                prompt,
                ...(contextRecords && contextRecords.length > 0 ? { contextRecords } : {}),
              });
            }, notice: sideChats.notice === null ? null : { text: sideChats.notice, dismiss: sideChats.dismissNotice } } : {})} />
          </V1StartedThreadCanvas>)}
        </div>
        {nativePlace && <div style={{ position: "absolute", inset: 0, display: "flex", flexDirection: "column" }}>{nativeAgent ? <PanelThreadContext value={ui.threadId}><LazyNativeAgentView key={nativeAgent.key} initial={nativeAgent} client={client} providers={providers ?? []} onParent={() => setUi({ nativeAgent: null })} /></PanelThreadContext> : <div role="status">{nativeHistoryError ? localizeHostError(nativeHistoryError, modeLocale) : webT(panelAgents.complete ? "thread.agentActivityUnavailable" : "thread.agentActivityLoading", undefined, modeLocale)}</div>}</div>}
        <V1ThreadTerminal threadId={drawerThread} cwd={effectiveWritableThreadCwd(selected).cwd} composerArea={composerArea} />
      </div>} />
    </V1StartedThreadDetailsProvider>
  );
}
