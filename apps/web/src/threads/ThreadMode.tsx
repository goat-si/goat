import { useWelcomeDefault } from "../onboarding/useWelcomeDefault.ts";
import { localizeHostError } from "../i18n/hostErrors";
import { effectiveThreadCwd, effectiveWritableThreadCwd } from "../host/threadCwd.ts";
import { findLocalFleetMachine } from "../fleet/localMachine.ts";
import { useFleetFeed } from "../fleet/useFleetFeed.ts";
import { forgetInferredThreadKey, isInferredThreadKey, markInferredThreadKey } from "./inferredThreadKeys.ts";
// Thread mode (T0 1N65-1, T1 1NEM-1, T4 1OXX-1). The boards were redrawn from GOAT v1 code
// (origin/dev 916b5ccc: Sidebar Activity view, ChatHeader, MessagesTimeline, TimelineWorkGroupRows, WorkLog,
// TurnFoldLabel, ChatComposer/ComposerSurface, QueuedRunsControl), so the generated parts carry v1's
// resolved look; this file maps GOAT 2 data onto them.
import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, useSyncExternalStore, type ComponentProps, type ReactNode } from "react";
import { isKnownTurnItem } from "@goat2/contracts-rs";
import { openThreadFindForId } from "@v1/surfaces";
import { addComposerFolders, notifyFileAttachmentsUnavailable } from "@v1/surfaces";
import { ProviderGlyph } from "@goat2/provider-icons";
import { useV1ProviderCommands } from "@v1/surfaces";
import * as P from "../paper/parts.tsx";
import { ThreadFrame } from "./ThreadFrame.tsx";
import { hasCompactableConversation, isPlainCompactCommand, trimComposerMessage } from "./compactAvailability.ts";
import { setupApproveAvailable, setupApproveCommand, setupCancelAvailable, setupSkipCommand } from "./setupRetry.ts";
import { TimelineReplaySkeleton, useSettledLines } from "./settledLines.tsx";
import { QueuedMessages } from "./QueuedMessages.tsx";
import { PressureHoldBanner } from "./PressureHoldBanner.tsx";
import { RAIL_WIDTH, SharedTitlebarControls, TITLEBAR_CONTROLS_LEFT, TITLEBAR_INSET_LEFT } from "../shell/TopBar.tsx";
import { useClient, useHostSelector, useMachineInterest, useMachineOpenState, useThread, useThreadView } from "../host/HostProvider.tsx";
import { keyMachine, resolveLauncherOwnerKey, resolveThreadOpenKey, THREAD_LINK_AMBIGUOUS, threadKey, threadKeyNodeId, threadKeyParts } from "../host/threadIdentity.ts";
import { collapseV1CapabilityContextForDraft, confirmDialog, createV1ThreadChipInsertion, cardActiveRun, deriveStopAgentsTargetsForChildren, firstHealthyProviderSelection, stopParentBackgroundWork, expandV1CapabilityChipsForSend, getThreadConfirmations, hasActiveComputerUseStrip, isConfirmDialogActive, NewThreadCanvas, NewThreadDetailsToggle, NewThreadHero, NewThreadToolbar, openCommandPalette, prepareThreadShells, previewAnnotations, resetNewThreadWorkspace, reviewComments as lineComments, SidebarResizeHandle, sideChat, ThreadComputerUseStrip, ThreadHeaderBreadcrumb, ThreadSidebarHeader, ThreadSidebarList, useComposerAttachmentUploads, useFollowUpBehavior, useLastUsedModelSelection, useNewThreadTarget, useSidebarActivityShortcutLabel, useSidebarActivityToggle, useThreadRightPanel, useThreadSidebarWidth, useThreadTerminalDrawer, useV1ComposerTriggers, useV1ThreadComposerState, V1AgentsDetailsSection, V1Boundary, V1ComposerEditor, type V1ComposerEditorHandle, V1ComposerStashBadge, V1ComposerStashMenu, V1ComposerTriggerMenu, type V1DroppedThreadContextRef, V1SideChatCloseConfirm, V1SideChatSurface, V1SideChatToggle, V1StartedThreadCanvas, V1StartedThreadDetailsProvider, V1ThreadComposer, V1ThreadComposerBannerStack, V1ThreadDetailsPopover, V1ThreadRightPanel, V1ThreadTerminal, V1ThreadTimeline, writePersistedLastUsedModel } from "@v1/surfaces";
import { usePersistentComposerStop } from "./usePersistentComposerStop.ts";
import { ComposerPrimaryActionButton } from "../composer/ComposerPrimaryActionButton.tsx";
import { pullRequestSearchContext } from "../composer/pullRequestSearchContext.ts";
import type { ChatAttachmentInput, ComposerContextRecord, FleetSnapshot, MachineRef, RuntimeModeKnown, ThreadLocation, WorktreeMcpHandoffResult } from "@goat2/contracts-rs";
import { useProviderEntries, useProvidersRefused } from "../providers/context.tsx";
import { useHostProjects } from "../host/useHostProjects.ts";
import { threadProjectLabel } from "./threadProject.ts";
import type { CommandResult, ThreadCard, TurnItem } from "../host/wire.ts";
import { threadScopedCardsEqual } from "./threadScopedCards.ts";
import { SidebarCardsFlushContext, SidebarFoldedKeysContext, useSidebarCards } from "./useSidebarCards.ts";
import { listCardOf, marksOf } from "./listCards.ts";
export { listCardsOf } from "./listCards.ts";
import { cardsSettled, FENCED_TEXT, preparationFailed, type TranscriptEntry, type WorkStep } from "../host/store.ts";
import { buildPendingTimelineMessages, hasActiveOutboxEntries } from "../host/pendingTimeline.ts";
import { NO_QUEUED, NO_STEERING, useSteerHandoff } from "../host/steerHandoff.ts";
import { remoteThreadContextUnsupportedError, useRemoteThreadContextSupported } from "../host/remoteThreadContextCapability.ts";
import { plannedProps } from "../planned/Planned.tsx";
import { SETTINGS_COMPUTER_USE_PATH, SETTINGS_PROJECTS_PATH } from "../settings/SettingsMode.tsx";
import { appendSnapShotContextToMessage } from "../desktop/snapShot.ts";
import { readShowBotConversationsInThreads, useShowBotConversationsInThreads } from "../settings/bot/botThreadsVisibility.ts";
import { BotCodingFold } from "./BotCodingFold.tsx";
import { useBotCodingFoldKeys } from "./useBotCodingFoldKeys.ts";
import type { UiState } from "../ui-state/uiState.ts";
import { replaceNextPlace, replaceNextThreadRedirect } from "../ui-state/history.ts";
import { isImeComposingEvent } from "../ui-state/ime.ts";
import { subscribeModelPickerToggle } from "../ui-state/v1ShortcutsDispatch.ts";
import { needsYouCount } from "../requests/needsYouCount.ts";
import { ReadVisits, excerptKey, type ReadPosition } from "./readState.ts";
import {
  clearThreadManualUnread,
  getManualUnreadThreadIds,
  isThreadManuallyUnread,
  markThreadUnread,
  useManualUnreadThreads,
} from "./useReadBaselines.ts";
import { duration } from "../lib/format.ts";
import { useComposerDock } from "../requests/useDock.tsx";
import { ModelChip, modelChangePending, startableSelection, selectionToSend, useModelChangePending, useThreadModelChange, type Selection } from "../providers/ModelChip.tsx";
import { useProviderLock } from "../providers/lock.ts";
import { useMachineProviders } from "../providers/machineProviders.ts";
import { useRemoteDeleteArchive, useRemoteMoreThreadCommands, useRemoteThreadCommands, useRemoteWorktreeScripts } from "../host/remoteThreadCommands.ts";
import { followUpModeOf, followUpSendButtonLabels } from "../host/followUpMode.ts";
import { runWithThreadConfirmation } from "./threadConfirmations.ts";
import { useSidebarSyncStatus } from "./sidebarSyncStatus.ts";
import { askText, draftWithInsert, NEW_THREAD_COMPOSER, publishMainComposer, useMainComposer } from "./mainComposer.ts";
import { useAgents, useAgentsSelect } from "../agents/useAgents.ts";
import { AgentsSurface } from "../agents/AgentsSurface.tsx";
import { useProviderUsage } from "../agents/useProviderUsage.ts";
import { ContextUsageRing } from "./ContextUsageRing.tsx";
import { resolveContextWindowFallbackMaxTokens, resolveContextWindowModelDisplayName } from "./contextWindowCatalog.ts";
import { useManualCompaction } from "./useManualCompaction.ts";
import { deriveStatusBanners, StatusBanners } from "./StatusBanners.tsx";
import { useWebLocale, webT } from "../i18n/index.ts";
import { WorkspaceRestoreBanner } from "@v1/surfaces";
import { WorktreeHandoff, WorktreeHandoffResult } from "./WorktreeHandoff";
import { createStopAgentsPort } from "../agents/stopAgents.ts";
import { AgentHistoryRecovery } from "../agents/agentHistory.ts";
import { AgentDetail, agentName, type LoadAgentDetail } from "../agents/AgentDetail.tsx";
import { loadNativeAgentDetail } from "../agents/loadNativeDetail.ts";
import type { AgentEntry } from "../agents/model.ts";
import { INITIAL_COMPUTER_USE_STATE, type HostClient } from "../host/client.ts";
import { commandKeepingUncertainKey } from "../host/uncertainWrites.ts";
import { shortcutActionToast } from "@v1/surfaces";
import { useDesktopAgentCursor } from "../host/useDesktopAgentCursor.ts";
import { pushSidebarUndo } from "../v1/seam/components/sidebar/sidebarUndoStore.ts";
import { notifyDeleteReceiptsChanged, showThreadDeletedUndoToast } from "@v1/surfaces";
import { parseStandaloneComposerSlashCommand } from "../v1/seam/composer-logic.ts";
import { interactionModeAvailable } from "./planMode.ts";
import { forkOperation } from "@v1/surfaces";
import { selectionForMachine, waitForRemoteThread } from "./newThreadRemote.ts";

function AgentsPanel({ threadId, client, selectedAgentKey, selectionRevision, onOpenThread, onOpenAgent }: {
  threadId: string; client: HostClient; selectedAgentKey: string | undefined;
  selectionRevision: number | undefined; onOpenThread: (threadId: string) => void; onOpenAgent: (agent: AgentEntry) => void;
}) {
  const projection = useAgents(client, threadId);
  const stopAgents = useMemo(() => createStopAgentsPort(client, threadId), [client, threadId]);
  const providers = useProviderEntries();
  const [error, setError] = useState<string | null>(null);
  const recoveryRef = useRef<AgentHistoryRecovery | null>(null);
  useEffect(() => {
    setError(null);
    const recovery = new AgentHistoryRecovery(client, threadId, (e) => setError(e.message));
    recoveryRef.current = recovery;
    recovery.start();
    return () => { recoveryRef.current = null; recovery.close(); };
  }, [client, threadId]);
  const loadDetail = useCallback<LoadAgentDetail>(async (agent, signal, onUpdate) => {
    if (agent.origin === "provider_native") {
      return loadNativeAgentDetail(client, threadId, agent, signal, onUpdate, "Native activity is unavailable for this agent");
    }
    const child = agent.viewThreadId ?? agent.childThreadId;
    if (!child) return { kind: "unavailable", reason: "Activity is unavailable for this agent" };
    return new Promise((resolve, reject) => {
      let unsubscribe = () => {};
      let settled = false;
      const machine = client.getSnapshot().state.cards[child]?.machine;
      const releaseMachine = machine ? client.holdMachineInterest(machine, "focus", { open: true }) : () => {};
      const unwatch = client.watchThread(child);
      const abort = () => { signal.removeEventListener("abort", abort); unsubscribe(); unwatch(); releaseMachine(); if (!settled) reject(new DOMException("Aborted", "AbortError")); };
      signal.addEventListener("abort", abort, { once: true });
      const update = () => {
        const view = client.getSnapshot().state.threads[child];
        if (view?.subscriptionError) {
          signal.removeEventListener("abort", abort); unsubscribe(); unwatch(); releaseMachine();
          if (settled) onUpdate?.({ kind: "error", message: view.subscriptionError });
          else { settled = true; reject(new Error(view.subscriptionError)); }
          return;
        }
        if (!view?.caughtUp) return;
        const items = view.lines.slice(-256).flatMap((line) => line.type === "item.completed" && (!agent.runId || line.runId === agent.runId) && isKnownTurnItem(line.item) ? [line.item] : []);
        const response = items.filter((item) => item.type === "assistant_message" && item.phase === "final_answer").at(-1);
        const activity = items.filter((item) => item.type !== "assistant_message" && item.type !== "user_message").slice(-20).map((item) => item.title || item.type.replaceAll("_", " ")).join("\n") || null;
        const childCard = client.getSnapshot().state.cards[child];
        const childCwd = effectiveThreadCwd(childCard);
        const data = { kind: "available" as const, activity, finalResponse: response && response.type === "assistant_message" ? response.text : null, thread: { lines: view.lines, streaming: view.streaming, running: view.running, streamKinds: view.streamKinds, ...(childCwd ? { cwd: childCwd } : {}), ...(childCard?.fenced ? { stopped: true } : {}) } };
        if (settled) onUpdate?.(data); else { settled = true; resolve(data); }
      };
      unsubscribe = client.subscribe(update);
      if (signal.aborted) abort(); else update();
    });
  }, [client, threadId]);
  const sendAgentMessage = useCallback(async (child: string, text: string) => {
    const card = client.getSnapshot().state.cards[child];
    if (card?.fenced) throw new Error(FENCED_TEXT);
    if (modelChangePending(child)) throw new Error("A model change is pending");
    const target = card ? { threadId: card.id, ...(card.machine ? { machine: card.machine } : {}) } : { threadId: child };
    client.sendMessage(target, text, followUpModeOf(card));
  }, [client]);
  return <AgentsSurface onOpenAgent={onOpenAgent} sendMessage={sendAgentMessage} projection={projection} providers={providers ?? []} visible stopAgents={stopAgents} selectedAgentKey={selectedAgentKey ?? null} {...(selectionRevision === undefined ? {} : { selectionRevision })} onOpenThread={onOpenThread} loadDetail={loadDetail} error={error ? localizeHostError(error) : error} onRetryHistory={() => { setError(null); recoveryRef.current?.retry(); }} />;
}

const REMOTE_CARD_WAIT_MS = 10_000;
/** The most machines a locate_thread answer lists as unreachable (goat2-host-ws locate_thread.rs MAX_PEERS). */
const LOCATE_UNREACHABLE_CAP = 16;

/**
 * Where a RemoteThreadPending view for `<pending machine>:<id>` opens instead, from its own locate_thread answer
 * (follow-up of #4464). Two machines can hold copies of one id (review round 1 P1), so a key moves only when nothing
 * named its machine and the answer points elsewhere:
 * - `remote` naming another machine, for a key this app guessed (`inferred`: a child id opened from a thread on that
 *   machine, inferredThreadKeys.ts). A scoped link or a row named the machine and stays: the host may answer from a
 *   lookup cached before that machine joined (locate_thread.rs Cache, review round 2 P1). Even a guess moves only when
 *   this host's fleet lists the pending machine, it is not unreachable and the unreachable list is under its cap of 16
 *   (locate_thread.rs locate asks every fleet machine and lists the ones that did not answer).
 * - `local`: the host answers it from its own store without asking any other machine, so it proves nothing about the
 *   pending machine unless that machine is this one (a scoped link to this machine pasted here).
 * Null otherwise (the pending machine itself, several machines, none, or no proof): the view stays.
 */
export function remotePendingRedirectKey(location: ThreadLocation, threadId: string, pendingNodeId: string, fleet: FleetSnapshot | null, inferred: boolean): string | null {
  if (location.outcome === "local") return findLocalFleetMachine(fleet)?.status.machine.nodeId === pendingNodeId ? threadId : null;
  if (!inferred || location.outcome !== "remote" || !location.machine || location.machine.nodeId === pendingNodeId) return null;
  const unreachable = location.unreachable ?? [];
  const asked = fleet?.machines.some((entry) => entry.status.machine.nodeId === pendingNodeId) === true;
  if (!asked || unreachable.length >= LOCATE_UNREACHABLE_CAP || unreachable.some((entry) => entry.nodeId === pendingNodeId)) return null;
  return threadKey(threadId, location.machine);
}

/**
 * A thread on another machine whose card this app does not hold yet (a child or a link of a thread on that machine):
 * the machine is linked while this shows so the card can arrive, and an unreachable machine says so, never the
 * new-thread hero (owner bug 2026-12-04; wording as TurnThreadCards' remote card). A key naming this machine itself
 * opens the thread here at once, and a guessed key (`inferred`) whose answer shows the thread runs on another machine
 * opens it there (remotePendingRedirectKey, onRedirect) instead of waiting on this one.
 */
export function RemoteThreadPending({ machine, threadId, settled, inferred, onRedirect }: { machine: MachineRef; threadId: string; settled: boolean; inferred: boolean; onRedirect: (key: string) => void }) {
  useMachineInterest(machine, "focus", { open: true });
  const client = useClient();
  const open = useMachineOpenState(machine.nodeId);
  // The latest handler, fleet and guess, read when the answer arrives: a new closure or fleet frame never asks again.
  const redirectRef = useRef(onRedirect);
  redirectRef.current = onRedirect;
  const fleet = useFleetFeed().snapshot;
  const fleetRef = useRef(fleet);
  fleetRef.current = fleet;
  const inferredRef = useRef(inferred);
  inferredRef.current = inferred;
  const isThisMachine = findLocalFleetMachine(fleet)?.status.machine.nodeId === machine.nodeId;
  // The guess is spent with this view: the same key opened later by a link or Back stays on its machine.
  const pendingNodeId = machine.nodeId;
  // oxlint-disable-next-line goat/react-effect-budget -- forgets this view's guessed key when the view closes
  useEffect(() => () => forgetInferredThreadKey(threadKey(threadId, { nodeId: pendingNodeId })), [threadId, pendingNodeId]);
  const name = machine.name.trim() || machine.nodeId;
  // Once the machine is linked and this app's cards are settled the card may still be missing: it can be older than
  // the hot cards this host keeps per machine (goat2-mesh MAX_HOT_CARDS). Asking the host where it is (locate_thread)
  // pins that card on this host, so the machine's cards are replayed with it (review round 2 P1, cold cards).
  const linked = open.status === "open" && settled;
  const locale = useWebLocale();
  const [answer, setAnswer] = useState<"asking" | "there" | "missing" | "failed" | null>(null);
  const [waited, setWaited] = useState(false);
  // oxlint-disable-next-line goat/react-effect-budget -- one host lookup and one bounded timer per linked machine while the card is missing
  useEffect(() => {
    setWaited(false);
    setAnswer(null);
    if (isThisMachine) { redirectRef.current(threadId); return; }
    if (!linked) return;
    let live = true;
    setAnswer("asking");
    void client.locateThread(threadId).then((result) => {
      if (!live) return;
      if (!result.ok) { setAnswer("failed"); return; }
      const location = result.value;
      const redirect = remotePendingRedirectKey(location, threadId, machine.nodeId, fleetRef.current, inferredRef.current);
      if (redirect !== null) { redirectRef.current(redirect); return; }
      const unreachable = (location.unreachable ?? []).some((m) => m.nodeId === machine.nodeId);
      setAnswer(location.outcome === "remote" && location.machine?.nodeId === machine.nodeId ? "there"
        : location.outcome === "not_found" && !unreachable ? "missing" : "failed");
    });
    const timer = setTimeout(() => setWaited(true), REMOTE_CARD_WAIT_MS);
    return () => { live = false; clearTimeout(timer); };
  }, [linked, client, threadId, machine.nodeId, isThisMachine]);
  const text = webT(open.status === "error"
    ? "thread.remotePending.unreachable"
    : answer === "missing"
      ? "thread.remotePending.missing"
      : linked && waited && answer !== "asking"
        ? "thread.remotePending.notReceived"
        : "thread.remotePending.opening", { name }, locale);
  return <div data-remote-thread-pending={machine.nodeId} role="status" style={{ alignItems: "center", color: "var(--goat2-faint, #8F8F8F)", display: "flex", flex: 1, fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: 12, justifyContent: "center", minHeight: 0 }}>{text}</div>;
}

// Native subagents have no GOAT child thread. The v1 provider bar and timeline are shown in the main column.
function NativeAgentView({ initial, client, onParent, providers }: { initial: AgentEntry; client: HostClient; onParent: () => void; providers: readonly import("@goat2/contracts-rs").ServerProviderEntry[] }) {
  const projection = useAgents(client, initial.parentThreadId);
  const agent = projection.entries.find(entry => entry.key === initial.key) ?? initial;
  const load = useCallback<LoadAgentDetail>(async (entry, signal, onUpdate) => {
    return loadNativeAgentDetail(client, entry.parentThreadId, entry, signal, onUpdate, "Transcript is not available for this agent");
  }, [client]);
  return <V1Boundary style={{ display: "flex", flex: 1, flexDirection: "column", minHeight: 0 }}><AgentDetail agent={agent} visible nativeMain provider={providers.find(p => p.instanceId === agent.providerInstanceId) ?? null} loadDetail={load} onBack={onParent} onOpenThread={onParent} /></V1Boundary>;
}

const HIDDEN_PREPARE_MS = 1000;

const btn = (label: string, onClick: () => void, extra: P.El = {}): P.El => ({
  role: "button", tabIndex: 0, "aria-label": label, onClick, onKeyDown: (e) => { if (isImeComposingEvent(e)) return; if (e.key === "Enter" || e.key === " ") { e.preventDefault(); onClick(); } }, ...extra,
});

/** The thread's provider mark (v1 SidebarThreadRow.tsx:1220 ProviderInstanceIcon; v1 :667 takes the running instance
 * before the selected model's, and engine.providerInstanceId is the instance the host runs). Before the host's provider
 * list arrives, a default instance id is its driver kind (codex, claudeAgent). */
function ThreadProviderIcon({ card, size, opacity }: { card: ThreadCard; size: number; opacity?: number }) {
  const entries = useProviderEntries();
  const instanceId = card.engine.providerInstanceId;
  const driver = entries?.find((e) => e.instanceId === instanceId)?.driver ?? instanceId;
  return <span data-provider-icon={driver} style={{ display: "inline-flex", flexShrink: 0, opacity }}><ProviderGlyph driver={driver} size={size} /></span>;
}

// Thread frame geometry lives in shell/TopBar.tsx (RAIL_WIDTH = 44, TITLEBAR_CONTROLS_LEFT = 91),
// shared across every screen so sidebar width and collapsed inset never jump between modes.
/** "Send to main thread" (owner, P3-T wp5b): the side composer's text goes to the main thread with this prefix. */
export const FROM_SIDE_CHAT_PREFIX = "From side chat:";

// Read visits outlive thread mode: a read still in flight when the view unmounts settles against the same generations as
// reads made after it comes back (readState.ts ReadVisits).
const visits = new ReadVisits<ReadPosition>();
/** Refusal reasons meaning the host does not serve mark_read at all (lane C: unavailable/not_available; the demo host). */
const HOST_WITHOUT_READ_STATE = new Set(["not_available", "fake_host_unsupported"]);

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
  const selected = useHostSelector((s) => ui.threadId ? s.state.cards[ui.threadId] ?? null : null, Object.is);
  // A true new-thread draft has no thread relationships to resolve; the sidebar subscribes separately.
  // Keep the full map while an id is pending so remote handoff and selection can resolve as cards arrive.
  const threadCards = useHostSelector((s) => ui.threadId === null ? EMPTY_CARDS : s.state.cards, threadScopedCardsEqual(selected));
  // The machine of an open remote thread whose card has not arrived (RemoteThreadPending), by value.
  const pendingMachine = useHostSelector((s) => ui.threadId === null ? null : keyMachine(s.state.cards, ui.threadId), (a, b) => a?.nodeId === b?.nodeId && a?.name === b?.name);
  const selectedKey = selected ? threadKey(selected.id, selected.machine) : null;
  // An open thread on another machine whose card has not arrived: its machine and raw id (RemoteThreadPending).
  const pendingParts = selected === null && ui.threadId !== null ? threadKeyParts(ui.threadId) : null;
  const pendingRemote = pendingParts !== null && pendingMachine !== null ? { machine: pendingMachine, threadId: pendingParts.threadId } : null;
  const manualUnread = useManualUnreadThreads();
  const markUnreadRef = useRef<(id: string) => void>(() => {});
  useEffect(() => {
    const onFind = (event: Event) => setUi({ threadId: (event as CustomEvent<string>).detail });
    const onMarkUnread = (event: Event) => markUnreadRef.current((event as CustomEvent<string>).detail);
    const onKey = (event: KeyboardEvent) => {
      if (event.defaultPrevented || isImeComposingEvent(event)) return;
      if (selected && (event.metaKey || event.ctrlKey) && !event.altKey && !event.shiftKey && event.key.toLowerCase() === "f") {
        event.preventDefault();
        openThreadFindForId(selected.id);
      }
    };
    window.addEventListener("goat2-open-find-thread", onFind);
    window.addEventListener("goat2-mark-thread-unread", onMarkUnread);
    window.addEventListener("keydown", onKey);
    return () => {
      window.removeEventListener("goat2-open-find-thread", onFind);
      window.removeEventListener("goat2-mark-thread-unread", onMarkUnread);
      window.removeEventListener("keydown", onKey);
    };
  }, [selected, setUi]);
  const bellCountOwn = useHostSelector((s) => bellCountProp === undefined ? needsYouCount(Object.values(s.state.cards)) : 0, Object.is);
  const bellCount = bellCountProp ?? bellCountOwn;
  const fallbackSidebarWidth = useThreadSidebarWidth({ insetLeft: TITLEBAR_INSET_LEFT, railWidth: RAIL_WIDTH, bellCount });
  const sidebarWidth = sidebarWidthProp ?? fallbackSidebarWidth;
  const client = useClient();
  const [sidebarError, setSidebarError] = useState<string | null>(null);
  // Reading a thread (readState.ts): this client's read position, and the host's (mark_read). A host without read state
  // refuses as unavailable / not_available and the local position stands; any other refusal restores the last confirmed position (only
  // the newest visit's refusal does, ReadVisits) and returns false, so v1's markPriorityRead brings the row back.
  const uiRef = useRef(ui);
  uiRef.current = ui;
  const setPosition = (id: string, position: ReadPosition | undefined) =>
    setUi((s) => {
      const readPositions = { ...s.readPositions };
      if (position === undefined) delete readPositions[id]; else readPositions[id] = position;
      return { readPositions };
    });
  const markUnread = (id: string) => {
    if (!id) return;
    markThreadUnread(id);
    setPosition(id, undefined);
  };
  markUnreadRef.current = markUnread;
  const markRead = async (id: string): Promise<boolean> => {
    const wasManuallyUnread = isThreadManuallyUnread(id);
    clearThreadManualUnread(id);
    const card = client.getSnapshot().state.cards[id];
    // No card: a local id is nothing to mark; a remote key whose card is gone (machine offline) is not a confirmed read.
    if (!card) return threadKeyParts(id) === null;
    const position: ReadPosition = { seq: card.appliedSeq, excerpt: excerptKey(card.latestAnswerExcerpt) };
    if (card.machine) {
      // A remote thread's read mark goes to the machine that owns it, so every client of the person sees it. It reads
      // as read here at once; the remote read pass below sends it (and again later if that machine cannot take it now).
      setPosition(id, position);
      if (uiRef.current.firstSeenAnswers?.[id] !== undefined)
        setUi((s) => { const firstSeenAnswers = { ...s.firstSeenAnswers }; delete firstSeenAnswers[id]; return { firstSeenAnswers }; });
      return true;
    }
    const gen = visits.begin(id, uiRef.current.readPositions?.[id]);
    setPosition(id, position);
    const r = await client.command({ type: "mark_read", threadId: id, seq: card.appliedSeq });
    if (r.ok && !uiRef.current.hostReadState) setUi({ hostReadState: true });
    // Only the host saying it does not serve read state lets the local position stand; offline (the client's
    // not_connected) and any other failure is a failed read, so the previous position comes back.
    const confirmed = r.ok || (r.error?.code === "unavailable" && HOST_WITHOUT_READ_STATE.has(r.error.reason));
    const next = visits.settle(id, gen, confirmed, position);
    if (next.restore) setPosition(id, next.position);
    if (!confirmed && wasManuallyUnread) markThreadUnread(id);
    // A confirmed read keeps a position for this thread from now on (ReadVisits), so its first-seen answer is not needed.
    if (confirmed && uiRef.current.firstSeenAnswers?.[id] !== undefined)
      setUi((s) => { const firstSeenAnswers = { ...s.firstSeenAnswers }; delete firstSeenAnswers[id]; return { firstSeenAnswers }; });
    return confirmed;
  };
  // The open thread is read whichever way it was opened (sidebar, link, history, worker panel): marked when it opens
  // (again once its card arrives) and when the person leaves it, so what arrived while it was open is read too.
  // If the person explicitly marked the open thread unread, leaving it keeps that manual unread mark intact.
  const markReadRef = useRef(markRead);
  markReadRef.current = markRead;
  const selectedLoaded = selected !== null;
  // The open thread id that already showed the new-thread hero (cards caught up, no card for it): a later cards_reset
  // keeps that draft on screen instead of blanking it (the blank pane is only for a card that has not arrived yet).
  // Cleared once the card is there, so a thread whose card came after its start_thread result is never a draft again.
  const [draftThreadId, setDraftThreadId] = useState<string | null>(null);
  useEffect(() => {
    if (selectedLoaded) setDraftThreadId(null);
    else if (ui.threadId !== null && snap.cardsCaughtUp) setDraftThreadId(ui.threadId);
  }, [ui.threadId, selectedLoaded, snap.cardsCaughtUp]);
  const opening = ui.threadId !== null && !selectedLoaded && !snap.cardsCaughtUp && draftThreadId !== ui.threadId;
  useEffect(() => {
    const id = ui.threadId;
    if (!id) return;
    void markReadRef.current(id);
    return () => {
      if (!isThreadManuallyUnread(id)) void markReadRef.current(id);
    };
  }, [ui.threadId, selectedLoaded]);
  const parentColumn = useRef<HTMLDivElement>(null);
  const parentScroll = useRef<{ threadId: string; offset: number; atEnd: boolean } | null>(null);
  const open = (id: string) => { setUi({ threadId: id, nativeAgent: null }); if (sidebarOverlay) onDismissOverlay?.(); };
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
  const openAgent = useCallback((agent: AgentEntry) => {
    if (agent.origin === "app_owned" && agent.childThreadId) setUi({ threadId: agent.viewThreadId ?? agent.childThreadId, nativeAgent: null });
    else if (agent.origin === "provider_native") {
      const scroll = parentColumn.current?.querySelector<HTMLElement>(".messages-timeline-scroll");
      if (scroll) {
        parentScroll.current = {
          threadId: agent.parentThreadId,
          offset: scroll.scrollTop,
          atEnd: scroll.scrollHeight - scroll.scrollTop - scroll.clientHeight <= 40,
        };
      }
      setUi({ nativeAgent: { parentThreadId: agent.parentThreadId, key: agent.key } });
    }
  }, [setUi]);
  // Side chats (P3-T, PRD part3/side-chat.md; v1 ChatView.tsx:919-928, 3236-3242): a main thread's side chats are tabs
  // of its right panel (P3-W), "Side 1", "Side 2", ...; a side chat has none of its own (v1 canOpenSideChat).
  const sideChatAvailable = selected !== null && !selected.sideChatOf;
  // By the thread's key (its machine-scoped key on another machine), as the right panel is: a remote thread's side
  // chats start on its machine (host_status remoteSideChatFork) and are its tabs here.
  const sideChats = sideChat.useSideChats(sideChatAvailable ? selectedKey : null, threadCards);
  const sideChatShown = sideChat.useSideChatOpen(selectedKey) && sideChatAvailable;
  const sideChatShortcutLabel = sideChat.useSideChatShortcutLabel();
  const sideChatsRef = useRef(sideChats);
  sideChatsRef.current = sideChats;
  const sideChatAvailableRef = useRef(sideChatAvailable);
  sideChatAvailableRef.current = sideChatAvailable;
  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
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
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);
  const providers = useProviderEntries();
  const hostProjects = useHostProjects();
  // P3-W: v1's right panel for the open thread (tab list per thread, kept on this device by v1's rightPanelStore).
  const rightPanel = useThreadRightPanel(ui.threadId);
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
  const threadComposer = useMainComposer(ui.threadId ?? NEW_THREAD_COMPOSER);
  // P3-T: the header's terminal button is v1's "Toggle terminal drawer" (PanelLayoutControls) on the drawer state the
  // mod+j binding toggles (V1ThreadTerminal), with v1's shortcut label.
  const terminalDrawer = useThreadTerminalDrawer(selectedKey, effectiveWritableThreadCwd(selected).cwd);
  const [workspaceRow, setWorkspaceRow] = useState<HTMLDivElement | null>(null);
  // G34: the open thread's composer area, measured by the terminal drawer for its height cap (v1 composerReservedHeight).
  const [composerArea, setComposerArea] = useState<HTMLDivElement | null>(null);
  const panelInline = rightPanel.open && !rightPanel.sheet;
  // The list's cards (docs/structure/72): thread cards, not archived ones (bot conversations only when this device opts in),
  // with unread from readState.ts + manual unread.
  const showBotConversations = useShowBotConversationsInThreads();
  // The "Bots · N running" fold's membership, read by the fold and the list alike (useBotCodingFoldKeys.ts).
  const botFoldKeys = useBotCodingFoldKeys();
  const botFoldKeysRef = useRef(botFoldKeys);
  botFoldKeysRef.current = botFoldKeys;
  const projectNames = projectNamesOf(hostProjects.projects);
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
      stop ??= client.watchCards((changes) => {
        const cards = client.getSnapshot().state.cards;
        const ui = uiRef.current;
        const marks = marksOf(ui);
        const manual = getManualUnreadThreadIds();
        const shown: Record<string, ThreadCard> = {};
        for (const id of changes.all ? Object.keys(cards) : changes.ids) {
          const card = cards[id];
          const listed = card === undefined ? null : listCardOf(card, ui, marks, manual, readShowBotConversationsInThreads(), cards, card, botFoldKeysRef.current);
          if (listed !== null) shown[id] = listed;
        }
        prepareThreadShells(shown, cards);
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
  const command = (body: Parameters<typeof client.command>[0], what: string) => {
    setSidebarError(null);
    void client.command(body).then((r) => { if (!r.ok) setSidebarError(what + ": " + ((r.error?.message ? localizeHostError(r.error.message) : null) ?? "the host did not take this.")); });
  };
  // Regenerate title (v1 Sidebar.tsx:2620-2629, threadTitleRegenerationToast.ts): the host answers once the request
  // is recorded and writes the outcome on the card later, so each request remembers the card's last outcome and
  // shows v1's failure or "Title kept" message when a newer one arrives (in the sidebar's message line).
  const titleWatch = useRef(new Map<string, string | null>());
  const regenerateTitle = (threadId: string) => {
    setSidebarError(null);
    titleWatch.current.set(threadId, client.getSnapshot().state.cards[threadId]?.lastTitleRegeneration?.requestId ?? null);
    void client.command({ type: "regenerate_thread_title", threadId }).then((r) => {
      if (r.ok) return;
      titleWatch.current.delete(threadId);
      setSidebarError("Failed to regenerate thread title: " + ((r.error?.message ? localizeHostError(r.error.message) : null) ?? "the host did not take this."));
    });
  };
  // A store listener (no render): any thread's card may carry the outcome, and most card frames carry none.
  useEffect(() => client.subscribe(() => {
    if (titleWatch.current.size === 0) return;
    const cards = client.getSnapshot().state.cards;
    for (const [threadId, before] of titleWatch.current) {
      const card = cards[threadId];
      if (!card) { titleWatch.current.delete(threadId); continue; }
      const last = card.lastTitleRegeneration;
      if (card.titleRegeneration || !last || last.requestId === before) continue;
      titleWatch.current.delete(threadId);
      if (last.outcome === "failed") setSidebarError("Failed to regenerate thread title: " + (last.message ?? "Title generation failed."));
      else if (last.outcome === "unchanged") setSidebarError("Title kept: the current title already fits this thread.");
    }
  }), [client]);
  // Unpin, archive, and delete honor ClientSettings confirmThreadUnpin / confirmThreadArchive / confirmThreadDelete
  // via the themed confirmDialog (v1 useThreadActions.ts:168-186, :945-974; Sidebar.tsx:2307-2312).
  const inFlightConfirmations = useRef(new Set<string>());
  const unpinThread = (threadId: string) => {
    const title = client.getSnapshot().state.cards[threadId]?.title ?? "this thread";
    runWithThreadConfirmation({
      action: "unpin",
      key: threadId,
      title,
      settings: getThreadConfirmations(),
      confirm: confirmDialog,
      isDialogActive: isConfirmDialogActive,
      inFlight: inFlightConfirmations.current,
      onConfirmed: () => command({ type: "unpin_thread", threadId }, "Could not unpin"),
    });
  };
  const archiveThread = (threadId: string) => {
    const title = client.getSnapshot().state.cards[threadId]?.title ?? "this thread";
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
            setSidebarError("Could not archive: " + ((r.error?.message ? localizeHostError(r.error.message) : null) ?? "the host did not take this."));
            return;
          }
          pushSidebarUndo({
            kind: "archive",
            summary: `Archived ${title}`,
            onUndo: async () => {
              const restored = await client.command({ type: "archive_thread", threadId, archived: false, ...scope });
              if (!restored.ok) {
                setSidebarError("Could not restore: " + ((restored.error?.message ? localizeHostError(restored.error.message) : null) ?? "the host did not take this."));
              }
            },
          });
        });
      },
    });
  };
  const deleteThread = (threadId: string) => {
    const title = client.getSnapshot().state.cards[threadId]?.title ?? "this thread";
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
        void client.deleteThread(threadId, machine).then((r) => {
          if (!r.ok) { setSidebarError("Failed to delete thread: " + ((r.error?.message ? localizeHostError(r.error.message) : null) ?? "the host did not take this.")); return; }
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
        {sidebarError && <div role="alert" data-sidebar-error="" style={{ color: "var(--goat2-muted, #5D5D5D)", fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: 12, lineHeight: "16px", padding: "0 12px 6px" }}>{sidebarError}</div>}
      </>}
      search={<><V1Boundary data-thread-sidebar-header="" style={{ padding: "6px 4px" }}>
        {/* Row 1: Search + Folder scope; Row 2: + New chat keycap CTA + Activity View toggle. */}
        <ThreadSidebarHeader
          projects={hostProjects.projects}
          projectsUnavailable={hostProjects.unavailable}
          onNewThread={() => { setUi({ threadId: null }); if (sidebarOverlay) onDismissOverlay?.(); }}
          onOpenThread={open}
          activityActive={effectiveActivityActive}
          onToggleActivity={effectiveToggleActivity}
          activityShortcutLabel={effectiveActivityShortcutLabel}
        />
      </V1Boundary>
      {/* D5: every bot's running coding work as one collapsed line above the list (BotCodingFold.tsx). */}
      <BotCodingFold activeThreadId={ui.threadId} foldKeys={botFoldKeys} projectNames={projectNames} onOpenThread={open} /></>}
      list={<><V1Boundary data-thread-sidebar-list="" style={{ display: "flex", flex: 1, flexDirection: "column", minHeight: 0, minWidth: 0, overflow: "hidden" }}>
        {/* Decisions are listed only in the rail Inbox (owner 2026-11-29), so v1's decision row is not drawn here. */}
        <ThreadSidebarCards ui={ui} manualUnread={manualUnread} showBotConversations={showBotConversations} botFoldKeys={botFoldKeys} activeThreadId={ui.threadId} providers={providers} projects={hostProjects.projects}
          sidebarView={effectiveActivityActive ? "activity" : "projects"}
          foldOpen={ui.threadsFoldOpen ?? false} onFoldOpenChange={(threadsFoldOpen) => setUi({ threadsFoldOpen })}
          snoozedOpen={ui.snoozedShelfOpen ?? false} onSnoozedOpenChange={(snoozedShelfOpen) => setUi({ snoozedShelfOpen })}
          onOpenThread={open}
          onPin={(threadId, orderKey) => command(orderKey !== null ? { type: "pin_thread", threadId, orderKey } : { type: "pin_thread", threadId }, "Could not pin")}
          onUnpin={unpinThread}
          onReorderPinned={(threadId, orderKey) => {
            setSidebarError(null);
            // v1's toast title for a refused pinned reorder (Sidebar.tsx:1935).
            return client.command({ type: "reorder_pinned_thread", threadId, orderKey }).then((r) => {
              if (!r.ok) setSidebarError("Failed to reorder pinned threads: " + ((r.error?.message ? localizeHostError(r.error.message) : null) ?? "the host did not take this."));
              return r.ok;
            });
          }}
          onRename={(threadId, title) => command({ type: "rename_thread", threadId, title }, "Could not rename")}
          onSettle={(threadId) => command({ type: "settle_thread", threadId }, "Could not mark done")}
          onUnsettle={(threadId) => command({ type: "unsettle_thread", threadId }, "Could not reopen")}
          onSnooze={(threadId, snoozedUntil) => command({ type: "snooze_thread", threadId, snoozedUntil }, "Could not snooze")}
          onUnsnooze={(threadId) => command({ type: "unsnooze_thread", threadId }, "Could not wake")}
          onSetAutoSettle={(threadId, enabled) => command({ type: "set_auto_settle", threadId, enabled }, "Could not update auto-settle")}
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
          onMarkRead={markRead} />
      </V1Boundary>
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
      rowRef={setWorkspaceRow} panelInline={panelInline} chatAway={panelInline && rightPanel.maximized}
      rightPanel={<V1Boundary data-right-panel-column="" style={{ display: "flex", flex: panelInline && rightPanel.maximized ? "1 1 0%" : "none", height: "100%", minWidth: 0, ["--workspace-topbar-height" as string]: "40px" }}>
        <div data-sidebar-state={inlineSidebarOpen ? "expanded" : "collapsed"} style={{ display: "contents" }}>
        <V1ThreadRightPanel threadId={ui.threadId} cwd={effectiveThreadCwd(selected)} container={workspaceRow} onOpenThread={openFromThread}
          agentsCount={panelAgents.total}
          agentsSurface={ui.threadId === null ? undefined : (key, revision) => <AgentsPanel key={ui.threadId!} threadId={ui.threadId!} client={client} selectedAgentKey={key} selectionRevision={revision} onOpenThread={openFromThread} onOpenAgent={openAgent} />}
          onAsk={threadComposer ? (page) => threadComposer.insert(askText(page)) : undefined}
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
          width={inlineSidebarOpen ? RAIL_WIDTH + sidebarWidth.width - TITLEBAR_CONTROLS_LEFT - 12 : undefined}
          probe={sidebarWidthProp ? undefined : fallbackSidebarWidth.probe}
        />
      }
      bottom={btn("Toggle terminal drawer", terminalDrawer.toggle, {
        "aria-pressed": terminalDrawer.open, "aria-disabled": !terminalDrawer.available, "data-terminal-drawer-toggle": "",
        title: terminalDrawer.available ? `Toggle terminal drawer${terminalDrawer.shortcutLabel ? ` (${terminalDrawer.shortcutLabel})` : ""}` : "Terminal drawer is unavailable",
      })}
      panel={btn("Toggle right panel", rightPanel.toggle, { "aria-pressed": rightPanel.open, "data-right-panel-toggle": "", title: "Toggle right panel" })}
      sideChat={sideChatAvailable ? <V1SideChatToggle pressed={sideChatShown} onToggle={sideChats.toggleSideChat} shortcutLabel={sideChatShortcutLabel} /> : null}
      threadPanel={selected && selectedKey ? <V1ThreadDetailsPopover key={selectedKey} threadId={selectedKey} card={selected} cards={threadCards} /> : !opening ? <NewThreadDetailsToggle /> : undefined}
      header={selected ? (() => {
        const breadcrumbParent = nativePlace
          ? { threadId: threadKey(selected.id, selected.machine), title: selected.title }
          : selected.parent
            ? { threadId: threadKey(selected.parent.threadId, selected.machine), title: threadCards[threadKey(selected.parent.threadId, selected.machine)]?.title ?? webT("thread.parentFallbackTitle", undefined, modeLocale) }
            : selected.launchedBy?.threadId
              ? (() => {
                  const launcherKey = resolveLauncherOwnerKey(selected, selected.launchedBy, threadCards);
                  return {
                    threadId: launcherKey,
                    title: threadCards[launcherKey]?.title ?? selected.launchedBy.threadTitle ?? webT("thread.parentFallbackTitle", undefined, modeLocale),
                  };
                })()
              : null;
        return (
          <ThreadHeaderBreadcrumb
            project={threadProjectLabel(selected, hostProjects.projects)}
            title={nativePlace ? (nativeAgent ? agentName(nativeAgent) : webT("agents.fallbackName", undefined, modeLocale)) : selected.title}
            parent={breadcrumbParent}
            onOpenThread={openFromThread}
          />
        );
      })() : null}
      main={<div style={{ backgroundColor: "var(--goat2-canvas, #FFFFFF)", color: "var(--goat2-ink, #0D0D0D)", containerType: "inline-size", display: "flex", flexDirection: "column", height: "100%", minHeight: 0, minWidth: 0, overflow: "clip", position: "relative", width: "100%" }}>
        {/* An open thread whose card has not arrived yet (cold start without a cache, or after cards_reset): a blank pane
            until the cards catch up, never the new-thread hero; once caught up a thread id with no card is a new thread. */}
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
        {opening
          ? <div data-thread-opening="" role="status" style={{ alignItems: "center", color: "var(--goat2-faint, #8F8F8F)", display: "flex", flex: 1, fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: 12, justifyContent: "center", minHeight: 0 }}>
              {webT(snap.connection === "closed" ? "thread.opening.notConnected" : "thread.opening.updating", undefined, modeLocale)}
            </div>
          : selected === null && pendingRemote !== null
          ? <RemoteThreadPending key={ui.threadId} machine={pendingRemote.machine} threadId={pendingRemote.threadId} settled={snap.cardsCaughtUp} inferred={isInferredThreadKey(ui.threadId)}
              onRedirect={(key) => { replaceNextThreadRedirect(); setUi({ threadId: key, nativeAgent: null }); }} />
          : selected === null || selectedKey === null
          ? <NewThreadCanvas key="new"><ThreadColumn card={null} cards={threadCards} onStarted={open} onOpenComputerUseSettings={() => setUi({ mode: "settings", settingsPath: SETTINGS_COMPUTER_USE_PATH, settingsSearch: {} })} /></NewThreadCanvas>
          : <V1StartedThreadCanvas key={selectedKey} threadId={selectedKey} card={selected} cards={threadCards} stamp={stamp}
              agents={<V1AgentsDetailsSection threadId={selectedKey} card={selected} cards={threadCards} onOpenThread={openFromThread} />}>
            <ThreadColumn card={selected} cards={threadCards} onStarted={openFromThread} onDeleteThread={() => deleteThread(selectedKey)} onOpenComputerUseSettings={() => setUi({ mode: "settings", settingsPath: SETTINGS_COMPUTER_USE_PATH, settingsSearch: {} })} hidden={nativePlace !== null} composerAreaRef={setComposerArea}
            {...(sideChatAvailable ? { onSideCommand: (prompt: string, contextRecords?: ReadonlyArray<ComposerContextRecord>) => {
              // "/side <question>" asks in a new Side tab; plain "/side" goes to the last one (PRD part3/side-chat.md section 5).
              if (prompt === "") { sideChats.showSideChat(); return true; }
              return sideChats.newSideChat({
                prompt,
                ...(contextRecords && contextRecords.length > 0 ? { contextRecords } : {}),
              });
            }, notice: sideChats.notice === null ? null : { text: sideChats.notice, dismiss: sideChats.dismissNotice } } : {})} />
          </V1StartedThreadCanvas>}
        </div>
        {nativePlace && <div style={{ position: "absolute", inset: 0, display: "flex", flexDirection: "column" }}>{nativeAgent ? <NativeAgentView key={nativeAgent.key} initial={nativeAgent} client={client} providers={providers ?? []} onParent={() => setUi({ nativeAgent: null })} /> : <div role="status">{nativeHistoryError ? localizeHostError(nativeHistoryError, modeLocale) : webT(panelAgents.complete ? "thread.agentActivityUnavailable" : "thread.agentActivityLoading", undefined, modeLocale)}</div>}</div>}
        <V1ThreadTerminal threadId={selectedKey} cwd={effectiveWritableThreadCwd(selected).cwd} composerArea={composerArea} />
      </div>} />
    </V1StartedThreadDetailsProvider>
  );
}

function stepRow(s: WorkStep) {
  const text = `${s.verb} ${s.detail}`.trim();
  if (s.verb === "Edited") {
    const m = /^\+(\d+) −(\d+)$/.exec(s.extra ?? "");
    return <P.TlRowEdited key={s.key} text={text} add={m ? `+${m[1]}` : ""} del={m ? `-${m[2]}` : ""} />;
  }
  if (s.extra === "failed") return <P.TlRowFailed key={s.key} text={`Failed ${s.detail}`} />;
  if (s.verb === "Explored" || s.verb === "Read" || s.verb === "Searched") return <P.TlRowExplored key={s.key} text={text} />;
  return <P.TlRowRan key={s.key} text={text} />;
}

export function WorkFold({ e, nowIso }: { e: Extract<TranscriptEntry, { kind: "work" }>; nowIso: string }) {
  const [open, setOpen] = useState(true);
  if (e.finishedAt === null) {
    const last = e.steps.at(-1);
    return <>
      <P.TlWorking label={`Working for ${duration(e.startedAt, nowIso)}`} />
      {e.steps.slice(0, -1).map(stepRow)}
      {last && <P.TlRowRunning text={`Running ${last.detail}`} />}
    </>;
  }
  const label = e.outcome === "interrupted" ? `You stopped after ${duration(e.startedAt, e.finishedAt)}` : `Worked for ${duration(e.startedAt, e.finishedAt)}`;
  return <>
    <P.TlFold label={label} open={open} root={btn(open ? "Collapse work" : "Expand work", () => setOpen((v) => !v), { "aria-expanded": open })} />
    {open && e.steps.map(stepRow)}
  </>;
}

/** A fenced thread streams nothing (one object, so the timeline memo holds). */
const NO_STREAMING: Readonly<Record<string, string>> = {};
const NO_RUNNING: Readonly<Record<string, TurnItem>> = {};

type RemoteComputerUseCommand =
  | { readonly type: "stop_computer_use"; readonly reason?: string; readonly machine: MachineRef }
  | { readonly type: "resume_computer_use"; readonly machine: MachineRef };

/**
 * Stops or resumes Computer Use for either the local host (`machine` absent) or a remote
 * thread's machine (`machine` forwarded on the wire frame so remote threads never stop the
 * local gateway host).
 */
export function sendComputerUseControl(
  client: Pick<HostClient, "stopComputerUse" | "resumeComputerUse" | "command">,
  action: "stop" | "resume",
  machine?: MachineRef | null,
  reason?: string,
): Promise<CommandResult> {
  if (machine) {
    const trimmedReason = reason !== undefined && reason.trim().length > 0 ? reason : undefined;
    const frame: RemoteComputerUseCommand =
      action === "stop"
        ? {
            type: "stop_computer_use",
            ...(trimmedReason !== undefined ? { reason: trimmedReason } : {}),
            machine,
          }
        : { type: "resume_computer_use", machine };
    return (
      client as unknown as {
        command(body: RemoteComputerUseCommand): Promise<CommandResult>;
      }
    ).command(frame);
  }
  return action === "stop" ? client.stopComputerUse(reason) : client.resumeComputerUse();
}

export interface ScopedRemoteCuaStop {
  readonly scopeKey: string;
  readonly reason: string | null;
  readonly stoppedAt: number;
}

/**
 * Resolves the effective Computer Use emergency-stop state for a thread column (R4B-P1-2).
 * `HostClient.computerUseState` reflects only the local gateway host, so remote threads must never
 * inherit local emergency stops and instead track optimistic remote stops scoped to `(viewId, nodeId)`.
 */
export function resolveThreadEmergencyStopState(args: {
  readonly isRemoteThread: boolean;
  readonly scopeKey: string;
  readonly localState: {
    readonly emergencyStopped: boolean;
    readonly reason: string | null;
    readonly stoppedAt: number | null;
  };
  readonly remoteStop: ScopedRemoteCuaStop | null;
}): {
  readonly emergencyStopped: boolean;
  readonly reason: string | null;
  readonly stoppedAt: number | null;
} {
  if (!args.isRemoteThread) {
    return args.localState;
  }
  if (args.remoteStop !== null && args.remoteStop.scopeKey === args.scopeKey) {
    return {
      emergencyStopped: true,
      reason: args.remoteStop.reason,
      stoppedAt: args.remoteStop.stoppedAt,
    };
  }
  return { emergencyStopped: false, reason: null, stoppedAt: null };
}

export async function executeReturnToBotAction(args: {
  readonly cardId: string | null;
  readonly cursorThreadKey?: string | null;
  readonly resumeComputerUsePause?: (() => void | Promise<void>) | undefined;
  readonly openHandoffRequestId: string | null;
  readonly emergencyStopped: boolean;
  readonly resolveHandoff: (
    threadId: string,
    requestId: string,
  ) => Promise<{ readonly ok: boolean; readonly error?: { readonly message?: string } }>;
  readonly resumeComputerUse: () => Promise<{
    readonly ok: boolean;
    readonly error?: { readonly message?: string };
  }>;
  readonly clearThreadAgentCursor: (threadId: string) => void;
  readonly setError: (message: string | null) => void;
  readonly translate: (key: "cua.returnToBot.failed" | "cua.returnToBot.noActiveHandoff") => string;
}): Promise<void> {
  const cursorKey = args.cursorThreadKey !== undefined ? args.cursorThreadKey : args.cardId;
  if (args.resumeComputerUsePause) {
    await args.resumeComputerUsePause();
    return;
  }
  if (args.cardId && args.openHandoffRequestId) {
    const result = await args.resolveHandoff(args.cardId, args.openHandoffRequestId);
    if (result.ok && cursorKey) {
      args.clearThreadAgentCursor(cursorKey);
    }
    return;
  }
  if (args.emergencyStopped) {
    const result = await args.resumeComputerUse();
    if (result.ok && cursorKey) {
      args.clearThreadAgentCursor(cursorKey);
    } else if (!result.ok) {
      args.setError((result.error?.message ? localizeHostError(result.error.message) : null) ?? args.translate("cua.returnToBot.failed"));
    }
    return;
  }
  args.setError(args.translate("cua.returnToBot.noActiveHandoff"));
}

/**
 * sideChatOf: the main thread when this column is drawn in its side chat tab (P3-T), where empty fills the timeline
 * area until the first message. A main thread's column takes "/side" (onSideCommand: false keeps the draft, as while
 * another side chat is still starting) and shows a refused side chat start or close (notice).
 */
/** Writes a remote thread's machine runs for this view (REMOTE_THREAD_OPS owner); retried with the same key when lost. */
const REMOTE_FORWARDED_WRITES = new Set<string>(["stop_thread", "change_thread", "edit_queued", "cancel_queued", "reorder_queued", "promote_to_steer", "resume_queue", "retry_thread", "approve_worktree_script", "stop_agents", "revert_checkpoint"]);

const EMPTY_CARDS: Readonly<Record<string, ThreadCard>> = Object.freeze({});

// Project titles by id for the bot fold's rows, one map per projects feed.
const projectNameMaps = new WeakMap<ReadonlyArray<{ id: string; title: string }>, Readonly<Record<string, string>>>();
function projectNamesOf(projects: ReadonlyArray<{ id: string; title: string }>): Readonly<Record<string, string>> {
  let names = projectNameMaps.get(projects);
  if (!names) { names = Object.fromEntries(projects.map((p) => [p.id, p.title])); projectNameMaps.set(projects, names); }
  return names;
}

/** The sidebar list with its own cards subscription (PERF-P0-05): a card change re-renders the list, not ThreadMode. */
function ThreadSidebarCards({ ui, manualUnread, showBotConversations, botFoldKeys, ...props }: Omit<ComponentProps<typeof ThreadSidebarList>, "cards"> & { ui: UiState; manualUnread: ReadonlySet<string>; showBotConversations: boolean; botFoldKeys: ReadonlySet<string> }) {
  // GOAT 1 quiet shells (quietCards.ts): a running thread's routine frame keeps the cards the sidebar has.
  const client = useClient();
  const visualInputs: unknown[] = [ui.readPositions, ui.firstSeenAnswers, ui.hostReadState, ui.threadId, manualUnread, showBotConversations, botFoldKeys];
  for (const [key, value] of Object.entries(props)) {
    if (typeof value !== "function") visualInputs.push(key, value);
  }
  const { cards, flush, setFolded, project } = useSidebarCards(client, visualInputs);
  // Read state is decided on the live cards whenever the list is derived (a read mark, a non-quiet frame).
  const listCards = useMemo(() => project(cards, ui, manualUnread, showBotConversations, client.getSnapshot().state.cards, botFoldKeys), [cards, client, project, ui.readPositions, ui.firstSeenAnswers, ui.hostReadState, ui.threadId, manualUnread, showBotConversations, botFoldKeys]);
  return <SidebarCardsFlushContext.Provider value={flush}><SidebarFoldedKeysContext.Provider value={setFolded}><ThreadSidebarList cards={listCards} {...props} /></SidebarFoldedKeysContext.Provider></SidebarCardsFlushContext.Provider>;
}

export function ThreadColumn({ card, cards, onStarted, onDeleteThread, onOpenComputerUseSettings, sideChatOf, empty, onSideCommand, notice, hidden, composerAreaRef, splitPane }: {
  card: ThreadCard | null; cards?: Readonly<Record<string, ThreadCard>>; onStarted: (id: string) => void; onOpenComputerUseSettings?: () => void; sideChatOf?: ThreadCard; empty?: ReactNode;
  onDeleteThread?: () => void;
  onSideCommand?: (prompt: string, contextRecords?: ReadonlyArray<ComposerContextRecord>) => boolean; notice?: { readonly text: string; readonly dismiss: () => void } | null;
  hidden?: boolean;
  splitPane?: boolean;
  /** The banners and composer below the timeline: one box the terminal drawer measures (v1's composer overlay). */
  composerAreaRef?: (element: HTMLDivElement | null) => void;
}) {
  const localProviderEntries = useProviderEntries(); const newTarget = useNewThreadTarget();
  // A thread on another machine reads that machine's catalog everywhere in its composer (model chip, /compact support,
  // context window fallback, slash commands): this host's catalog can lack the model or describe it differently. Its
  // chip is read-only (change_thread has no machine field, so the host cannot forward a model change yet).
  const threadMachineProviders = useMachineProviders(card?.machine);
  // A host with remoteThreadCommands forwards change_thread and queue edits to the thread's machine (HostClient adds
  // the machine); an older host cannot, so those controls stay read-only and say why.
  const remoteCommands = useRemoteThreadCommands();
  const remoteLocked = Boolean(card?.machine) && !remoteCommands;
  // A remote thread's held Codex turn is stopped on its machine (host_status remoteMoreThreadCommands).
  const remoteMoreCommands = useRemoteMoreThreadCommands();
  // Approve & Run of a remote thread's setup script or Git hook goes to its machine (host_status remoteWorktreeScripts).
  const remoteWorktreeScripts = useRemoteWorktreeScripts();
  // Delete thread on a remote thread's refusal goes to its machine (host_status remoteDeleteArchive).
  const remoteDeleteArchive = useRemoteDeleteArchive();
  const providerEntries = card?.machine ? threadMachineProviders.entries : !card && newTarget.machine ? newTarget.providers : localProviderEntries;
  const providersRefused = useProvidersRefused();
  const client = useClient();
  const viewId = card ? threadKey(card.id, card.machine) : null;
  const thread = useThread(viewId);
  const view = useThreadView(viewId);
  const settled = useSettledLines(view);
  const agents = useAgents(client, viewId);
  const agentPanel = useThreadRightPanel(viewId);
  // PERF-P0-05: with cards from the parent (thread-scoped), no second subscription to every card.
  const hostCards = useHostSelector((s) => cards === undefined ? s.state.cards : null, Object.is);
  const effectiveCards = cards ?? hostCards ?? EMPTY_CARDS;
  const parentCard = useHostSelector((s) => card?.parent ? s.state.cards[threadKey(card.parent.threadId, card.machine)] ?? null : null);
  const forkedFromCard = useHostSelector((s) => !card?.parent && card?.forkedFrom ? s.state.cards[threadKey(card.forkedFrom.threadId, card.machine)] ?? null : null);
  const bot = useHostSelector((s) => card?.botId ? s.state.bots[card.botId] ?? null : null);
  // A side chat's draft outlives its tab (only the active tab is mounted): kept per side thread (sideChatDrafts.ts).
  // Main & new-thread drafts persist in localStorage alongside large-paste chips, prompt history, and Prompt Stash (W5-S1).
  const [sideDraft, setSideDraft] = sideChat.useSideChatDraft(sideChatOf && card ? card.id : null);
  const keepsSideDraft = sideChatOf !== undefined && card !== null;
  const inputRef = useRef<V1ComposerEditorHandle | null>(null);
  const [composerAreaNode, setComposerAreaNode] = useState<HTMLDivElement | null>(null);
  const composerAreaRefProp = useRef(composerAreaRef);
  composerAreaRefProp.current = composerAreaRef;
  const [attachComposerArea] = useState(() => (element: HTMLDivElement | null) => {
    setComposerAreaNode(element);
    composerAreaRefProp.current?.(element);
  });
  const [editing, setEditing] = useState<string | null>(null);
  // Ephemeral queued-message edit buffer isolated from persistent composerDraftStore.
  const [editingDraft, setEditingDraft] = useState("");
  const timelinePrompts = useMemo(() => {
    if (!view) return [];
    const out: string[] = [];
    for (const line of view.lines) {
      if (line.type === "item.completed" && isKnownTurnItem(line.item) && line.item.type === "user_message" && line.item.text.trim().length > 0) {
        out.push(collapseV1CapabilityContextForDraft(line.item.text.trim()));
      }
    }
    return out;
  }, [view]);
  const sideDraftAdapter = useMemo(
    () => (keepsSideDraft ? { draft: sideDraft, setDraft: setSideDraft } : null),
    [keepsSideDraft, sideDraft, setSideDraft],
  );
  const composer = useV1ThreadComposerState({
    threadId: card?.id ?? null,
    sideChatDraft: sideDraftAdapter,
    timelinePrompts,
    editorRef: inputRef,
    suspended: editing !== null,
  });
  const draft = composer.draft;
  const setDraft = composer.setDraft;
  // A side chat started with mod+alt+S takes the focus once its composer shows (sideChatPort.ts takeComposerFocus).
  const cardId = card?.id ?? null;
  useEffect(() => {
    if (sideChatOf && cardId !== null && sideChat.takeComposerFocus(cardId)) inputRef.current?.focus();
  }, [sideChatOf, cardId]);
  const [error, setError] = useState<string | null>(null);
  const [handoffFeedback, setHandoffFeedback] = useState<{ threadId: string; result: WorktreeMcpHandoffResult } | null>(null);
  const [stoppingHeldTurn, setStoppingHeldTurn] = useState(false);
  const [goalControlPending, setGoalControlPending] = useState(false);
  const [stoppingBackgroundWork, setStoppingBackgroundWork] = useState(false);
  const [checkoutBranchState, setCheckoutBranchState] = useState<{ readonly cwd: string; readonly branch: string | null } | null>(null);
  const [restoringBranch, setRestoringBranch] = useState(false);
  // P3-D: the line comment blocks of the queued message being edited (put back after its text on save).
  const [editingBlocks, setEditingBlocks] = useState("");
  const [queueOpen, setQueueOpen] = useState(true);
  // Lane C C5-3: the host stopped writing this thread after a failed log write. Its card may be stale; the thread shows
  // stopped, with no live run, queue or starting rows, until GOAT restarts.
  const fenced = card?.fenced !== undefined && card?.fenced !== null;
  // P5-W: while the workspace preparation has failed nothing runs; the input waits for Retry (v1 failed run).
  const prepFailed = preparationFailed(card);
  // P0 "A running thread looks finished": the card's run counts while the loaded log has not caught up with it, so the
  // composer offers Stop whenever the sidebar says running (cardActiveRun).
  const cardRun = fenced || prepFailed ? null : cardActiveRun(card, view?.lines ?? []);
  const activeRunId = thread.activeRunId ?? cardRun?.runId ?? null;
  const running = !fenced && !prepFailed && (thread.activeRunId !== null || cardRun !== null);
  const mounted = useRef(true);
  useEffect(() => { mounted.current = true; return () => { mounted.current = false; }; }, []);
  const snap = useHostSelector((s) => ({
    outbox: s.outbox,
    connection: s.connection,
    everConnected: s.everConnected,
    disconnectCount: s.disconnectCount,
    intentionallyClosed: s.intentionallyClosed,
    demo: s.demo,
    computerUseState: s.computerUseState ?? INITIAL_COMPUTER_USE_STATE,
  }));
  const localBranchCwd =
    card && !card.machine && !card.workspace?.worktreePath && card.workspace?.branch
      ? effectiveThreadCwd(card)
      : null;
  // ratchet-allow react-effect-hooks -- Synchronize current local checkout branch from host VCS refs for GOAT 1 branchMismatchBannerItem.
  useEffect(() => {
    if (!localBranchCwd || snap.connection !== "open") return;
    let cancelled = false;
    const refresh = () => {
      void client.listRefs({ cwd: localBranchCwd, limit: 20 }).then((res) => {
        if (cancelled) return;
        const current = res.ok && res.value.isRepo ? (res.value.refs.find((ref) => ref.current)?.name ?? null) : null;
        setCheckoutBranchState({ cwd: localBranchCwd, branch: current });
      });
    };
    refresh();
    const off = typeof client.onWorkspaceChanged === "function"
      ? client.onWorkspaceChanged((changedCwd) => {
          if (changedCwd === localBranchCwd) refresh();
        })
      : null;
    return () => {
      cancelled = true;
      off?.();
    };
  }, [client, localBranchCwd, card?.workspace?.branch, snap.connection]);
  const currentCheckoutBranch =
    localBranchCwd !== null && checkoutBranchState?.cwd === localBranchCwd ? checkoutBranchState.branch : null;
  const desktopCursor = useDesktopAgentCursor(client, viewId);
  const outbox = useMemo(
    () =>
      card
        ? snap.outbox.filter(
            (o) =>
              o.target.threadId === card.id &&
              (!o.target.machine || !card.machine || o.target.machine.nodeId === card.machine.nodeId) &&
              !thread.acceptedClientRequestIds.has(o.clientRequestId),
          )
        : [],
    [snap.outbox, card?.id, card?.machine?.nodeId, thread.acceptedClientRequestIds],
  );
  const copyOutboxToComposerRef = useRef<(text: string) => void>(() => {});
  // Unlogged messages (outbox), messages the host admitted to start the next run and steers on their way into the
  // running turn render as v1's optimistic user message (a steer with its inline Steer marker); only inputs the host
  // keeps waiting go to the Queued banner (v1 queued_turn, composerTurnPlan.ts:47-50).
  const handoff = useSteerHandoff({
    threadKey: viewId,
    queued: card && !fenced ? thread.queued : NO_QUEUED,
    steering: card && !fenced ? thread.steering : NO_STEERING,
    caughtUp: view?.caughtUp === true,
  });
  const pending = useMemo(
    () =>
      buildPendingTimelineMessages({
        starting: thread.starting,
        steering: handoff.steering,
        running,
        outbox,
        fenced,
        connection: snap.connection,
        onRetry: (id) => client.resend(id),
        onCopyToComposer: (o) => copyOutboxToComposerRef.current(o.text),
        onDiscard: (id) => client.discard(id),
      }),
    [outbox, thread.starting, handoff.steering, running, fenced, snap.connection, client],
  );
  const hasActiveOutbox = hasActiveOutboxEntries(snap.connection, outbox);
  // Every thread command of this view names the card's machine: a bare id resolves to a local thread with the same
  // id first (HostClient), and with the machine an older host refuses instead of acting here.
  const threadMachine = card?.machine ? { machine: card.machine } : {};
  const run = async (body: Parameters<typeof client.command>[0], clientRequestId?: string) => {
    setError(null);
    // A write forwarded to a remote thread's machine whose outcome is unknown is retried with the same request key, so
    // the owner's dedupe answers it instead of applying it twice (remote_dispatch ui_thread_control).
    const r = clientRequestId === undefined && card?.machine && REMOTE_FORWARDED_WRITES.has(body.type)
      ? await commandKeepingUncertainKey(client, body)
      : await client.command(body, clientRequestId);
    if (!r.ok) setError(r.error?.message ?? "The host did not take this.");
    return r;
  };
  // P5-W Retry: one retry_thread per failed preparation run until the host answers (v1 retryingWorkspacePreparationRunIds,
  // useWorktreeSetup.ts:142-148); a second click while it is in flight sends nothing.
  const retryingPreparation = useRef(new Set<string>());
  const retryPreparation = (runId: string) => {
    if (!card || retryingPreparation.current.has(runId)) return;
    retryingPreparation.current.add(runId);
    void run({ type: "retry_thread", threadId: card.id, ...threadMachine }).finally(() => retryingPreparation.current.delete(runId));
  };
  const skipSetup = async (expectedRunId: string) => {
    if (!card || remoteLocked) throw new Error(webT("worktree.setupRefusal.unavailable"));
    // The thread's machine travels with the skip, so a local thread with the same id never takes it (light check P2).
    const retry = await run({ ...setupSkipCommand(card.id, expectedRunId), ...threadMachine });
    if (!retry.ok) throw new Error((retry.error?.message ? localizeHostError(retry.error.message) : null) ?? webT("worktree.setupRefusal.failed"));
  };
  // Approve & Run: the thread's host records the shown digest only if the script or hook still hashes to it, then
  // retries. A remote thread's approval names its machine, which takes it from an owner-trusted peer only; on a host
  // that does not forward it the card keeps its "open it on its host" guidance (setupApproveAvailable).
  const canApproveSetup = card ? setupApproveAvailable(card, { remoteLocked, remoteWorktreeScripts }) : false;
  const canCancelSetup = card ? setupCancelAvailable(card, { canDelete: Boolean(onDeleteThread), remoteDeleteArchive }) : false;
  const approveSetup = async (expectedRunId: string, expectedDigest: string) => {
    if (!card || !canApproveSetup) throw new Error(webT("worktree.setupRefusal.unavailable"));
    const approved = await run({ ...setupApproveCommand(card.id, expectedRunId, expectedDigest), ...threadMachine });
    if (!approved.ok) throw new Error((approved.error?.message ? localizeHostError(approved.error.message) : null) ?? webT("worktree.setupRefusal.failed"));
  };
  const modelChange = useThreadModelChange(card?.id ?? null, card?.engine.modelSelection, card?.machine);
  // Gap G9 / G16: once the thread has started, its provider is locked unless the host advertises `providerHandoff: true`
  // and both providers support context handoff; a new thread picks freely.
  const providerLock = useProviderLock(card);
  // NEW-CHAT-MODEL-01: pre-select last-used model/effort on New Chat (falling back to welcome default or first healthy provider).
  const [pickedNewSelection, setPickedNewSelection] = useState<{ machine: string; selection: Selection } | null>(null);
  const selectionMachine = newTarget.selectionMachineKey;
  const setNewSelection = (selection: Selection | null) => {
    setPickedNewSelection(selection ? { machine: selectionMachine, selection } : null);
    if (selection && !newTarget.machine) writePersistedLastUsedModel(selection);
  };
  const lastUsedModel = useLastUsedModelSelection();
  const savedDefault = useWelcomeDefault();
  const localNewChatFallback: Selection | null = newTarget.machine
    ? null
    : lastUsedModel && (providerEntries === null || startableSelection(lastUsedModel, providerEntries, null).ok)
      ? lastUsedModel
      : savedDefault && (providerEntries === null || startableSelection(savedDefault, providerEntries, null).ok)
        ? savedDefault
        : firstHealthyProviderSelection(providerEntries);
  const newSelection =
    selectionForMachine(pickedNewSelection, selectionMachine, providerEntries, !card && newTarget.machine !== null, localNewChatFallback ?? savedDefault) ??
    (newTarget.machine ? null : localNewChatFallback);
  const displayedSelection = card ? modelChange.selection ?? card.engine.modelSelection : newSelection;
  const handleThreadModelChange = modelChange.change
    ? (next: Selection) => {
        if (card && !card.machine) writePersistedLastUsedModel(next);
        modelChange.change?.(next);
      }
    : null;
  const usage = useProviderUsage(displayedSelection);
  const contextUsage = view?.usage?.usage ?? card?.contextUsage ?? null;
  const locale = useWebLocale();
  const statusBanners = useMemo(
    () =>
      deriveStatusBanners({
        connection: snap.connection,
        everConnected: snap.everConnected,
        disconnectCount: snap.disconnectCount,
        intentionallyClosed: snap.intentionallyClosed,
        demo: snap.demo,
        fenced,
        // This host's quota is not another machine's (its own account and limits): none for a remote thread or draft.
        providerUsage: (card ? card.machine : newTarget.machine) ? null : usage,
        lines: view?.lines,
        cardStatus: card?.status ?? null,
        locale,
      }),
    [snap.connection, snap.everConnected, snap.disconnectCount, snap.intentionallyClosed, snap.demo, fenced, usage, view?.lines, card?.status, card, newTarget.machine, locale],
  );
  // The new thread's project (v1 draft hero): its folder is start_thread's cwd, and choosing it applies its default model
  // as v1 applies project defaults to a fresh draft.
  useEffect(() => {
    const m = newTarget.modelSelection;
    if (m) setNewSelection({ instanceId: m.instanceId, model: m.model, ...(m.options ? { options: m.options.map((o) => ({ id: o.id, value: o.value })) } : {}) });
    // Keyed by value (project + default), so a re-sent projects frame keeps a model the person picked.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [newTarget.modelKey]);
  // Runtime mode (v1 ComposerFooterModeControls): a new thread starts in Full access (owner 2026-11-29, goat2 2bcd4d9);
  // an open thread shows its own mode, and a change applies from its next turn (change_thread runtimeMode).
  const [newRuntimeMode, setNewRuntimeMode] = useState<RuntimeModeKnown>("full-access");
  const [modePending, setModePending] = useState<{ threadId: string; mode: RuntimeModeKnown } | null>(null);
  const cardMode = card?.engine.runtimeMode;
  useEffect(() => { if (modePending && (modePending.threadId !== card?.id || modePending.mode === cardMode)) setModePending(null); }, [modePending, card?.id, cardMode]);
  const runtimeMode = card ? (modePending?.threadId === card.id ? modePending.mode : card.engine.runtimeMode) : newRuntimeMode;
  const changeRuntimeMode = (mode: RuntimeModeKnown) => {
    if (!card) { setNewRuntimeMode(mode); return; }
    if (mode === runtimeMode) return;
    const threadId = card.id;
    setModePending({ threadId, mode });
    void run({ type: "change_thread", threadId, runtimeMode: mode, ...threadMachine }).then((r) => {
      if (!r.ok) setModePending((p) => (p?.threadId === threadId && p.mode === mode ? null : p));
    });
  };
  const [newInteractionMode, setNewInteractionMode] = useState<"default" | "plan">("default");
  const [interactionPending, setInteractionPending] = useState<{ threadId: string; mode: "default" | "plan" } | null>(null);
  const effectiveCardMode = card?.interactionMode === "plan" ? "plan" : "default";
  // ratchet-allow react-effect-hooks -- Clear optimistic state when the host acknowledges the mode or the thread changes.
  useEffect(() => {
    if (interactionPending && (interactionPending.threadId !== card?.id || interactionPending.mode === effectiveCardMode)) setInteractionPending(null);
  }, [interactionPending, card?.id, effectiveCardMode]);
  const planModeEnabled = interactionModeAvailable({
    bot: card?.kind === "bot",
    remote: Boolean(card ? card.machine : newTarget.machine),
    supported: providerEntries?.find((p) => p.instanceId === displayedSelection?.instanceId)?.planMode?.supported === true,
  });
  const interactionMode = !planModeEnabled ? "default" : card
    ? (interactionPending?.threadId === card.id ? interactionPending.mode : effectiveCardMode)
    : newInteractionMode;
  const changeInteractionMode = (mode: "default" | "plan") => {
    if (!planModeEnabled) return;
    if (!card) { setNewInteractionMode(mode); return; }
    if (mode === interactionMode) return;
    const threadId = card.id;
    setInteractionPending({ threadId, mode });
    void run({ type: "change_thread", threadId, interactionMode: mode, ...threadMachine }).then((r) => {
      if (!r.ok) setInteractionPending((p) => p?.threadId === threadId && p.mode === mode ? null : p);
    });
  };
  const busy = useRef(false);
  const [submitting, setSubmitting] = useState(false);
  const startPending = useSyncExternalStore(client.subscribeStart, client.isStartPending, client.isStartPending);
  // P3-D + S2-15: a main thread's diff line comments and browser annotations wait above its input and go out with the next message.
  const reviewComments = lineComments.useThreadComments(card && !card.sideChatOf && sideChatOf === undefined && !editing ? card.id : null);
  const browserAnnotations = previewAnnotations.useThreadAnnotations(card && !card.sideChatOf && sideChatOf === undefined && !editing ? card.id : null);
  const uploads = useComposerAttachmentUploads({ threadId: card?.id ?? null, machine: card?.machine ?? null });
  // Needs-you dock: the thread's asks are answered in the composer's top drawer; the timeline keeps the concise record.
  const dock = useComposerDock({
    threadId: card?.id ?? null,
    ...(card?.machine ? { machine: card.machine } : {}),
    openRequests: card ? thread.openRequests : [],
    requestItems: thread.requestItems,
    hasOlder: thread.hasOlder,
    draft,
    setDraft,
    suspended: editing !== null,
    ...(bot?.name ? { botName: bot.name } : {}),
    ...(onOpenComputerUseSettings ? { onOpenComputerUseSettings } : {}),
    locale,
  });
  copyOutboxToComposerRef.current = (rawText: string) => {
    const collapsed = collapseV1CapabilityContextForDraft(rawText);
    if (editing !== null) {
      setEditing(null);
      setEditingBlocks("");
      setEditingDraft("");
    }
    dock.onInput(collapsed);
    requestAnimationFrame(() => {
      inputRef.current?.focusAtEnd();
    });
  };
  const isRemoteThread = card?.machine != null || (viewId !== null && threadKeyParts(viewId) !== null);
  const cuaScopeKey = card?.machine ? `${viewId ?? card.id}:${card.machine.nodeId}` : (viewId ?? "");
  const [remoteCuaStop, setRemoteCuaStop] = useState<ScopedRemoteCuaStop | null>(null);
  const effectiveCuaStop = resolveThreadEmergencyStopState({
    isRemoteThread,
    scopeKey: cuaScopeKey,
    localState: snap.computerUseState,
    remoteStop: remoteCuaStop,
  });
  const handleStopComputerUse = async (reason?: string): Promise<CommandResult> => {
    const targetMachine = card?.machine;
    const targetScopeKey = cuaScopeKey;
    const result = await sendComputerUseControl(client, "stop", targetMachine, reason);
    if (targetMachine && result.ok) {
      const trimmedReason = reason !== undefined && reason.trim().length > 0 ? reason.trim() : null;
      setRemoteCuaStop({
        scopeKey: targetScopeKey,
        reason: trimmedReason,
        stoppedAt: Date.now(),
      });
    }
    return result;
  };
  const handleResumeComputerUse = async (): Promise<CommandResult> => {
    const targetMachine = card?.machine;
    const targetScopeKey = cuaScopeKey;
    const result = await sendComputerUseControl(client, "resume", targetMachine);
    if (targetMachine && result.ok) {
      setRemoteCuaStop((prev) => (prev?.scopeKey === targetScopeKey ? null : prev));
    }
    return result;
  };
  const showCuaStrip = hasActiveComputerUseStrip({
    emergencyStopped: effectiveCuaStop.emergencyStopped,
    cursorPhase: desktopCursor?.phase ?? null,
    cursorTargetId: desktopCursor?.targetId ?? null,
    cursorNeedsYou: desktopCursor?.needsYou === true,
    dockState: dock.cuaState,
  });
  const returningToBotRef = useRef(false);
  const handleReturnToBot = async () => {
    if (returningToBotRef.current) return;
    returningToBotRef.current = true;
    try {
      const openHandoff = card
        ? thread.openRequests.find((req) => req.kind === "handoff")
        : undefined;
      await executeReturnToBotAction({
        cardId: card?.id ?? null,
        cursorThreadKey: viewId,
        resumeComputerUsePause: dock.resumeComputerUsePause,
        openHandoffRequestId: openHandoff?.requestId ?? null,
        emergencyStopped: effectiveCuaStop.emergencyStopped,
        resolveHandoff: (threadId, requestId) =>
          run({ type: "resolve_request", threadId, requestId, outcome: "accept", ...(card?.machine ? { machine: card.machine } : {}) }),
        resumeComputerUse: handleResumeComputerUse,
        clearThreadAgentCursor: (threadKey) => client.clearThreadAgentCursor(threadKey),
        setError,
        translate: (key) => webT(key, undefined, locale),
      });
    } finally {
      returningToBotRef.current = false;
    }
  };
  const followUpBehavior = useFollowUpBehavior();
  const remoteThreadContextSupported = useRemoteThreadContextSupported(client);
  // A follow-up to an open thread, from this composer or from its side chat's Send to main thread: while a model change
  // is pending the text stays where it is (sending would race the change); an open approval is declined only when the
  // message really goes out (the dock first), then the text goes out under followUpBehavior (preserving card "collect").
  const followUp = async (
    target: ThreadCard,
    text: string,
    options?: {
      readonly alternateModifier?: boolean;
      readonly attachments?: ReadonlyArray<ChatAttachmentInput>;
      readonly contextRecords?: ReadonlyArray<ComposerContextRecord>;
    },
  ): Promise<boolean> => {
    // Lane C C5-3: the host takes nothing for a fenced thread; the text stays in the composer.
    if (target.fenced !== undefined && target.fenced !== null) { setError(FENCED_TEXT); return false; }
    if (modelChangePending(target.id)) return false;
    if (!(await dock.beforeSend(text))) return false;
    if (modelChangePending(target.id)) return false;
    setError(null);
    client.sendMessage(
      { threadId: target.id, ...(target.machine ? { machine: target.machine } : {}) },
      text,
      followUpModeOf(target, {
        followUpBehavior,
        running,
        alternateModifier: options?.alternateModifier,
      }),
      options?.attachments,
      options?.contextRecords,
    );
    return true;
  };
  const submit = async (options?: { readonly alternateModifier?: boolean }) => {
    if (busy.current) return;
    const snapshot = composer.snapshotForSend();
    if (!editing) {
      const unsupportedRemote = remoteThreadContextUnsupportedError(
        snapshot.contextRecords,
        remoteThreadContextSupported,
        locale,
      );
      if (unsupportedRemote) {
        setError(unsupportedRemote);
        return;
      }
    }
    // `/side …` in a main thread opens its side chat with the question instead of sending (v1 useComposerSend.ts:800-818;
    // over an open question it leaves the question pending, v1 sideChatFromComposer.ts:33-67). A side chat has none.
    if (!editing && card && !card.sideChatOf && composer.largePastes.length === 0 && uploads.items.length === 0) {
      const command = onSideCommand ? sideChat.sideChatCommand(snapshot.text) : null;
      if (command) {
        if (onSideCommand?.(command.prompt, snapshot.contextRecords)) {
          setError(null);
          composer.clearAfterSend(snapshot.text);
        }
        return;
      }
    }
    if (!editing && planModeEnabled && dock.active !== "question" && uploads.items.length === 0 && composer.largePastes.length === 0 && reviewComments.length === 0 && browserAnnotations.length === 0) {
      const command = parseStandaloneComposerSlashCommand(snapshot.text);
      if (command) { changeInteractionMode(command); composer.clearAfterSend(snapshot.text); return; }
    }
    // A question in the dock: Enter answers it (Next question / Submit). Editing a queued message never touches the dock.
    if (!editing && dock.active === "question") { await dock.beforeSend(snapshot.text); return; }
    if (!editing && (uploads.pending || uploads.hasFailed)) return;
    const expanded = editing !== null ? expandV1CapabilityChipsForSend(trimComposerMessage(inputRef.current?.getValue() ?? editingDraft)) : trimComposerMessage(composer.buildSubmitPayload(snapshot.text));
    const sentAttachments = editing !== null ? [] : uploads.attachments;
    if (!editing && isPlainCompactCommand(expanded, sentAttachments, snapshot.contextRecords, activeProviderDriver) && reviewComments.length === 0 && browserAnnotations.length === 0 && !hasCompactableConversation(view, card)) {
      setError(webT(card && card.hasDeliveredConversation === undefined ? "context.historyUnknown" : "context.startFirst", undefined, locale));
      return;
    }
    if (!expanded && (editing !== null || (reviewComments.length === 0 && browserAnnotations.length === 0 && sentAttachments.length === 0))) return;
    if (!editing && card && modelChangePending(card.id)) return;
    busy.current = true; setSubmitting(true);
    try { await submitText(expanded, snapshot, sentAttachments, options); } finally { busy.current = false; if (mounted.current) setSubmitting(false); }
  };
  const submitText = async (
    text: string,
    snapshot: {
      readonly text: string;
      readonly largePastes: typeof composer.largePastes;
      readonly contextRecords: ReadonlyArray<ComposerContextRecord>;
    },
    sentAttachments: ReadonlyArray<ChatAttachmentInput>,
    options?: { readonly alternateModifier?: boolean },
  ) => {
    if (editing && card) {
      // P3-D: a queued message's line comments stay with it (they were set aside while its text was edited).
      const r = await run({ type: "edit_queued", threadId: card.id, ...threadMachine, inputId: editing, text: lineComments.join(text, editingBlocks) });
      if (r.ok && mounted.current) { setEditing(null); setEditingBlocks(""); setEditingDraft(""); }
      return;
    }
    if (card) {
      // P3-D + S2-15: the thread's line comments and browser annotations ride after the text (v1 legacy send); only those sent are cleared.
      const sentComments = reviewComments;
      const sentAnnotations = browserAnnotations;
      const outgoingText = appendSnapShotContextToMessage(
        lineComments.messageWith(previewAnnotations.messageWith(text, sentAnnotations), sentComments),
        uploads.items,
      );
      // Text typed while the approval was being declined stays; failed sends preserve draft + largePastes.
      if (await followUp(card, outgoingText, { ...options, ...(sentAttachments.length > 0 ? { attachments: sentAttachments } : {}), ...(snapshot.contextRecords.length > 0 ? { contextRecords: snapshot.contextRecords } : {}) })) {
        if (!card.machine && displayedSelection) writePersistedLastUsedModel(displayedSelection);
        setError(null);
        if (text) composer.recordSent(text);
        composer.clearAfterSend(snapshot.text, snapshot.largePastes);
        if (sentAttachments.length > 0) uploads.clearSent(sentAttachments.map((a) => a.id));
        lineComments.remove(card.id, sentComments.map((comment) => comment.id));
        previewAnnotations.remove(card.id, sentAnnotations.map((annotation) => annotation.id));
      } else {
        composer.restoreAfterFailedSend(snapshot);
      }
      return;
    }
    // Fast stated for a model with a Fast switch, as the chip shows it (v1 withImplicitFastModeDefault).
    // The model must be one an enabled provider lists now (startableSelection); otherwise say why and keep the text.
    const startable = startableSelection(newSelection, providerEntries, newTarget.machine ? null : providersRefused);
    if (!startable.ok) { setError(startable.reason); return; }
    if (!newTarget.machine) writePersistedLastUsedModel(startable.selection);
    const outgoingText = appendSnapShotContextToMessage(text, uploads.items);
    const title = (text || sentAttachments[0]?.name || "Attachment").slice(0, 80);
    const body = { type: "start_thread" as const, kind: "user" as const, title, modelSelection: selectionToSend(startable.selection, providerEntries ?? []), runtimeMode: newRuntimeMode, ...(planModeEnabled ? { interactionMode: newInteractionMode } : {}), text: outgoingText, ...(sentAttachments.length > 0 ? { attachments: [...sentAttachments] } : {}), ...(snapshot.contextRecords.length > 0 ? { contextRecords: [...snapshot.contextRecords] } : {}), ...(newTarget.machine ? { machine: newTarget.machine } : {}), ...(newTarget.cwd ? { cwd: newTarget.cwd } : {}), ...(newTarget.projectId ? { projectId: newTarget.projectId } : {}), ...(newTarget.workspaceStrategy ? { workspaceStrategy: newTarget.workspaceStrategy } : {}) };
    setError(null);
    const r = await client.startThread(body);
    // Clear persisted __new_thread__ draft on success even if the user switched away while start_thread was in flight.
    if (r.ok && r.value?.threadId) {
      if (text) composer.recordSent(text);
      composer.clearAfterSend(snapshot.text, snapshot.largePastes);
      if (sentAttachments.length > 0) uploads.clearSent(sentAttachments.map((a) => a.id));
      resetNewThreadWorkspace();
      if (newTarget.machine) {
        shortcutActionToast("success", webT("thread.remoteStarted", { name: newTarget.machine.name || newTarget.machine.nodeId }, locale));
        // The wait runs outside the busy section: the composer is free again as soon as the start is accepted.
        void waitForRemoteThread(() => client.getSnapshot().state.cards, r.value.threadId, newTarget.machine, () => mounted.current)
          .then((remoteKey) => { if (remoteKey && mounted.current) { replaceNextPlace(); onStarted(remoteKey); } });
      }
      else if (mounted.current) { replaceNextPlace(); onStarted(r.value.threadId); }
    } else if (!r.ok) {
      if (mounted.current) setError(r.error?.message ?? "The host did not take this.");
      composer.restoreAfterFailedSend(snapshot);
    }
  };
  const summarizeContext = (raw: string) => {
    const rev = lineComments.split(raw);
    const ann = previewAnnotations.split(rev.text);
    const parts = [
      ann.text,
      ann.count > 0 ? (ann.count === 1 ? "1 annotation" : `${ann.count} annotations`) : "",
      rev.count > 0 ? (rev.count === 1 ? "1 line comment" : `${rev.count} line comments`) : "",
    ].filter(Boolean);
    return parts.join(" · ") || raw;
  };
  const queued = handoff.queued;
  // Queue edits (edit/reorder/promote/resume/cancel) have no machine field and the host forwards none of them to a
  // thread's machine (crates/goat2-host-core/src/core/commands.rs is_remote_control): say so instead of sending them here.
  const remoteQueueReason = remoteLocked && card?.machine ? webT("thread.remoteQueueUnavailable", { machine: card.machine.name || card.machine.nodeId }, locale) : null;
  const queueRun: typeof run = remoteQueueReason === null ? run : async () => {
    setError(remoteQueueReason);
    return { type: "command_result", reqId: "", ok: false, error: { code: "failed_precondition", reason: "remote_unsupported", message: remoteQueueReason, retryable: false } };
  };
  const queuedBanner =
    queued.length > 0 && card ? (
      <QueuedMessages
        key={card.id}
        queued={queued}
        threadId={card.id}
        machine={card.machine}
        running={running}
        canPromoteToSteer={card.canPromoteToSteer}
        run={queueRun}
        editingInputId={editing}
        onCancelEdit={() => {
          setEditing(null);
          setEditingBlocks("");
          setEditingDraft("");
        }}
        expanded={queueOpen}
        onExpandedChange={setQueueOpen}
        remoteLockedReason={remoteQueueReason}
        displayText={(text) => summarizeContext(collapseV1CapabilityContextForDraft(text))}
        edit={(q) => {
          if (remoteQueueReason !== null) {
            setError(remoteQueueReason);
            return;
          }
          const reviewParts = lineComments.split(q.text);
          const annParts = previewAnnotations.split(reviewParts.text);
          setEditing(q.inputId);
          setEditingBlocks([annParts.blocks, reviewParts.blocks].filter(Boolean).join("\n\n"));
          setEditingDraft(collapseV1CapabilityContextForDraft(annParts.text));
        }}
      />
    ) : null;
  const canSend = (editing !== null ? editingDraft.trim() !== "" : (composer.hasContent || reviewComments.length > 0 || browserAnnotations.length > 0 || uploads.attachments.length > 0) && !uploads.pending && !uploads.hasFailed) && !submitting && (card !== null || !startPending);
  // v1 ChatComposer.tsx:3776-3785: a `/side …` draft in a main thread is a local command, so the composer shows its plain
  // Send (which opens the side chat) instead of the running turn's Stop (lifted composerSideChatPresentation.ts).
  const sideChatAvailable = card !== null && !card.sideChatOf && !editing && onSideCommand !== undefined;
  const canFork = card !== null && !card.sideChatOf && !editing;
  const [modelPickerNonce, setModelPickerNonce] = useState(0);
  useEffect(() => {
    if (hidden) return;
    return subscribeModelPickerToggle(({ inSideChat }) => {
      if (splitPane) {
        if (!document.activeElement?.closest("[data-split-thread-pane]")) return false;
        setModelPickerNonce((n) => n + 1);
        return true;
      }
      if (Boolean(sideChatOf) !== inSideChat) return false;
      setModelPickerNonce((n) => n + 1);
      return true;
    });
  }, [sideChatOf, hidden, splitPane]);
  const activeProvider = providerEntries?.find((p) => p.instanceId === displayedSelection?.instanceId);
  const activeProviderDriver = activeProvider?.driver ?? null;
  const providerCwd = card ? effectiveThreadCwd(card) : (newTarget.machine ? null : (newTarget.cwd ?? null));
  // Workspace provider commands are listed by this host for a folder; a remote thread's folder is on its machine.
  const workspaceCommands = useV1ProviderCommands(activeProvider, card?.machine ? null : providerCwd);
  const engineSelection = card?.engine.modelSelection ?? displayedSelection;
  const engineProvider = providerEntries?.find((p) => p.instanceId === engineSelection?.instanceId) ?? null;
  const contextFallbackMaxTokens = resolveContextWindowFallbackMaxTokens(engineSelection, providerEntries);
  const contextModelName = resolveContextWindowModelDisplayName(engineSelection, providerEntries);
  const modelPending = useModelChangePending(card?.id ?? null);
  const compactDisabledReason = !hasCompactableConversation(view, card) ? webT(card && card.hasDeliveredConversation === undefined ? "context.historyUnknown" : "context.startFirst", undefined, locale)
    : snap.connection !== "open" ? webT("context.offline", undefined, locale)
    : modelPending ? webT("context.waitModel", undefined, locale)
    : editing !== null ? webT("context.finishEditing", undefined, locale)
    : dock.active !== null ? webT("context.answerRequest", undefined, locale)
    : fenced || prepFailed ? webT("context.cannotAccept", undefined, locale)
    : null;
  const compaction = useManualCompaction({ threadId: card?.id ?? null, machine: card?.machine ?? null, provider: engineProvider, disabledReason: compactDisabledReason });
  const triggers = useV1ComposerTriggers({
    cwd: providerCwd,
    ...pullRequestSearchContext(card, newTarget.cwd ?? null, newTarget.machine ?? null),
    threadId: viewId,
    providers: providerEntries,
    providerDriver: activeProviderDriver,
    providerSlashCommands: workspaceCommands.commands,
    providerSkills: workspaceCommands.skills,
    compactSlashCommandAvailable: Boolean(compaction.onCompact && !compaction.compactDisabled && thread.openRequests.length === 0 && uploads.items.length === 0 && composer.contextRecords.length === 0 && reviewComments.length === 0 && browserAnnotations.length === 0 && /^\/\S*$/.test(draft)),
    sideChatAvailable,
    canFork,
    interactionModeEnabled: planModeEnabled,
    onInteractionModeChange: changeInteractionMode,
    suspended: editing !== null || dock.active === "question" || dock.inputDisabled,
    editorRef: inputRef,
    onOpenModelPicker: () => setModelPickerNonce((n) => n + 1),
    ...(onOpenComputerUseSettings ? { onOpenComputerUseSettings } : {}),
    onForkThread: () => {
      if (!card || card.sideChatOf) return;
      // The machine-scoped key: a bare id would fork a local thread with the same id (fork_thread is not forwarded).
      void forkOperation({ client, threadId: threadKey(card.id, card.machine), open: onStarted });
    },
  });
  // Close Prompt Stash menu automatically whenever a composer trigger popover opens so both never compete.
  useEffect(() => {
    if (triggers.open) composer.setStashMenuOpen(false);
  }, [triggers.open, composer.setStashMenuOpen]);
  const runningPrimary = running && !sideChat.composerTextIsLocal(draft, sideChatAvailable);
  // A main thread's composer publishes its follow-up path for its side chat's Send to main thread, with the reason it
  // could not send a follow-up now: its Send answers an open question instead, a model change is still pending, or an
  // open approval cannot be declined while the host is not connected.
  const followUpBlocked = dock.active === "question" ? "Answer the main thread's question first."
    : modelPending ? "The main thread's model change is still being applied."
    : dock.active === "approval" && snap.connection !== "open" ? "Not connected: the main thread's approval cannot be declined yet."
    : null;
  const followUpRef = useRef(followUp);
  followUpRef.current = followUp;
  const cardRef = useRef(card);
  cardRef.current = card;
  // Ask's insert goes through the same path as typing (dock.onInput), so an open question's typed answer follows it.
  const typeRef = useRef({ draft, onInput: dock.onInput });
  typeRef.current = { draft, onInput: dock.onInput };
  // The new-thread page publishes too (under NEW_THREAD_COMPOSER), so a Browser tab's Ask can start a thread about a page;
  // it has no thread to follow up yet, so its send never goes out (only a real thread's composer is asked to send).
  const publishes = card === null ? sideChatOf === undefined : !card.sideChatOf && sideChatOf === undefined;
  useEffect(() => {
    if (!publishes) return;
    return publishMainComposer(card?.id ?? NEW_THREAD_COMPOSER, {
      blocked: card ? followUpBlocked : webT("context.startFirst", undefined, locale),
      send: (text, options) =>
        cardRef.current
          ? followUpRef.current(
              cardRef.current,
              text,
              options?.contextRecords?.length ? { contextRecords: options.contextRecords } : undefined,
            )
          : Promise.resolve(false),
      getDraft: () => typeRef.current.draft,
      focusAtEnd: () => inputRef.current?.focusAtEnd(),
      // P3-B Ask: the text joins the draft and the composer takes focus with the caret at the end.
      insert: (text) => {
        const typed = typeRef.current;
        typed.onInput(draftWithInsert(typed.draft, text));
        requestAnimationFrame(() => {
          inputRef.current?.focusAtEnd();
        });
      },
      // Wave B-2 "Edit from here": replaces the draft with the chosen message and focuses the composer.
      replaceDraft: (text) => {
        typeRef.current.onInput(text);
        requestAnimationFrame(() => {
          inputRef.current?.focusAtEnd();
        });
      },
    });
  }, [publishes, card?.id, followUpBlocked]);
  // "Send to main thread" (owner, P3-T wp5b; v1 has none): the typed text goes to the main thread as one input, prefixed,
  // through the main thread's own composer path (mainComposer.ts): its dock first, then its follow-up rule, through the
  // same outbox. The button is disabled, with the main composer's reason, whenever that composer could not send.
  const mainComposer = useMainComposer(sideChatOf?.id ?? null);
  const toMainBlocked = sideChatOf === undefined ? null : mainComposer === null ? "The main thread is not open." : mainComposer.blocked;
  const [sendingToMain, setSendingToMain] = useState(false);
  const canSendToMain = sideChatOf !== undefined && !editing && composer.hasContent && toMainBlocked === null && !sendingToMain;
  const sendToMain = async () => {
    const snapshot = composer.snapshotForSend();
    const text = composer.buildSubmitPayload(snapshot.text).trim();
    if (!canSendToMain || !mainComposer || !text) return;
    const unsupportedRemote = remoteThreadContextUnsupportedError(
      snapshot.contextRecords,
      remoteThreadContextSupported,
      locale,
    );
    if (unsupportedRemote) {
      setError(unsupportedRemote);
      return;
    }
    setSendingToMain(true);
    try {
      if (await mainComposer.send(`${FROM_SIDE_CHAT_PREFIX} ${text}`, snapshot.contextRecords.length > 0 ? { contextRecords: snapshot.contextRecords } : undefined)) {
        setError(null);
        composer.clearAfterSend(snapshot.text, snapshot.largePastes);
      }
    } finally { if (mounted.current) setSendingToMain(false); }
  };
  const toMain = sideChatOf ? (
    // An icon button beside send (the side panel's composer is narrow); the name is in its aria-label.
    <button
      type="button"
      data-send-to-main=""
      aria-label={toMainBlocked ? webT("thread.sendToMainBlocked", { reason: toMainBlocked }, locale) : webT("thread.sendToMain", undefined, locale)}
      aria-disabled={!canSendToMain}
      onClick={() => void sendToMain()}
      className="cursor-pointer transition-colors hover:bg-black/[0.04] focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring dark:hover:bg-white/[0.08]"
      style={{ alignItems: "center", background: "transparent", border: "0.5px solid var(--goat2-card-border, #E2E2E2)", borderRadius: 9999, display: "flex", flexShrink: 0, height: 28, justifyContent: "center", opacity: canSendToMain ? 1 : 0.4, padding: 0, width: 28 }}
    >
      <svg width="16" height="16" viewBox="0 0 24 24" aria-hidden="true"><path d="M9 14L4 9l5-5M4 9h10.5a5.5 5.5 0 0 1 0 11H11" fill="none" stroke="var(--goat2-ink, #0D0D0D)" strokeWidth="1.75" strokeLinecap="round" strokeLinejoin="round" /></svg>
    </button>
  ) : null;
  const macPlatform = typeof navigator !== "undefined" && /mac|iphone|ipad|ipod/i.test(navigator.platform);
  const sendLabels = followUpSendButtonLabels({
    editing: editing !== null,
    running: runningPrimary,
    card,
    followUpBehavior,
    macPlatform,
  });
  const canDropThreadContext = editing === null && dock.active !== "question" && !dock.inputDisabled;
  const handleDropThreadContext = (refs: ReadonlyArray<V1DroppedThreadContextRef>) => {
    const cards = client.getSnapshot().state.cards;
    const activeHost = card?.machine?.nodeId;
    const chips = refs
      .filter((ref) => {
        const id = ref.threadId.trim();
        const host = ref.environmentId?.trim();
        const remoteHost = host && host !== "goat2-local" ? host : undefined;
        return id.length > 0 && !(id === card?.id && remoteHost === activeHost);
      })
      .map((ref) => {
        const host = ref.environmentId?.trim();
        const remoteHost = host && host !== "goat2-local" ? host : undefined;
        const targetCard = remoteHost ? cards[threadKey(ref.threadId, { nodeId: remoteHost })] : cards[ref.threadId];
        const title = ref.title?.trim() || targetCard?.title || ref.threadId;
        const machine = remoteHost ? (targetCard?.machine ?? { nodeId: remoteHost, name: remoteHost }) : undefined;
        return createV1ThreadChipInsertion(ref.threadId, title, machine);
      });
    if (chips.length > 0) inputRef.current?.insertChips(chips);
  };
  const stopState = usePersistentComposerStop({
    threadKey: viewId,
    rawThreadId: card?.id ?? null,
    activeRunId,
    running: runningPrimary,
    fenced,
    onStop: () => (card ? run({ type: "stop_thread", threadId: card.id, ...(card.machine ? { machine: card.machine } : {}) }) : Promise.resolve({ ok: false })),
  });
  const heldNativeTurnId =
    card && (!card.machine || remoteMoreCommands) && card.startHold?.reason === "unowned_turn"
      ? (card.startHold.nativeTurnId ?? null)
      : null;
  const handleStopHeldTurn = async (nativeTurnId: string) => {
    if (!card || (card.machine && !remoteMoreCommands) || stoppingHeldTurn) return;
    setStoppingHeldTurn(true);
    try {
      const r = await run({ type: "stop_held_turn", threadId: card.id, nativeTurnId, ...(card.machine ? { machine: card.machine } : {}) });
      if (!mounted.current) return;
      if (!r.ok) {
        setError(r.error?.message || "Could not stop the Codex turn.");
        return;
      }
      const outcome = r.value?.stopHeldTurnOutcome;
      if (outcome === "none") {
        setError("That Codex turn no longer holds this thread.");
      }
    } finally {
      if (mounted.current) setStoppingHeldTurn(false);
    }
  };
  const handleStopBackgroundWork = async () => {
    if (!card || stoppingBackgroundWork || running || fenced) return;
    setStoppingBackgroundWork(true);
    try {
      await stopParentBackgroundWork({
        parentCard: card,
        cards: effectiveCards,
        run,
      });
    } finally {
      if (mounted.current) setStoppingBackgroundWork(false);
    }
  };
  const handleGoalControl = async (action: import("@goat2/contracts-rs").GoalControlAction, failureMessage: string) => {
    if (!card || goalControlPending) return;
    setGoalControlPending(true);
    try {
      const r = await run({
        type: "goal_control",
        threadId: card.id,
        action,
        ...(card.machine ? { machine: card.machine } : {}),
      });
      if (!mounted.current) return;
      if (!r.ok) {
        setError(r.error?.message || failureMessage);
      } else {
        setError(null);
      }
    } finally {
      if (mounted.current) setGoalControlPending(false);
    }
  };
  const handleRestoreBranch = (branch: string) => {
    if (!localBranchCwd || restoringBranch) return;
    setRestoringBranch(true);
    void client
      .gitCheckoutBranch({ cwd: localBranchCwd, branch })
      .then((res) => {
        if (!mounted.current) return;
        if (res.ok) {
          setCheckoutBranchState({ cwd: localBranchCwd, branch });
          setError(null);
        } else {
          setError(res.error?.message ?? "Failed to restore branch.");
        }
      })
      .finally(() => {
        if (mounted.current) setRestoringBranch(false);
      });
  };
  const hostRunStop =
    !fenced &&
    card?.runStop &&
    ((running && activeRunId !== null && card.runStop.runId === activeRunId) ||
      (card.runStop.background && card.runStop.unresponsiveAt !== undefined))
      ? {
          state: card.runStop.unresponsiveAt !== undefined ? ("unresponsive" as const) : ("stopping" as const),
          runId: card.runStop.runId,
          requestedAt: card.runStop.requestedAt,
          background: card.runStop.background,
          cloud: false,
          forceStopSupported: false,
        }
      : null;
  const activeRunStop =
    hostRunStop !== null
      ? stopState.runStop?.state === "unresponsive" &&
        stopState.runStop.runId === hostRunStop.runId &&
        hostRunStop.state !== "unresponsive"
        ? { ...hostRunStop, state: "unresponsive" as const }
        : hostRunStop
      : stopState.runStop;
  const effectiveStopButton = {
    isStopping:
      activeRunStop?.state === "unresponsive"
        ? false
        : stopState.isStopping || hostRunStop?.state === "stopping",
    requestStop:
      hostRunStop?.state === "unresponsive" && card
        ? () => void run({ type: "stop_thread", threadId: card.id, ...(card.machine ? { machine: card.machine } : {}) })
        : stopState.requestStop,
  };
  // While a turn runs, a single circular primary action slot switches between Send (when sendable draft content
  // exists and the turn is not stopping, steering/queuing while Esc remains active) and Stop (empty or stopping).
  const hasRunningDraft =
    composer.hasContent ||
    editing !== null ||
    reviewComments.length > 0 ||
    browserAnnotations.length > 0 ||
    uploads.attachments.length > 0;
  const stopRequested = effectiveStopButton.isStopping || activeRunStop !== null;
  const showStop = Boolean(runningPrimary && card && (!hasRunningDraft || stopRequested));
  const primaryActionButton = (
    <ComposerPrimaryActionButton
      mode={showStop ? "stop" : "send"}
      canSend={canSend}
      sendAriaLabel={sendLabels.ariaLabel}
      sendTitle={sendLabels.title}
      onSend={(opts) => void submit(opts)}
      stop={effectiveStopButton}
    />
  );
  const sendButton = toMain
    ? <div style={{ display: "flex", gap: 6, alignItems: "center" }}>{toMain}{primaryActionButton}</div>
    : primaryActionButton;
  return (
    <div data-thread-main="" style={{ boxSizing: "border-box", containerType: "inline-size", display: "flex", flex: 1, flexDirection: "column", minHeight: 0, minWidth: 0, overflow: "clip", position: "relative", width: "100%" }}>
      {!card && startPending && <div role="status" style={{ padding: "8px 16px" }}>{webT("thread.starting", undefined, locale)}</div>}
      {/* v1 ChatView's conversation area (ChatView.tsx:3458-3461) holds v1's MessagesTimeline, which scrolls, pins
          to the end and pages older history itself. */}
      {card && view?.subscriptionError ? (
        <div role="alert" style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 12, margin: 16, padding: "10px 14px", borderRadius: 10, border: "1px solid var(--goat2-danger-border)", backgroundColor: "var(--goat2-surface-subtle)", color: "var(--goat2-ink)", fontSize: 13, lineHeight: "18px" }}>
          <span style={{ minWidth: 0, overflowWrap: "anywhere" }}>{view.subscriptionError}</span>
          <button type="button" className="goat2-btn goat2-btn--sm" onClick={() => client.retryThreadView(viewId!)}>
            {webT("status.action.retry", undefined, locale)}
          </button>
        </div>
      ) : card && view && empty !== undefined && agents.counts.total === 0 && agents.nativeAgentsDropped === 0 && outbox.length === 0 && !view.lines.some((line) => line.type === "input.accepted")
        && (view.caughtUp || card.latestAnswerExcerpt === "") ? empty
        : card && view && settled.replaying && settled.lines.length === 0 && outbox.length === 0 && thread.starting.length === 0 ? <TimelineReplaySkeleton />
        : card && view ? (
        // v1 CSS is scoped to [data-v1] descendants, so the boundary itself is laid out inline.
        <V1Boundary data-timeline={card.id} style={{ display: "flex", flex: 1, flexDirection: "column", minHeight: 0, minWidth: 0 }}>
          <div className="relative flex min-h-0 min-w-0 flex-1 flex-col bg-background">
          <V1ThreadTimeline parentThreadLink={card.parent ? { threadId: threadKey(card.parent.threadId, card.machine), title: parentCard?.title ?? webT("thread.parentFallbackTitle", undefined, locale) } : null} forkedFromLink={!card.parent && card.forkedFrom ? { threadId: threadKey(card.forkedFrom.threadId, card.machine), title: forkedFromCard?.title ?? webT("thread.parentFallbackTitle", undefined, locale) } : null} enableFind threadId={threadKey(card.id, card.machine)} threadMachineProviders={card.machine ? threadMachineProviders.entries : null} lines={settled.lines} streaming={fenced ? NO_STREAMING : view.streaming} stopped={fenced} streamKinds={view.streamKinds} running={fenced ? NO_RUNNING : view.running} onOpenThread={onStarted}
            enableTurnFork={!card.sideChatOf && card.kind !== "bot" && !fenced}
            enableCheckpointRollback={!card.sideChatOf && card.kind !== "bot" && !fenced && Boolean(effectiveThreadCwd(card))}
            onSetComposerDraft={(text) => {
              dock.onInput(text);
              requestAnimationFrame(() => {
                inputRef.current?.focusAtEnd();
              });
            }}
            botName={bot?.name ?? null} locale={locale}
            conversationSubagents={agents.entries}
            {...(sideChatOf === undefined ? { onOpenAgentsPanel: (selectedAgentKey?: string) => agentPanel.openAgents(selectedAgentKey) } : {})}
            cwd={effectiveThreadCwd(card) ?? undefined} isCompacting={compaction.compacting} awaitingUser={dock.active === "approval" ? "approval" : dock.active === "question" ? "input" : null} awaitingRequestId={dock.activeRequestId}
            history={{ hasOlder: thread.hasOlder, loading: view.pageReqId !== null, error: view.pageError ? localizeHostError(view.pageError, locale) : null, onLoadOlder: () => client.readOlder(viewId!) }}
            pending={pending}
            firstSeen={fenced ? undefined : view.firstSeen}
            starting={!fenced && !prepFailed && (thread.starting.length > 0 || hasActiveOutbox)}
            // P5-W: a failed workspace preparation's Retry re-prepares the run without a new message (retry_thread).
            // A thread on another machine retries there when this host forwards its commands (remoteThreadCommands;
            // goat2-host-peer thread_commands.rs forwards retry_thread with skipSetup/expectedRunId), as GOAT 1 offers
            // Retry on every environment it is connected to (TimelineWorkEntryRow.tsx:329-340 @ 916b5ccc1b2).
            onRetryWorkspacePreparation={remoteLocked ? undefined : retryPreparation} onSkipSetup={remoteLocked ? null : skipSetup} onApproveSetup={canApproveSetup ? approveSetup : null} onCancelSetup={canCancelSetup && onDeleteThread ? async () => onDeleteThread() : null} setupWorkspace={card.workspace ?? undefined}
            composerArea={composerAreaNode} />
          </div>
        </V1Boundary>
      ) : card ? (
        // An open thread whose view is not made yet (first frame): its timeline follows, never the new-thread hero.
        <div style={{ flex: 1, minHeight: 0 }} />
      ) : (
        // A new thread: v1's draft hero above the composer, the pair centred in the pane (v1 draft view; pb-4 under it).
        <div data-new-thread="" style={{ display: "flex", flex: 1, flexDirection: "column", justifyContent: "flex-end", minHeight: 0, paddingBottom: 16 }}>
          <NewThreadHero />
        </div>
      )}
      <div ref={attachComposerArea} data-chat-composer-area="" style={{ display: "flex", flexDirection: "column", flexShrink: 0, paddingInlineStart: card ? "var(--chat-lane-inset-start, 0px)" : 0, paddingInlineEnd: card ? "var(--chat-lane-inset-end, 0px)" : 0 }}>
        <StatusBanners items={statusBanners} maxWidth={672} paddingInline="clamp(16px, 4.5cqi, 48px)" workspace={card?.workspace?.worktreePath ? <WorkspaceRestoreBanner key={threadKey(card.id, card.machine)} threadId={threadKey(card.id, card.machine)} worktreePath={card.workspace.worktreePath} runKey={`${thread.activeRunId ?? ""}:${card.status}`} /> : null} />
        {handoffFeedback && handoffFeedback.threadId === viewId && <WorktreeHandoffResult result={handoffFeedback.result} onDismiss={() => setHandoffFeedback(null)} />}
        {card && card.workspace && !card.workspace.worktreePath && !running && !card.archivedAt && <WorktreeHandoff key={threadKey(card.id, card.machine)} threadId={threadKey(card.id, card.machine)} command={body => client.command(body)} onComplete={result => setHandoffFeedback({ threadId: threadKey(card.id, card.machine), result })} />}
        {card && <PressureHoldBanner threadId={card.id} machine={card.machine} />}
        {notice && <div role="alert" data-side-chat-notice="" style={{ boxSizing: "border-box", maxWidth: 672, margin: "0 auto 6px", paddingInline: "clamp(16px, 4.5cqi, 48px)", width: "100%", color: "var(--goat2-muted, #5D5D5D)", fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: 12 }}>
          {notice.text} · <button type="button" aria-label={webT("thread.dismiss", undefined, locale)} onClick={notice.dismiss} className="cursor-pointer rounded-xs hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring" style={{ background: "transparent", border: "none", color: "inherit", font: "inherit", padding: 0, textDecoration: "underline" }}>{webT("thread.dismiss", undefined, locale)}</button>
        </div>}
        {dock.error && <div role="alert" style={{ boxSizing: "border-box", maxWidth: 672, margin: "0 auto 6px", paddingInline: "clamp(16px, 4.5cqi, 48px)", width: "100%", color: "var(--goat2-muted, #5D5D5D)", fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: 12 }}>{localizeHostError(dock.error, locale)}</div>}
        {(error || editing) && <div role={error ? "alert" : undefined} style={{ boxSizing: "border-box", maxWidth: 672, margin: "0 auto 6px", paddingInline: "clamp(16px, 4.5cqi, 48px)", width: "100%", color: "var(--goat2-muted, #5D5D5D)", fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: 12 }}>
          {error ? localizeHostError(error, locale) : <>{webT("thread.editingQueued", undefined, locale)} · <button type="button" aria-label={webT("thread.cancelEditing", undefined, locale)} onClick={() => { setEditing(null); setEditingBlocks(""); setEditingDraft(""); }} className="cursor-pointer rounded-xs hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring" style={{ background: "transparent", border: "none", color: "inherit", font: "inherit", padding: 0, textDecoration: "underline" }}>{webT("thread.cancel", undefined, locale)}</button></>}
        </div>}
        <V1ThreadComposer
          variant="thread"
          providerUsage={card?.machine ? null : undefined}
          statusStrip={
            showCuaStrip ? (
              <ThreadComputerUseStrip
                emergencyStopped={effectiveCuaStop.emergencyStopped}
                emergencyReason={effectiveCuaStop.reason}
                stoppedAt={effectiveCuaStop.stoppedAt}
                cursorPhase={desktopCursor?.phase ?? null}
                cursorTargetId={desktopCursor?.targetId ?? null}
                cursorNeedsYou={desktopCursor?.needsYou === true}
                dockState={dock.cuaState}
                hasActiveDockDrawer={dock.active !== null}
                botName={bot?.name ?? desktopCursor?.label ?? null}
                onStopComputerUse={handleStopComputerUse}
                onResumeComputerUse={handleResumeComputerUse}
                onReturnToBot={handleReturnToBot}
                {...(dock.resumeComputerUsePause ? { onResumePause: dock.resumeComputerUsePause } : {})}
                {...(onOpenComputerUseSettings ? { onOpenSettings: onOpenComputerUseSettings } : {})}
                locale={locale}
              />
            ) : undefined
          }
          bannerDock={
            card && view ? (
              <V1ThreadComposerBannerStack
                threadId={threadKey(card.id, card.machine)}
                card={card}
                cards={effectiveCards}
                lines={view.lines}
                runningItems={fenced ? NO_RUNNING : view.running}
                agents={agents.entries}
                isRunning={running}
                fenced={fenced}
                parentAwaitingUser={dock.active === "approval" || dock.active === "question" || thread.openRequests.length > 0}
                hasBlockingTopDrawer={dock.active !== null}
                composerHasContent={composer.hasContent}
                runStop={activeRunStop}
                providerDriver={engineProvider?.driver ?? card.engineRef?.driver ?? null}
                activeRunId={activeRunId}
                providers={providerEntries}
                {...(heldNativeTurnId !== null
                  ? {
                      stoppingHeldTurn,
                      onStopHeldTurn: () => void handleStopHeldTurn(heldNativeTurnId),
                    }
                  : {})}
                stoppingBackgroundWork={stoppingBackgroundWork}
                currentCheckoutBranch={currentCheckoutBranch}
                restoringBranch={restoringBranch}
                onOpenThread={onStarted}
                onStopBackgroundWork={handleStopBackgroundWork}
                goalControlPending={goalControlPending}
                onGoalControl={handleGoalControl}
                onRestoreBranch={handleRestoreBranch}
                attachedAbove={queuedBanner}
                {...(remoteLocked ? {} : { onRetryProviderWait: retryPreparation, onChangeModel: () => setModelPickerNonce((n) => n + 1) })}
              />
            ) : queuedBanner
          } drawer={dock.drawer}
          triggerMenu={<V1ComposerTriggerMenu issueSearchAvailable={triggers.issueSearchAvailable} open={triggers.open} triggerKind={triggers.trigger?.kind ?? null} items={triggers.items} highlightedIndex={triggers.highlightedIndex} isLoading={triggers.isLoading} emptyMessage={triggers.emptyMessage} errorText={triggers.errorText} onRetrySearch={triggers.onRetrySearch} onHighlightIndex={triggers.setHighlightedIndex} onSelect={triggers.selectItem} onDismiss={triggers.dismiss} />}
          stashBadge={!editing && dock.active !== "question" && composer.stashEntries.length > 0 ? <V1ComposerStashBadge count={composer.stashEntries.length} menuOpen={composer.stashMenuOpen} onToggleMenu={() => composer.setStashMenuOpen((open) => !open)} /> : null}
          stashMenu={!editing && dock.active !== "question" && composer.stashMenuOpen ? <V1ComposerStashMenu entries={composer.stashEntries} shortcutLabel={composer.stashShortcutLabel} onRestore={composer.restoreStashEntry} onDelete={composer.deleteStashEntry} onClose={() => composer.setStashMenuOpen(false)} /> : null}
          input={<>{card && reviewComments.length > 0 && <lineComments.Chips threadId={card.id} comments={reviewComments} />}{card && browserAnnotations.length > 0 && <previewAnnotations.Chips threadId={card.id} annotations={browserAnnotations} />}<V1ComposerEditor draftIdentity={`${keepsSideDraft ? "side" : "thread"}:${card?.id ?? "new"}:${editing ?? "draft"}`} ref={inputRef} value={editing !== null ? editingDraft : draft} placeholder={dock.placeholder ?? webT("thread.composerPlaceholder", undefined, locale)} ariaLabel={webT("thread.composerAria", undefined, locale)} disabled={dock.inputDisabled} isRunning={runningPrimary && editing === null && dock.active !== "question"} largePastes={editing !== null ? [] : composer.largePastes}
            {...(editing === null ? { contextRecords: composer.contextRecords, onContextRecordsChange: composer.setContextRecords, draftChips: composer.draftChips, onDraftChipsChange: composer.setDraftChips } : {})}
            onChange={editing !== null ? setEditingDraft : (text) => { dock.onInput(text); workspaceCommands.refresh(); }} onSubmit={(opts) => void submit(opts)}
            onTriggerEvent={triggers.onTriggerEvent} onEditorKeyDown={triggers.onEditorKeyDown}
            onHistoryNavigate={(dir) => (editing !== null || dock.active === "question" ? false : composer.navigateHistory(dir))}
            onStash={() => (editing !== null || dock.active === "question" ? false : composer.stashCurrentDraft())}
            {...(editing === null && dock.active !== "question" ? { onPasteFiles: (files) => { if (uploads.available) uploads.add([...files]); else notifyFileAttachmentsUnavailable(); }, onPasteFolders: (folders) => addComposerFolders({ folders, editor: inputRef.current, remote: card?.machine !== undefined }) } : {})}
            {...(editing === null ? { onLargePaste: composer.handleLargePaste, onRemoveLargePaste: composer.removeLargePaste, onExpandLargePaste: composer.expandLargePaste } : {})} /></>}
          picker={<div style={{ display: "flex", alignItems: "center", gap: 2, minWidth: 0, flexShrink: 1 }}><ContextUsageRing usage={contextUsage} fallbackMaxTokens={contextFallbackMaxTokens} modelName={contextModelName} onCompact={compaction.onCompact} compactDisabled={compaction.compactDisabled} compactBusy={compaction.compacting} compactDisabledReason={compaction.compactDisabledReason} compactError={compaction.compactError} /><ModelChip selection={displayedSelection} onChange={card ? (remoteLocked ? null : handleThreadModelChange) : setNewSelection} label={card?.title ?? webT("thread.newThreadLabel", undefined, locale)} error={modelChange.error} applying={card ? modelChange.applying : false} handoffReady={Boolean(card?.handoffPending && !running)} switchingStopsTurn={running} locked={providerLock} openRequestNonce={modelPickerNonce}
            {...(card?.machine ? { entriesOverride: threadMachineProviders.entries, ...(remoteLocked ? { lockedReason: [webT("modelChip.remoteLocked", { machine: card.machine.name || card.machine.nodeId }, locale), threadMachineProviders.error].filter(Boolean).join(" ") } : {}) } : !card && newTarget.machine ? { entriesOverride: newTarget.providers } : {})} /></div>}
          voice={{ scopeKey: card?.id ?? sideChatOf?.id ?? "thread:new", disabled: dock.inputDisabled || editing !== null, onTranscript: (text) => inputRef.current?.insertTextAtCursor(text) }}
          runtimeMode={runtimeMode} onRuntimeModeChange={remoteLocked ? null : changeRuntimeMode}
          interactionMode={interactionMode} showInteractionModeToggle={planModeEnabled}
          onToggleInteractionMode={() => changeInteractionMode(interactionMode === "plan" ? "default" : "plan")}
          dropTargetKey={card ? `thread:${card.id}` : sideChatOf ? `side:${sideChatOf.id}` : "thread:new"}
          editorRef={canDropThreadContext ? inputRef : undefined} folderDropRemote={card?.machine !== undefined}
          onDropThreadContext={canDropThreadContext ? handleDropThreadContext : null}
          attachments={editing === null && dock.active !== "question" ? uploads : null}
          {...(!card && sideChatOf === undefined ? { contextStrip: <NewThreadToolbar /> } : {})}
          send={dock.primary ?? sendButton} />
      </div>
      {!card && <div aria-hidden="true" style={{ flex: 1, minHeight: 0 }} />}
    </div>
  );
}
