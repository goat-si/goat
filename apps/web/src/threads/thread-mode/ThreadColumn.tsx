import { useLatestRef, useStableCallback } from "../../lib/useLatest.ts";
// One thread: its timeline and composer column (split from ThreadMode.tsx).
import { localizeHostError } from "../../i18n/hostErrors";
import { effectiveThreadCwd } from "../../host/threadCwd.ts";
import { useEffect, useRef, useState, useSyncExternalStore, type ReactNode } from "react";
import { isKnownTurnItem } from "@goat2/contracts-rs";
import { addComposerFolders, notifyFileAttachmentsUnavailable } from "../../surfaces.ts";
import { NewThreadHero, NewThreadToolbar, sideChat, useNewThreadTarget } from "../../surfaces.threadColumn.ts";
import { useV1ProviderCommands } from "../../surfaces.ts";
import { isStandaloneClearCommand } from "@goat2/client/composer-trigger";
import { supportsAdditionalWorkspaceFolders, supportsProviderFork } from "@goat2/client";
import { hasCompactableConversation, isPlainCompactCommand, trimComposerMessage } from "../compactAvailability.ts";
import { setupApproveAvailable, setupApproveCommand, setupCancelAvailable, setupSkipCommand } from "../setupRetry.ts";
import { ThreadReadError } from "../ThreadReadError.tsx";
import { TimelineReplaySkeleton, useSettledLines } from "../settledLines.tsx";
import { QueuedMessages } from "../QueuedMessages.tsx";
import { PressureHoldBanner } from "../PressureHoldBanner.tsx";
import { WorkspaceRefusal } from "../../workspace-transfer/WorkspaceRefusal.tsx";
import { useClient, useHostSelector, useThread, useThreadView } from "../../host/HostProvider.tsx";
import { threadKey } from "../../host/threadIdentity.ts"; import { PanelThreadContext } from "../../rightPanel/panelThreadContext.ts"; import { openPanelTab } from "../../rightPanel/openPanelTab.ts"; import { rightPanelThreadRef } from "../../rightPanel/rightPanelControls.ts";
import { splitPaneOwnsFind, useThreadFindShortcut } from "../threadFindShortcut.ts";
import { useBotChatRowsFilter } from "../../bot-home/useBotChatRowsFilter.ts";
import { threadSendTarget } from "../../bot-home/poolMainBot.ts";
import { useHubThreadSend } from "./useHubThreadSend.ts";
import { collapseV1CapabilityContextForDraft, cardActiveRun, expandV1CapabilityChipsForSend, previewAnnotations, resetNewThreadWorkspace, reviewComments as lineComments, ThreadComputerUseStrip, useComposerAttachmentUploads, useFollowUpBehavior, useThreadRightPanel, useV1ComposerTriggers, useV1ThreadComposerState, V1Boundary, V1ComposerEditor, type V1ComposerEditorHandle, V1ComposerStashBadge, V1ComposerStashMenu, V1ComposerTriggerMenu, type V1DroppedThreadContextRef, V1ThreadComposer, V1ThreadComposerBannerStack, V1ThreadTimeline, writePersistedLastUsedModel } from "../../surfaces.ts";
import { useStashMenuYieldsTo } from "../../composer/useThreadComposerState.ts";
import { ComposerPrimaryActionButton } from "../../composer/ComposerPrimaryActionButton.tsx";
import { useComposerLiveAction } from "../../voice/useComposerLiveAction.ts";
import { pastedTextInlineSendRefusal } from "../../composer/largePaste.ts";
import { noteSentSecrets } from "../../composer/composerSecretUi.ts"; import { sendUnlessHeld } from "../../composer/composerSendCheck.ts";
import { pullRequestSearchContext } from "../../composer/pullRequestSearchContext.ts";
import { hasBlockingOpenRequest } from "../../composer/threadComposerBanners.ts";
import type { ChatAttachmentInput, ComposerContextRecord, MachineRef, QuotedMessage } from "@goat2/contracts-rs"; import { fallbackText } from "@goat2/client/quoted-reply"; import { ComposerQuote } from "../../quote/ComposerQuote.tsx";
import { useProviderEntries, useProvidersRefused } from "../../providers/context.tsx";
import type { CommandBody, ThreadCard } from "../../host/wire.ts";
import { FENCED_TEXT, preparationFailed } from "../../host/store.ts";
import { useThreadPendingTimeline } from "./useThreadPendingTimeline.ts";
import { useHostCapability } from "../../host/hostCapabilityHook.ts";
import { remoteThreadContextUnsupportedError, useRemoteThreadContextSupported } from "../../host/remoteThreadContextCapability.ts";
import { appendSnapShotContextToMessage } from "../../desktop/snapShot.ts";
import { replaceNextPlace } from "../../ui-state/history.ts";
import { useModelPickerRequests } from "../../ui-state/useModelPickerRequests.ts";
import { useComposerDock } from "../../requests/useDock.tsx";
import { answerFromChat } from "../../requests/chatApproval.ts";
import { ModelChip, modelChangePending, startableSelection, selectionToSend, useModelChangePending } from "../../providers/ModelChip.tsx";
import { useMachineProviders } from "../../providers/machineProviders.ts";
import { useRemoteDeleteArchive, useRemoteMoreThreadCommands, useRemoteThreadCommands, useRemoteWorktreeScripts } from "../../host/remoteThreadCommands.ts";
import { followUpModeOf, followUpSendButtonLabels, providerSupportsActiveSteering } from "../../host/followUpMode.ts";
import { runningWithLiveWork } from "@goat2/client/runtime/state/liveWork";
import { useAgents } from "../../agents/useAgents.ts";
import { useProviderUsage } from "../../agents/useProviderUsage.ts";
import { ContextUsageRing } from "../ContextUsageRing.tsx";
import { resolveContextWindowFallbackMaxTokens, resolveContextWindowModelDisplayName } from "../contextWindowCatalog.ts";
import { useManualCompaction } from "../useManualCompaction.ts";
import { deriveStatusBanners, StatusBanners, useHostDiskCritical } from "../StatusBanners.tsx";
import { useNavigate } from "~/npm-shims/tanstack-react-router.tsx";
import { useWebLocale, webT } from "../../i18n/index.ts";
import { forkOperation, parseStandaloneComposerSlashCommand, shortcutActionToast, WorkspaceRestoreBanner } from "../../surfaces.ts";
import { CloudModelSlot } from "../../cloud-agents/CloudSlots.tsx";
import { useCloudDraft } from "../../cloud-agents/cloudDraftStore.ts";
import { sendToCloud } from "../../cloud-agents/composerCloudSend.ts";
import { useWorktreeHandoffFeedback, WorktreeHandoffResult } from "../WorktreeHandoff";
import { INITIAL_COMPUTER_USE_STATE, usageLimitRecovery } from "@goat2/client";
import { commandKeepingUncertainKey } from "../../host/uncertainWrites.ts";
import { useDesktopAgentCursor } from "../../host/useDesktopAgentCursor.ts";
import { waitForRemoteThread } from "../newThreadRemote.ts";
import { EMPTY_CARDS, NO_RUNNING, NO_STREAMING, REMOTE_FORWARDED_WRITES } from "./constants.ts";
import { useLocalCheckoutBranch } from "./useLocalCheckoutBranch.ts";
import { persistenceActions } from "../../ui-state/persistenceTarget.ts";
import { useThreadPersistence } from "./ThreadPersistence.tsx";
import { useThreadModelPick, useThreadModelSelection, useThreadModes } from "./useThreadSelectionModes.ts";
import { useThreadComputerUse } from "./useThreadComputerUse.ts";
import { useThreadRunControls } from "./useThreadRunControls.ts";
import { useMainComposerBridge } from "./useMainComposerBridge.tsx";
import { insertDroppedThreadContext, summarizeContext } from "./threadColumnHelpers.ts";
import { NewChatOpenTerminal } from "../../mux/NewChatOpenTerminal.tsx";
import { useComposerPromptSuggestion } from "../../composer/useComposerPromptSuggestion.ts";
import { usePreCompactForkControl, useQueueCasControl } from "../../composer/useQueueControl.ts";
import { isQueueRevisionMismatch } from "@goat2/client/queue-rpc";
import { recordLastExecutionMachine } from "../../lastExecutionMachine.ts";
import { joinStartedThread, pendingTopSectionForStart, readNewThreadDraft } from "../../newThreadDraft.ts";
import { NewThreadSectionSlot } from "../../sidebar/NewThreadSectionSlot.tsx";
/**
 * sideChatOf: the main thread when this column is drawn in its side chat tab (P3-T), where empty fills the timeline
 * area until the first message. A main thread's column takes "/side" (onSideCommand: false keeps the draft, as while
 * another side chat is still starting) and shows a refused side chat start or close (notice).
 */
export function ThreadColumn({ card, cards, onStarted, onOpenThreadKey = onStarted, onDeleteThread, onOpenComputerUseSettings, onOpenBoard, sideChatOf, empty, onSideCommand, notice, hidden, composerAreaRef, splitPane, pendingThread }: {
  card: ThreadCard | null; cards?: Readonly<Record<string, ThreadCard>>; onStarted: (id: string) => void; onOpenComputerUseSettings?: () => void; sideChatOf?: ThreadCard; empty?: ReactNode;
  /** Opens a store key the banners already resolved (a child's threadKey) as it is; onStarted when absent. */
  onOpenThreadKey?: (key: string) => void;
  /** /board: shows this thread's Board tab in the right panel; absent when the thread has no board here (no /board). */
  onOpenBoard?: (() => void) | undefined;
  onDeleteThread?: () => void;
  onSideCommand?: (prompt: string, contextRecords?: ReadonlyArray<ComposerContextRecord>) => boolean; notice?: { readonly text: string; readonly dismiss: () => void } | null;
  hidden?: boolean;
  splitPane?: boolean;
  /** The banners and composer below the timeline: one box the terminal drawer measures (v1's composer overlay). */
  composerAreaRef?: (element: HTMLDivElement | null) => void;
  /**
   * P4-C frame 1: the open thread whose card has not arrived yet (cold start without a cache, hosted, cards_reset).
   * With card null the column is that thread's, not a new thread: its composer edits the thread's own draft (the same
   * draft and editor the loaded view keeps), sends nothing until the card is here, and the pane above says it is opening.
   */
  pendingThread?: { readonly id: string; readonly machine: MachineRef | null };
}) {
  const openingThread = card === null ? pendingThread ?? null : null;
  const isNewThread = !card && !openingThread && sideChatOf === undefined;
  // A cloud start runs on the provider's machine: what this machine's engine offers (its mode, its context) says nothing about it.
  const cloudDraft = useCloudDraft();
  const cloudStart = isNewThread && cloudDraft.target !== null;
  const isNewMainThread = !card && !openingThread && sideChatOf === undefined;
  // The draft's thread: the card's, or the opening thread's (the same raw id, so the draft carries over when it lands).
  const draftThreadId = card?.id ?? openingThread?.id ?? null;
  const draftKey = draftThreadId === null ? null : threadKey(draftThreadId, card?.machine ?? openingThread?.machine);
  // Folders pasted or dropped go to the thread's machine; an opening thread's machine is the one its key names.
  const threadOnRemote = card ? card.machine !== undefined : Boolean(openingThread?.machine);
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
  const providerEntries = card?.machine ? threadMachineProviders.entries : !card && !openingThread && newTarget.machine ? newTarget.providers : localProviderEntries;
  const providersRefused = useProvidersRefused();
  const client = useClient();
  const viewId = card ? threadKey(card.id, card.machine) : null;
  const thread = useThread(viewId);
  const view = useThreadView(viewId); const settled = useSettledLines(view);
  const agents = useAgents(client, viewId);
  const panelThreadId = sideChatOf ? threadKey(sideChatOf.id, sideChatOf.machine) : viewId; // A side chat tab's panel is its main thread's.
  const agentPanel = useThreadRightPanel(panelThreadId);
  // PERF-P0-05: with cards from the parent (thread-scoped), no second subscription to every card.
  const hostCards = useHostSelector((s) => cards === undefined ? s.state.cards : null, Object.is);
  const effectiveCards = cards ?? hostCards ?? EMPTY_CARDS;
  const parentCard = useHostSelector((s) => card?.parent ? s.state.cards[threadKey(card.parent.threadId, card.machine)] ?? null : null);
  const forkedFromCard = useHostSelector((s) => !card?.parent && card?.forkedFrom ? s.state.cards[threadKey(card.forkedFrom.threadId, card.machine)] ?? null : null);
  const bot = useHostSelector((s) => card?.botId ? s.state.bots[card.botId] ?? null : null);
  const keepsSideDraft = sideChatOf !== undefined && card !== null;
  const inputRef = useRef<V1ComposerEditorHandle | null>(null);
  const [composerAreaNode, setComposerAreaNode] = useState<HTMLDivElement | null>(null);
  const composerAreaRefProp = useLatestRef(composerAreaRef);
  const [attachComposerArea] = useState(() => (element: HTMLDivElement | null) => {
    setComposerAreaNode(element);
    composerAreaRefProp.current?.(element);
  });
  const [editing, setEditing] = useState<string | null>(null), splitBotRowsFilter = useBotChatRowsFilter(card?.botId ?? "", card?.machine?.nodeId ?? null, viewId ?? "", card?.kind === "bot" ? view?.lines : undefined);
  // Ephemeral queued-message edit buffer isolated from persistent composerDraftStore.
  const [editingDraft, setEditingDraft] = useState("");
  const timelinePrompts = ((): string[] => {
    if (!view) return [];
    const out: string[] = [];
    for (const line of view.lines) {
      if (line.type === "item.completed" && isKnownTurnItem(line.item) && line.item.type === "user_message" && line.item.text.trim().length > 0) {
        out.push(collapseV1CapabilityContextForDraft(line.item.text.trim()));
      }
    }
    return out;
  })();
  const uploads = useComposerAttachmentUploads({ threadId: draftThreadId, machine: card?.machine ?? openingThread?.machine ?? null });
  const busy = useRef(false);
  const [submitting, setSubmitting] = useState(false);
  const composer = useV1ThreadComposerState({
    threadId: draftThreadId,
    draftKey: keepsSideDraft && card ? threadKey(card.id, card.machine) : draftKey,
    timelinePrompts, lines: view?.lines,
    editorRef: inputRef,
    suspended: editing !== null,
    ...(!keepsSideDraft
      ? {
          onPasteUpload: (chip) => {
            uploads.addPastedText?.({
              pasteChipId: chip.id,
              fileName: chip.fileName,
              text: chip.text,
            });
          },
          onReleasePasteUpload: uploads.removeByPasteChipId,
          pasteUploadsAvailable: uploads.available,
          // #5628: the chips with an upload staged here, and no upload let go while a send that may name it is in flight.
          pasteUploadChipIds: uploads.items.flatMap((item) => (item.pasteChipId ? [item.pasteChipId] : [])),
          pasteUploadsHeld: uploads.sendInFlight === true,
        }
      : {}),
  });
  const draft = composer.draft;
  const setDraft = composer.setDraft;
  // A side chat started with mod+alt+S takes the focus once its composer shows (sideChatPort.ts takeComposerFocus).
  const cardId = card?.id ?? null;
  useEffect(() => {
    if (sideChatOf && cardId !== null && sideChat.takeComposerFocus(cardId)) inputRef.current?.focus();
  }, [sideChatOf, cardId]);
  const [error, setError] = useState<string | null>(null);
  // "Create worktree for this thread" lives in the thread details' workspace section; its result shows here, in the
  // column like the status banners, until dismissed.
  const handoffFeedback = useWorktreeHandoffFeedback((state) => state.feedback);
  const dismissHandoffFeedback = useWorktreeHandoffFeedback((state) => state.dismiss);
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
    cardsReady: s.state.cardsCaughtUp && !s.state.machinesReplaying?.includes(card?.machine?.nodeId ?? ""),
    everConnected: s.everConnected,
    disconnectCount: s.disconnectCount,
    intentionallyClosed: s.intentionallyClosed,
    demo: s.demo,
    computerUseState: s.computerUseState ?? INITIAL_COMPUTER_USE_STATE,
  }));
  const { currentCheckoutBranch, restoringBranch, handleRestoreBranch } = useLocalCheckoutBranch({ client, card, snap, mounted, setError });
  const desktopCursor = useDesktopAgentCursor(client, viewId);
  // Every thread command of this view names the card's machine: a bare id resolves to a local thread with the same
  // id first (HostClient), and with the machine an older host refuses instead of acting here.
  const threadMachine = card?.machine ? { machine: card.machine } : {};
  // run and the setup actions below keep one identity: they are called from handlers only, and a fresh closure per render
  // (React Compiler cannot cache values that live across the hooks below) re-rendered the composer on every streamed delta.
  const run = useStableCallback(async (body: Parameters<typeof client.command>[0], clientRequestId?: string) => {
    setError(null);
    // A write forwarded to a remote thread's machine whose outcome is unknown is retried with the same request key, so
    // the owner's dedupe answers it instead of applying it twice (remote_dispatch ui_thread_control).
    const r = clientRequestId === undefined && card?.machine && REMOTE_FORWARDED_WRITES.has(body.type)
      ? await commandKeepingUncertainKey(client, body)
      : await client.command(body, clientRequestId);
    if (!r.ok) setError(r.error?.message ?? webT("app.hostRefused"));
    return r;
  });
  const editCas = useQueueCasControl({
    run,
    threadId: card?.id ?? null,
    machine: card?.machine,
    cardQueueRevision: card?.queueRevision,
  });
  // P5-W Retry: one retry_thread per failed preparation run until the host answers (v1 retryingWorkspacePreparationRunIds,
  // useWorktreeSetup.ts:142-148); a second click while it is in flight sends nothing.
  const retryingPreparation = useRef(new Set<string>());
  const retryPreparation = useStableCallback((runId: string) => {
    if (!card || retryingPreparation.current.has(runId)) return;
    retryingPreparation.current.add(runId);
    void run({ type: "retry_thread", threadId: card.id, ...threadMachine }).finally(() => retryingPreparation.current.delete(runId));
  });
  const skipSetup = useStableCallback(async (expectedRunId: string) => {
    if (!card || remoteLocked) throw new Error(webT("worktree.setupRefusal.unavailable"));
    // The thread's machine travels with the skip, so a local thread with the same id never takes it (light check P2).
    const retry = await run({ ...setupSkipCommand(card.id, expectedRunId), ...threadMachine });
    if (!retry.ok) throw new Error((retry.error?.message ? localizeHostError(retry.error.message) : null) ?? webT("worktree.setupRefusal.failed"));
  });
  // Approve & Run: the thread's host records the shown digest only if the script or hook still hashes to it, then
  // retries. A remote thread's approval names its machine, which takes it from an owner-trusted peer only; on a host
  // that does not forward it the card keeps its "open it on its host" guidance (setupApproveAvailable).
  const canApproveSetup = card ? setupApproveAvailable(card, { remoteLocked, remoteWorktreeScripts }) : false;
  const canCancelSetup = card ? setupCancelAvailable(card, { canDelete: Boolean(onDeleteThread), remoteDeleteArchive }) : false;
  const approveSetup = useStableCallback(async (expectedRunId: string, expectedDigest: string) => {
    if (!card || !canApproveSetup) throw new Error(webT("worktree.setupRefusal.unavailable"));
    const approved = await run({ ...setupApproveCommand(card.id, expectedRunId, expectedDigest), ...threadMachine });
    if (!approved.ok) throw new Error((approved.error?.message ? localizeHostError(approved.error.message) : null) ?? webT("worktree.setupRefusal.failed"));
  });
  const { modelChange, providerLock, setNewSelection, newSelection, displayedSelection, handleThreadModelChange, rememberFromThread, usageMachine } = useThreadModelSelection({ card, newTarget, providerEntries });
  const usage = useProviderUsage(displayedSelection, usageMachine);
  const contextUsage = view?.usage?.usage ?? card?.contextUsage ?? null;
  const locale = useWebLocale();
  const hubSend = useHubThreadSend(client, card, setError, locale);
  const navigate = useNavigate();
  const diskFull = useHostDiskCritical(client);
  // Stable banner actions: useNavigate's shim returns a new function each render, which made the compiler-memoized
  // StatusBanners re-render on every streamed delta and typed character (timelineStreamingRenders).
  const reconnectNow = useStableCallback(() => client.reconnectNow());
  const openStorageSettings = useStableCallback(() => void navigate({ to: "/settings/memory-storage", hash: "storage" }));
  const usageLimit = usageLimitRecovery(thread.openRequests, view?.lines ?? []);
  const statusBanners = deriveStatusBanners({
    connection: snap.connection,
    everConnected: snap.everConnected,
    disconnectCount: snap.disconnectCount,
    intentionallyClosed: snap.intentionallyClosed,
    demo: snap.demo,
    fenced,
    fencedReason: card?.fenced?.reason ?? null,
    diskFull,
    // Scoped to (usageMachine, displayedSelection.instanceId): local quota never leaks to remote threads or drafts.
    providerUsage: usage,
    lines: view?.lines,
    usageLimitRecovery: usageLimit !== null,
    cardStatus: card?.status ?? null,
    locale,
  });
  const { newRuntimeMode, runtimeMode, changeRuntimeMode, newInteractionMode, planModeEnabled, interactionMode, changeInteractionMode } = useThreadModes({ card, newTarget, setNewSelection, run, threadMachine, providerEntries, displayedSelection });
  const startPending = useSyncExternalStore(client.subscribeStart, client.isStartPending, client.isStartPending);
  // P3-D + S2-15: a main thread's diff line comments and browser annotations wait above its input and go out with the next message.
  const reviewComments = lineComments.useThreadComments(card && !card.sideChatOf && sideChatOf === undefined && !editing ? card.id : null);
  const browserAnnotations = previewAnnotations.useThreadAnnotations(card && !card.sideChatOf && sideChatOf === undefined && !editing ? card.id : null);
  // Needs-you dock: the thread's asks are answered in the composer's top drawer; the timeline keeps the concise record.
  const dock = useComposerDock({
    threadId: card?.id ?? null,
    ...(card?.machine ? { machine: card.machine } : {}),
    openRequests: card ? thread.openRequests : [],
    requestItems: thread.requestItems,
    hasOlder: thread.hasOlder,
    draft, messageDraftKey: composer.draftKey,
    setDraft,
    suspended: editing !== null,
    ...(bot?.name ? { botName: bot.name } : {}),
    ...(onOpenComputerUseSettings ? { onOpenComputerUseSettings } : {}),
    locale,
  });
  const copyOutboxToComposer = useStableCallback((rawText: string, quote?: QuotedMessage) => {
    const collapsed = collapseV1CapabilityContextForDraft(rawText); composer.setQuotedMessage(quote ?? null);
    if (editing !== null) {
      setEditing(null);
      setEditingBlocks("");
      setEditingDraft("");
    }
    dock.onInput(collapsed);
    requestAnimationFrame(() => {
      inputRef.current?.focusAtEnd();
    });
  });
  // Unlogged messages (outbox), admitted inputs and steers handed to the running turn, and the timeline's pending
  // bubbles for them, cached on their inputs (useThreadPendingTimeline.ts).
  // Stable: the dock is a new value on every keystroke, and a closure over it re-rendered the whole timeline per key.
  const setComposerDraftFromTimeline = useStableCallback((text: string) => {
    dock.onInput(text);
    requestAnimationFrame(() => {
      inputRef.current?.focusAtEnd();
    });
  });
  const openAgentsPanel = useStableCallback((key?: string) => { if (panelThreadId === null) return; const ref = rightPanelThreadRef(panelThreadId); openPanelTab(ref, (store) => store.openAgents(ref, key, sideChatOf ? viewId ?? undefined : undefined)); });
  const cancelSetup = useStableCallback(async () => { onDeleteThread?.(); });
  const loadOlder = useStableCallback(() => { if (viewId !== null) client.readOlder(viewId); });
  const expandFoldedTurn = useStableCallback((runId: string) => { if (viewId !== null) client.expandFoldedTurn(viewId, runId); });
  // Thread find loads more through one stable callback: a new one each render re-ran its load on every streamed delta.
  const findOlder = useStableCallback(() => { if (viewId !== null) client.readOlderForFind(viewId); });
  const { handoff, outbox, hasActiveOutbox, pending } = useThreadPendingTimeline({
    card,
    viewId,
    thread,
    caughtUp: view?.caughtUp === true,
    hostOutbox: snap.outbox,
    running,
    fenced,
    connection: snap.connection,
    client,
    copyOutboxToComposer,
  });
  const { effectiveCuaStop, handleStopComputerUse, handleResumeComputerUse, showCuaStrip, handleReturnToBot } = useThreadComputerUse({ card, viewId, client, snap, desktopCursor, dock, thread, run, setError, locale });
  const followUpBehavior = useFollowUpBehavior();
  const engineSelection = card?.engine.modelSelection ?? displayedSelection;
  const engineProvider = providerEntries?.find((p) => p.instanceId === engineSelection?.instanceId) ?? null;
  const sendVisualFollowUp = useStableCallback(({ prompt }: { readonly prompt: string }) => {
    const text = prompt.trim();
    if (!text || !card || fenced) return false;
    // While the thread cannot take it (an open request, a queued message being edited, a model change, a Hub that does
    // not hold this bot conversation) the prompt joins what is already typed, as Bot Home's does (BotChat.tsx).
    const target = dock.active !== null || editing !== null || modelChangePending(card.id) ? null : hubSend.resolve(card);
    if (!target) {
      const draft = (inputRef.current?.getValue() ?? "").trimEnd();
      const joined = draft ? `${draft}\n${text}` : text;
      if (editing !== null) {
        setEditingDraft(joined);
        requestAnimationFrame(() => inputRef.current?.focusAtEnd());
      } else setComposerDraftFromTimeline(joined);
      return false;
    }
    client.sendMessage(target, text, followUpModeOf(card, { followUpBehavior, running, canPromoteToSteer: providerSupportsActiveSteering(engineProvider) }));
    return true;
  });
  const remoteThreadContextSupported = useRemoteThreadContextSupported(client);
  // A follow-up to an open thread, from this composer or from its side chat's Send to main thread: while a model change
  // is pending the text stays where it is (sending would race the change); an open approval is declined only when the
  // message really goes out (the dock first), then the text goes out under followUpBehavior (preserving card "collect").
  const chatApprovalInFlight = useRef(false);
  const followUp = async (
    target: ThreadCard,
    text: string,
    options?: {
      readonly alternateModifier?: boolean;
      readonly attachments?: ReadonlyArray<ChatAttachmentInput>;
      readonly contextRecords?: ReadonlyArray<ComposerContextRecord>; readonly quotedMessage?: QuotedMessage;
    },
  ): Promise<boolean> => {
    // Lane C C5-3: the host takes nothing for a fenced thread; the text stays in the composer.
    if (target.fenced !== undefined && target.fenced !== null) { setError(FENCED_TEXT); return false; }
    if (modelChangePending(target.id)) return false;
    // #6208: the Hub tuple is pinned before an open approval is declined; if it moved meanwhile (another generation,
    // roster or Hub), nothing goes out.
    const pinned = hubSend.resolve(target);
    if (!pinned) return false;
    const chat = await answerFromChat({ client, threadId: target.id, remote: Boolean(target.machine), text, hasExtras: Boolean(options?.attachments?.length || options?.contextRecords?.length || options?.quotedMessage), openRequests: thread.openRequests, inFlight: chatApprovalInFlight, takesYes: dock.takesYes, confirm: () => hubSend.confirm(target, pinned) !== null, setError });
    if (chat !== "fallback") return chat === "sent";
    if (!(await dock.beforeSend(text))) return false;
    if (modelChangePending(target.id)) return false;
    if (!hubSend.confirm(target, pinned)) return false;
    setError(null);
    client.sendMessage(
      pinned,
      text,
      followUpModeOf(target, {
        followUpBehavior,
        running,
        alternateModifier: options?.alternateModifier,
        canPromoteToSteer: providerSupportsActiveSteering(engineProvider),
      }),
      options?.attachments,
      options?.contextRecords, undefined, options?.quotedMessage,
    );
    return true;
  };
  const submit = async (options?: { readonly alternateModifier?: boolean }) => {
    // An opening thread keeps what was typed: nothing goes out (nor starts a new thread) before its card is here.
    if (busy.current || openingThread || (!editing && dock.loading) || (!card && newTarget.blocked)) return;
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
    if (!editing && card && uploads.items.length === 0 && composer.largePastes.length === 0 && reviewComments.length === 0 && browserAnnotations.length === 0 && isStandaloneClearCommand(snapshot.text)) {
      composer.clearAfterSend(snapshot.text);
      void handleClearSession();
      return;
    }
    if (!editing && planModeEnabled && dock.active !== "question" && uploads.items.length === 0 && composer.largePastes.length === 0 && reviewComments.length === 0 && browserAnnotations.length === 0) {
      const command = parseStandaloneComposerSlashCommand(snapshot.text);
      if (command) { changeInteractionMode(command); composer.clearAfterSend(snapshot.text); return; }
    }
    // A question in the dock: Enter answers it (Next question / Submit). Editing a queued message never touches the dock.
    if (!editing && dock.active === "question") { await dock.beforeSend(snapshot.text); return; }
    if (!editing && (uploads.pending || uploads.hasFailed)) return;
    const sentAttachments = editing !== null ? [] : uploads.attachments;
    const uploadedPasteChipIds = editing !== null ? undefined : uploads.readyPasteChipIdsFor?.(sentAttachments);
    const expanded = editing !== null ? expandV1CapabilityChipsForSend(trimComposerMessage(inputRef.current?.getValue() ?? editingDraft)) : trimComposerMessage(composer.buildSubmitPayload(snapshot.text, uploadedPasteChipIds));
    if (!editing && isPlainCompactCommand(expanded, sentAttachments, snapshot.contextRecords, activeProviderDriver) && reviewComments.length === 0 && browserAnnotations.length === 0 && !hasCompactableConversation(view, card)) {
      setError(webT(card && card.hasDeliveredConversation === undefined ? "context.historyUnknown" : "context.startFirst", undefined, locale));
      return;
    }
    if (!expanded && (editing !== null || (reviewComments.length === 0 && browserAnnotations.length === 0 && sentAttachments.length === 0))) return;
    if (!editing && card && modelChangePending(card.id)) return;
    // #5628: one send from this draft at a time, also across a remount (another thread opened and this one again): its
    // message names the staged uploads, held until it has gone out or been refused. Editing a queued message sends none.
    const endSend = editing !== null ? undefined : uploads.beginSend?.();
    if (endSend === null) return;
    busy.current = true; setSubmitting(true);
    await submitText(expanded, snapshot, sentAttachments, options).finally(() => { endSend?.(); busy.current = false; if (mounted.current) setSubmitting(false); });
  };
  const submitText = async (
    text: string,
    snapshot: {
      readonly text: string;
      readonly largePastes: typeof composer.largePastes;
      readonly contextRecords: ReadonlyArray<ComposerContextRecord>; readonly quotedMessage: QuotedMessage | null;
    },
    sentAttachments: ReadonlyArray<ChatAttachmentInput>,
    options?: { readonly alternateModifier?: boolean },
  ) => {
    if (editing && card) {
      // P3-D: a queued message's line comments stay with it (they were set aside while its text was edited).
      const r = await editCas.runWithCas({
        type: "edit_queued" as const,
        threadId: card.id,
        ...threadMachine,
        inputId: editing,
        text: lineComments.join(text, editingBlocks),
      });
      if (r.ok) void noteSentSecrets(draftKey, text).catch(() => undefined);
      if (r.ok && mounted.current) { setEditing(null); setEditingBlocks(""); setEditingDraft(""); }
      else if (isQueueRevisionMismatch(r.error) && mounted.current) {
        setError(webT("composer.queued.revisionConflict", undefined, locale));
      }
      return;
    }
    // Pasted text going inline (failed or no upload) must fit the host's message limit with everything appended to it:
    // otherwise say why and send nothing.
    const refusesInline = (outgoing: string) => { const reason = pastedTextInlineSendRefusal(outgoing, snapshot.largePastes, uploads.readyPasteChipIdsFor?.(sentAttachments), locale); if (reason) setError(reason); return reason !== null; };
    if (card) {
      // P3-D + S2-15: the thread's line comments and browser annotations ride after the text (v1 legacy send); only those sent are cleared.
      const sentComments = reviewComments;
      const sentAnnotations = browserAnnotations;
      const outgoingText = appendSnapShotContextToMessage(
        lineComments.messageWith(previewAnnotations.messageWith(text, sentAnnotations), sentComments),
        uploads.items,
      );
      if (refusesInline(snapshot.quotedMessage ? fallbackText(snapshot.quotedMessage, outgoingText) : outgoingText)) return;
      // Text typed while the approval was being declined stays; failed sends preserve draft + largePastes.
      if (await followUp(card, outgoingText, { ...options, ...(sentAttachments.length > 0 ? { attachments: sentAttachments } : {}), ...(snapshot.contextRecords.length > 0 ? { contextRecords: snapshot.contextRecords } : {}), ...(snapshot.quotedMessage ? { quotedMessage: snapshot.quotedMessage } : {}) })) {
        if (displayedSelection) rememberFromThread(displayedSelection);
        setError(null);
        if (text) composer.recordSent(text);
        composer.clearAfterSend(snapshot.text, snapshot.largePastes, snapshot.quotedMessage);
        if (sentAttachments.length > 0 || snapshot.largePastes.length > 0) uploads.clearSent(sentAttachments.map((a) => a.id), snapshot.largePastes.map((p) => p.id));
        lineComments.remove(card.id, sentComments.map((comment) => comment.id));
        previewAnnotations.remove(card.id, sentAnnotations.map((annotation) => annotation.id));
      } else {
        composer.restoreAfterFailedSend(snapshot);
      }
      return;
    }
    const ownText = appendSnapShotContextToMessage(text, uploads.items), outgoingText = snapshot.quotedMessage ? fallbackText(snapshot.quotedMessage, ownText) : ownText; // A start has no field for a quote.
    if (refusesInline(outgoingText)) return;
    if (isNewMainThread && await sendToCloud(client, { text: outgoingText, attachments: sentAttachments.length, references: snapshot.contextRecords.length }, { sent: () => { setError(null); if (text) composer.recordSent(text); composer.clearAfterSend(snapshot.text, snapshot.largePastes, snapshot.quotedMessage); }, held: (message) => { if (mounted.current) setError(message); } })) return;
    // Fast stated for a model with a Fast switch, as the chip shows it (v1 withImplicitFastModeDefault).
    // The model must be one an enabled provider lists now (startableSelection); otherwise say why and keep the text.
    const startable = startableSelection(newSelection, providerEntries, newTarget.machine ? null : providersRefused);
    if (!startable.ok) { setError(startable.reason); return; }
    const additionalWorkspaceRoots = isNewMainThread ? newTarget.additionalWorkspaceRoots : [];
    if (additionalWorkspaceRoots.length && !supportsAdditionalFolders) {
      setError(webT("newThread.folders.unsupported", undefined, locale));
      return;
    }
    if (!newTarget.machine) writePersistedLastUsedModel(startable.selection);
    const title = (text || sentAttachments[0]?.name || "Attachment").slice(0, 80);
    const body: CommandBody<"start_thread"> = {
      type: "start_thread", kind: "user", title,
      modelSelection: selectionToSend(startable.selection, providerEntries ?? []),
      runtimeMode: newRuntimeMode,
      ...(planModeEnabled ? { interactionMode: newInteractionMode } : {}),
      text: outgoingText,
      ...(sentAttachments.length > 0 ? { attachments: [...sentAttachments] } : {}),
      ...(snapshot.contextRecords.length > 0 ? { contextRecords: [...snapshot.contextRecords] } : {}),
      ...(newTarget.machine ? { machine: newTarget.machine } : {}),
      ...(newTarget.cwd ? { cwd: newTarget.cwd } : {}),
      ...(newTarget.projectId ? { projectId: newTarget.projectId } : {}),
      ...(newTarget.workspaceStrategy ? { workspaceStrategy: newTarget.workspaceStrategy } : {}),
      ...(additionalWorkspaceRoots.length ? { additionalWorkspaceRoots: [...additionalWorkspaceRoots] } : {}),
    };
    setError(null);
    // #6109: the top section picked with its + when this was sent; the started thread joins it by its card key, which
    // for another machine is machine-scoped (remoteThreadKey), so the join never waits for the card or this view.
    const joinSection = pendingTopSectionForStart();
    const r = await client.startThread(body);
    // Clear persisted __new_thread__ draft on success even if the user switched away while start_thread was in flight.
    if (r.ok && r.value?.threadId) {
      recordLastExecutionMachine(newTarget.machine?.nodeId ?? null);
      joinStartedThread(joinSection, threadKey(r.value.threadId, newTarget.machine ?? undefined));
      if (newTarget.generation !== readNewThreadDraft().generation) return;
      const createdKey = threadKey(r.value.threadId, newTarget.machine ?? undefined);
      if (text) composer.recordSent(text, createdKey);
      composer.clearAfterSend(snapshot.text, snapshot.largePastes, snapshot.quotedMessage);
      if (sentAttachments.length > 0 || snapshot.largePastes.length > 0) uploads.clearSent(sentAttachments.map((a) => a.id), snapshot.largePastes.map((p) => p.id));
      if (mounted.current) setNewSelection(null);
      resetNewThreadWorkspace();
      if (newTarget.machine) {
        shortcutActionToast("success", webT("thread.remoteStarted", { name: newTarget.machine.name || newTarget.machine.nodeId }, locale));
        // The wait runs outside the busy section: the composer is free again as soon as the start is accepted.
        void openRemoteStart(r.value.threadId, newTarget.machine);
      }
      else if (mounted.current) { replaceNextPlace(); onStarted(r.value.threadId); }
    } else if (!r.ok) {
      if (mounted.current) setError(r.error?.message ?? webT("app.hostRefused"));
      composer.restoreAfterFailedSend(snapshot);
    }
  };
  const openRemoteStart = (threadId: string, machine: MachineRef) => waitForRemoteThread(
    () => client.getSnapshot().state.cards, threadId, machine, () => mounted.current,
    key => { replaceNextPlace(); onStarted(key); },
  );
  const queued = handoff.queued;
  // MUX-3 (Cmd+J on a New chat): start the chat without a first message, with the draft's model, folder, project and
  // machine, so the terminal can use its folder. Resolves with the new thread's key, or null when it did not start.
  const startForTerminal = async (): Promise<string | null> => {
    if (newTarget.blocked) return null;
    const startable = startableSelection(newSelection, providerEntries, newTarget.machine ? null : providersRefused);
    if (!startable.ok) { setError(startable.reason); return null; }
    const body = { type: "start_thread" as const, kind: "user" as const, title: webT("mux.newChatTerminal.title", undefined, locale), modelSelection: selectionToSend(startable.selection, providerEntries ?? []), runtimeMode: newRuntimeMode, ...(planModeEnabled ? { interactionMode: newInteractionMode } : {}), ...(newTarget.machine ? { machine: newTarget.machine } : {}), ...(newTarget.cwd ? { cwd: newTarget.cwd } : {}), ...(newTarget.projectId ? { projectId: newTarget.projectId } : {}), ...(newTarget.workspaceStrategy ? { workspaceStrategy: newTarget.workspaceStrategy } : {}) };
    setError(null);
    const joinSection = pendingTopSectionForStart();
    const r = await client.startThread(body);
    if (!r.ok || !r.value?.threadId) {
      if (mounted.current) setError(r.error?.message ?? webT("mux.quickTerminal.failed", undefined, locale));
      return null;
    }
    recordLastExecutionMachine(newTarget.machine?.nodeId ?? null);
    joinStartedThread(joinSection, threadKey(r.value.threadId, newTarget.machine ?? undefined));
    if (!mounted.current || newTarget.generation !== readNewThreadDraft().generation) return null;
    setNewSelection(null);
    resetNewThreadWorkspace();
    if (newTarget.machine) {
      return openRemoteStart(r.value.threadId, newTarget.machine);
    }
    replaceNextPlace();
    onStarted(r.value.threadId);
    return r.value.threadId;
  };
  // Queue edits (edit/reorder/promote/resume/cancel) have no machine field and the host forwards none of them to a
  // thread's machine (crates/goat2-host-core/src/core/commands.rs is_remote_control): say so instead of sending them here.
  const remoteQueueReason = remoteLocked && card?.machine ? webT("thread.remoteQueueUnavailable", { machine: card.machine.name || card.machine.nodeId }, locale) : null;
  const queueRun: typeof run = remoteQueueReason === null ? run : async () => {
    setError(remoteQueueReason);
    return { type: "command_result", reqId: "", ok: false, error: { code: "failed_precondition", reason: "remote_unsupported", message: remoteQueueReason, retryable: false } };
  };
  const preCompactFork = usePreCompactForkControl({
    card,
    run,
    onOpenThread: onOpenThreadKey,
    disabled: Boolean(remoteLocked || fenced),
  });
  const queuedBanner =
    queued.length > 0 && card ? (
      <QueuedMessages
        key={`queued-${card.id}`}
        queued={queued}
        threadId={card.id}
        machine={card.machine}
        running={running}
        canPromoteToSteer={card.canPromoteToSteer}
        queueHeld={card.queueHeld}
        queueRevision={card.queueRevision}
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
  const canSend = (editing !== null ? editingDraft.trim() !== "" : (composer.hasContent || reviewComments.length > 0 || browserAnnotations.length > 0 || uploads.attachments.length > 0) && !uploads.pending && !uploads.hasFailed && !uploads.sendInFlight) && !submitting && openingThread === null && (card !== null || (!startPending && !newTarget.blocked));
  // v1 ChatComposer.tsx:3776-3785: a `/side …` draft in a main thread is a local command, so the composer shows its plain
  // Send (which opens the side chat) instead of the running turn's Stop (lifted composerSideChatPresentation.ts).
  const sideChatAvailable = card !== null && !card.sideChatOf && !editing && onSideCommand !== undefined;
  const { nonce: modelPickerNonce, request: requestModelPicker } = useModelPickerRequests(({ inSideChat }) => {
    if (hidden) return false;
    if (splitPane) return Boolean(document.activeElement?.closest("[data-split-thread-pane]"));
    return Boolean(sideChatOf) === inSideChat;
  });
  // A bot's split thread finds in itself on Cmd/Ctrl+F (ThreadMode handles a thread opened on its own).
  useThreadFindShortcut(splitPane && !hidden && card !== null ? threadKey(card.id, card.machine) : null, splitPaneOwnsFind);
  const activeProvider = providerEntries?.find((p) => p.instanceId === displayedSelection?.instanceId);
  const activeProviderDriver = activeProvider?.driver ?? null;
  const hostSupportsAdditionalFolders = useHostCapability(isNewMainThread && !newTarget.machine ? client : null, "multiFolderThreads") === true;
  const supportsAdditionalFolders = hostSupportsAdditionalFolders && supportsAdditionalWorkspaceFolders(activeProvider);
  const providerCwd = card ? effectiveThreadCwd(card) : (newTarget.machine ? null : (newTarget.cwd ?? null));
  // Workspace provider commands are listed by this host for a folder; a remote thread's folder is on its machine.
  const workspaceCommands = useV1ProviderCommands(activeProvider, card?.machine ? null : providerCwd);
  const providerAllowsFork = engineProvider ? supportsProviderFork(engineProvider) : true;
  const canFork = card !== null && !card.sideChatOf && !editing && providerAllowsFork;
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
  // /compact is a send too: a Hub bot conversation's goes out under the same fence (#6208).
  const compactTarget = card ? threadSendTarget(client, card) : null;
  const compaction = useManualCompaction({ threadId: card?.id ?? null, machine: card?.machine ?? null, ...(compactTarget ? { target: compactTarget } : {}), canSend: () => !card || hubSend.resolve(card) !== null, provider: engineProvider, disabledReason: compactDisabledReason });
  const handleClearSession = async () => {
    if (!card || fenced) return;
    const res = await run({
      type: "clear_session",
      threadId: card.id,
      reason: card.kind === "bot" ? "bot_session_reset" : "user_clear",
      ...threadMachine,
    });
    if (res.ok && mounted.current) setError(null);
  };
  const triggers = useV1ComposerTriggers({
    cwd: providerCwd,
    ...pullRequestSearchContext(card, newTarget.cwd ?? null, newTarget.machine ?? null),
    threadId: viewId,
    providers: providerEntries,
    providerDriver: activeProviderDriver,
    providerSlashCommands: workspaceCommands.commands,
    providerSkills: workspaceCommands.skills,
    compactSlashCommandAvailable: Boolean(compaction.onCompact && !compaction.compactDisabled && !thread.openRequests.some((request) => request.kind !== "usage_limit") && uploads.items.length === 0 && composer.contextRecords.length === 0 && reviewComments.length === 0 && browserAnnotations.length === 0 && /^\/\S*$/.test(draft)),
    sideChatAvailable,
    canFork,
    canClear: Boolean(card && !fenced),
    boardAvailable: onOpenBoard !== undefined && card !== null && !card.sideChatOf && !editing,
    interactionModeEnabled: planModeEnabled,
    onInteractionModeChange: changeInteractionMode,
    suspended: editing !== null || dock.active === "question" || dock.inputDisabled, modelCommandOnly: cloudStart,
    editorRef: inputRef,
    onOpenModelPicker: requestModelPicker,
    onClearSession: () => { void handleClearSession(); },
    ...(onOpenBoard ? { onOpenBoard } : {}),
    ...(onOpenComputerUseSettings ? { onOpenComputerUseSettings } : {}),
    onForkThread: () => {
      if (!card || card.sideChatOf) return;
      // The machine-scoped key: a bare id would fork a local thread with the same id (fork_thread is not forwarded).
      void forkOperation({ client, threadId: threadKey(card.id, card.machine), open: onStarted });
    },
  });
  // Close Prompt Stash menu automatically whenever a composer trigger popover opens so both never compete.
  useStashMenuYieldsTo(triggers.open, composer.setStashMenuOpen);
  const runningPrimary = running && !sideChat.composerTextIsLocal(draft, sideChatAvailable);
  const { toMain } = useMainComposerBridge({ card, pending: openingThread !== null, sideChatOf, dock, modelPending, snap, followUp, draft, inputRef, locale, editing, composer, remoteThreadContextSupported, setError, mounted });
  const macPlatform = typeof navigator !== "undefined" && /mac|iphone|ipad|ipod/i.test(navigator.platform);
  const sendLabels = followUpSendButtonLabels({
    editing: editing !== null,
    running: runningPrimary,
    card,
    followUpBehavior,
    canPromoteToSteer: providerSupportsActiveSteering(engineProvider),
    macPlatform,
    locale,
  });
  const canDropThreadContext = editing === null && dock.active !== "question" && !dock.inputDisabled;
  // The host's next-prompt suggestion, offered by the empty composer of a thread whose last run finished.
  const promptSuggestion = useComposerPromptSuggestion({
    suggestion: card ? view?.promptSuggestion : null,
    idle: !running && editing === null && dock.active === null && !dock.inputDisabled,
    needsYou: (card?.openAsks ?? 0) > 0,
    planMode: interactionMode === "plan",
  });
  const handleDropThreadContext = (refs: ReadonlyArray<V1DroppedThreadContextRef>) => insertDroppedThreadContext(client, card, inputRef, refs);
  const { heldNativeTurnId, stoppingHeldTurn, handleStopHeldTurn, stoppingBackgroundWork, handleStopBackgroundWork, goalControlPending, handleGoalControl, activeRunStop, effectiveStopButton, forceStopping, handleForceStop } = useThreadRunControls({ card, viewId, activeRunId, running, fenced, run, mounted, setError, effectiveCards, remoteMoreCommands, providerEntry: engineProvider });
  // One identity for the composer's change and send handlers: the dock and submit are new values on every render, and fresh
  // handlers re-rendered the whole composer on every streamed delta.
  const changeDraft = useStableCallback((text: string) => { dock.onInput(text); workspaceCommands.refresh(); });
  const submitFromComposer = useStableCallback((opts?: { readonly alternateModifier?: boolean }) => sendUnlessHeld(inputRef, opts, () => void submit(opts)));
  // While a turn runs, a single circular primary action slot switches between Send (when sendable draft content
  // exists and the turn is not stopping, steering/queuing while Esc remains active) and Stop (empty or stopping).
  const hasRunningDraft =
    composer.hasContent ||
    editing !== null ||
    reviewComments.length > 0 ||
    browserAnnotations.length > 0 ||
    uploads.attachments.length > 0;
  const hasAnyDraftOrAttachment =
    hasRunningDraft ||
    uploads.items.length > 0 ||
    uploads.pending ||
    uploads.hasFailed;
  const stopRequested = effectiveStopButton.isStopping || activeRunStop !== null;
  const requestStopFromComposer = useStableCallback(effectiveStopButton.requestStop);
  const persistence = useThreadPersistence({
    card, selection: displayedSelection, provider: activeProvider, change: card ? handleThreadModelChange : setNewSelection,
    locked: Boolean(hidden || openingThread || remoteLocked || fenced || prepFailed || snap.connection !== "open" ||
      submitting || modelPending || hasActiveOutbox || thread.starting.length ||
      (card ? !snap.cardsReady || !view?.caughtUp || view.subscriptionError || view.cursor?.epoch !== card.epoch ||
        Math.max(view.cursor.seq, view.lines.at(-1)?.seq ?? 0) !== card.appliedSeq : startPending)),
    running, activeRunId, stopping: stopRequested, goalPending: goalControlPending,
    hasQueue: queued.length > 0 || thread.steering.length > 0, run, stop: requestStopFromComposer,
  });
  const { pickModel, modelLocked, accountSwitch, renderRateLimit } = useThreadModelPick({ change: card ? (remoteLocked ? null : handleThreadModelChange) : openingThread ? null : setNewSelection, locked: persistence.choice?.enabled === true && (running || Boolean(card?.activeRunId)), selection: displayedSelection, entries: providerEntries, threadId: card?.id ?? null, machine: usageMachine, running });
  // Build the shortcut scope inside the ref callback. Reading draftKey in the inline bind call
  // prevents React Compiler from caching the drop handler and live action across streamed deltas.
  const bindPersistencePane = (pane: HTMLDivElement | null) => persistenceActions.bind(
    JSON.stringify([draftKey, card?.epoch, displayedSelection?.instanceId, displayedSelection?.model]),
    persistence.choice,
  )(pane);
  const showStop = Boolean(runningPrimary && card && (!hasRunningDraft || stopRequested));
  const liveAction = useComposerLiveAction({
    scopeKey: draftKey ?? sideChatOf?.id ?? "thread:new",
    mode: "thread_live",
    threadId: draftThreadId ?? sideChatOf?.id ?? undefined,
    contextLabel: card?.title ?? undefined,
    disabled: dock.inputDisabled || editing !== null || fenced || Boolean(openingThread) || dock.active !== null,
    // A live voice session runs on this machine, so a cloud start offers its Send only.
    hasAnyDraftOrAttachment: hasAnyDraftOrAttachment || cloudStart,
    showStop,
  });
  const primaryActionButton = (
    <ComposerPrimaryActionButton
      mode={liveAction.mode}
      canSend={canSend}
      sendAriaLabel={sendLabels.ariaLabel}
      sendTitle={sendLabels.title}
      onSend={submitFromComposer}
      stop={effectiveStopButton}
      liveMode={liveAction.liveMode}
      liveAriaLabel={liveAction.liveAriaLabel}
      liveTitle={liveAction.liveTitle}
      onLivePrepare={liveAction.onLivePrepare}
      onLiveAction={liveAction.onLiveAction}
    />
  );
  // The timeline's older-history control, cached on what it shows: built inline in the timeline's props it was new on every
  // streamed delta and re-rendered the history control and every row reading it.
  const timelineHistory = { hasOlder: thread.hasOlder, loading: view ? view.pageReqId !== null : false, error: view?.pageError ? localizeHostError(view.pageError, locale) : null, onLoadOlder: loadOlder, onFindOlder: findOlder };
  // The banner stack reads the view's lines and running items only: keyed on the view object it rebuilt on every streamed delta.
  const viewLines = view ? view.lines : null;
  const bannerRunning = fenced || !view ? NO_RUNNING : view.running;
  const sendButton = toMain
    ? <div style={{ display: "flex", gap: 6, alignItems: "center" }}>{toMain}{primaryActionButton}</div>
    : primaryActionButton;
  // Persistence status joins the composer's attached banners beside the queued messages: the stack's attached slot is always
  // drawn, so its Pause, Resume and Stop never fold behind the peek when Goal or another notice is in front.
  const sectionBanner = !card && !openingThread && sideChatOf === undefined ? <NewThreadSectionSlot /> : null;
  const attachedBanners = persistence.status || queuedBanner || sectionBanner ? <>{sectionBanner}{persistence.status}{queuedBanner}</> : null;
  return (
    <PanelThreadContext value={panelThreadId}><div data-thread-main="" ref={bindPersistencePane} style={{ boxSizing: "border-box", containerType: "inline-size", display: "flex", flex: 1, flexDirection: "column", minHeight: 0, minWidth: 0, overflow: "clip", position: "relative", width: "100%" }}>
      {!card && !openingThread && startPending && <div role="status" style={{ padding: "8px 16px" }}>{webT("thread.starting", undefined, locale)}</div>}
      {/* v1 ChatView's conversation area (ChatView.tsx:3458-3461) holds v1's MessagesTimeline, which scrolls, pins
          to the end and pages older history itself. */}
      {/* A failed subscription sits in the composer's chat lane (beside the floating details card, never under it) above
          the lines the view kept; an unreachable machine's view resumes on its own (@goat2/client remoteThreadRecovery). */}
      {card && view?.subscriptionError ? (
        <ThreadReadError onRetry={() => { if (viewId !== null) client.retryThreadView(viewId); }}>{view.subscriptionError}</ThreadReadError>
      ) : null}
      {card && view?.subscriptionError && settled.lines.length === 0 ? (
        // Nothing kept to show: the composer stays at the bottom of the pane.
        <div style={{ flex: 1, minHeight: 0 }} />
      ) : card && view && empty !== undefined && agents.counts.total === 0 && agents.nativeAgentsDropped === 0 && outbox.length === 0 && !thread.hasOlder && !view.lines.some((line) => line.type === "input.accepted")
        && (view.caughtUp || card.latestAnswerExcerpt === "") ? empty
        : card && view && settled.replaying && settled.lines.length === 0 && outbox.length === 0 && thread.starting.length === 0 ? <TimelineReplaySkeleton />
        : card && view ? (
        // v1 CSS is scoped to [data-v1] descendants, so the boundary itself is laid out inline.
        <V1Boundary data-timeline={card.id} style={{ display: "flex", flex: 1, flexDirection: "column", minHeight: 0, minWidth: 0 }}>
          <div className="relative flex min-h-0 min-w-0 flex-1 flex-col bg-background">
          <V1ThreadTimeline parentThreadLink={card.parent ? { threadId: threadKey(card.parent.threadId, card.machine), title: parentCard?.title ?? webT("thread.parentFallbackTitle", undefined, locale) } : null} forkedFromLink={!card.parent && card.forkedFrom ? { threadId: threadKey(card.forkedFrom.threadId, card.machine), title: forkedFromCard?.title ?? webT("thread.parentFallbackTitle", undefined, locale) } : null} enableFind threadId={threadKey(card.id, card.machine)} panelThreadId={panelThreadId ?? undefined} threadMachineProviders={card.machine ? threadMachineProviders.entries : null} lines={settled.lines} streaming={fenced ? NO_STREAMING : view.streaming} stopped={fenced} streamKinds={view.streamKinds} running={fenced ? NO_RUNNING : runningWithLiveWork({ threadId: card.id, running: view.running, liveWork: view.liveWork, endingWork: view.endingWork, lines: settled.lines })} onOpenThread={onStarted}
            // A bot conversation (a bot's chat or one of its Slack conversations) beside the bot chat reads as the bot chat:
            // messages and decisions only. Its full trace stays one click away (the pane's Full button opens the thread view).
            {...(splitPane && card.kind === "bot" ? { rowsFilter: splitBotRowsFilter } : {})}
            enableTurnFork={!card.sideChatOf && card.kind !== "bot" && !fenced && providerAllowsFork}
            enableCheckpointRollback={!card.sideChatOf && card.kind !== "bot" && card.kind !== "worker" && !fenced && Boolean(effectiveThreadCwd(card))}
            onSetComposerDraft={setComposerDraftFromTimeline}
            onVisualFollowUp={fenced ? undefined : sendVisualFollowUp}
            botName={bot?.name ?? null} locale={locale}
            conversationSubagents={agents.entries}
            onOpenAgentsPanel={openAgentsPanel}
            cwd={effectiveThreadCwd(card) ?? effectiveThreadCwd(sideChatOf) ?? undefined} isCompacting={compaction.compacting} awaitingUser={hasBlockingOpenRequest(thread.openRequests) ? (dock.active === "approval" ? "approval" : dock.active === "question" ? "input" : null) : null} awaitingRequestId={dock.activeRequestId}
            history={timelineHistory}
            foldedTurns={view.foldedTurns} foldPages={view.foldPages} onExpandFoldedTurn={expandFoldedTurn}
            pending={pending}
            firstSeen={fenced ? undefined : view.firstSeen}
            starting={!fenced && !prepFailed && (thread.starting.length > 0 || hasActiveOutbox)}
            // P5-W: a failed workspace preparation's Retry re-prepares the run without a new message (retry_thread).
            // A thread on another machine retries there when this host forwards its commands (remoteThreadCommands;
            // goat2-host-peer thread_commands.rs forwards retry_thread with skipSetup/expectedRunId), as GOAT 1 offers
            // Retry on every environment it is connected to (TimelineWorkEntryRow.tsx:329-340 @ 916b5ccc1b2).
            onRetryWorkspacePreparation={remoteLocked ? undefined : retryPreparation} onSkipSetup={remoteLocked ? null : skipSetup} onApproveSetup={canApproveSetup ? approveSetup : null} onCancelSetup={canCancelSetup && onDeleteThread ? cancelSetup : null} setupWorkspace={card.workspace ?? undefined}
            composerArea={composerAreaNode} />
          </div>
        </V1Boundary>
      ) : card ? (
        // An open thread whose view is not made yet (first frame): its timeline follows, never the new-thread hero.
        <div style={{ flex: 1, minHeight: 0 }} />
      ) : openingThread ? (
        // An open thread whose card has not arrived yet: a status above its composer until the cards catch up, never
        // the new-thread hero; once caught up a thread id with no card is a new thread (ThreadMode).
        <div data-thread-opening="" role="status" style={{ alignItems: "center", color: "var(--goat2-faint)", display: "flex", flex: 1, fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: 12, justifyContent: "center", minHeight: 0 }}>
          <span {...(snap.connection === "closed" ? {} : { "data-goat-skeleton-delay": "" })}>{webT(snap.connection === "closed" ? "thread.opening.notConnected" : "thread.opening.updating", undefined, locale)}</span>
        </div>
      ) : (
        // A new thread: v1's draft hero above the composer, the pair centred in the pane (v1 draft view; pb-4 under it).
        <div data-new-thread="" style={{ display: "flex", flex: 1, flexDirection: "column", justifyContent: "flex-end", minHeight: 0, paddingBottom: 16 }}>
          <NewThreadHero />
        </div>
      )}
      <div ref={attachComposerArea} data-chat-composer-area="" data-chat-composer-drop-target="" style={{ display: "flex", flexDirection: "column", flexShrink: 0, paddingInlineStart: card || openingThread ? "var(--chat-lane-inset-start, 0px)" : 0, paddingInlineEnd: card || openingThread ? "var(--chat-lane-inset-end, 0px)" : 0 }}>
        <StatusBanners items={statusBanners} renderRateLimit={renderRateLimit} onReconnect={reconnectNow} onOpenStorage={openStorageSettings} workspace={card?.workspace?.worktreePath ? <WorkspaceRestoreBanner key={threadKey(card.id, card.machine)} threadId={threadKey(card.id, card.machine)} worktreePath={card.workspace.worktreePath} runKey={`${thread.activeRunId ?? ""}:${card.status}`} /> : null} />
        {handoffFeedback && handoffFeedback.threadId === viewId && <div data-composer-lane="" style={{ marginBottom: 6 }}>
          <WorktreeHandoffResult result={handoffFeedback.result} onDismiss={dismissHandoffFeedback} />
        </div>}
        {card && <PressureHoldBanner threadId={card.id} machine={card.machine} />}
        {card && !hidden && <WorkspaceRefusal threadId={card.id} machine={card.machine} engine={card.engine} modePending={runtimeMode !== card.engine.runtimeMode} selectedModel={displayedSelection} onOpenThread={onOpenThreadKey} onChooseAi={requestModelPicker} openRequests={thread.openRequests} />}
        {notice && <div role="alert" data-side-chat-notice="" data-composer-lane="" style={{ marginBottom: 6, color: "var(--goat2-muted, #5D5D5D)", fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: 12 }}>
          {notice.text} · <button type="button" aria-label={webT("thread.dismiss", undefined, locale)} onClick={notice.dismiss} className="cursor-pointer rounded-xs hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring" style={{ background: "transparent", border: "none", color: "inherit", font: "inherit", padding: 0, textDecoration: "underline" }}>{webT("thread.dismiss", undefined, locale)}</button>
        </div>}
        {dock.error && <div role="alert" data-composer-lane="" style={{ marginBottom: 6, color: "var(--goat2-muted, #5D5D5D)", fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: 12 }}>{localizeHostError(dock.error, locale)}</div>}
        {(error || editing) && <div data-volatile-composer-edit={editing !== null ? "" : undefined} role={error ? "alert" : undefined} data-composer-lane="" style={{ marginBottom: 6, color: "var(--goat2-muted, #5D5D5D)", fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: 12 }}>
          {error ? localizeHostError(error, locale) : <>{webT("thread.editingQueued", undefined, locale)} · <button type="button" aria-label={webT("thread.cancelEditing", undefined, locale)} onClick={() => { setEditing(null); setEditingBlocks(""); setEditingDraft(""); }} className="cursor-pointer rounded-xs hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring" style={{ background: "transparent", border: "none", color: "inherit", font: "inherit", padding: 0, textDecoration: "underline" }}>{webT("thread.cancel", undefined, locale)}</button></>}
        </div>}
        <V1ThreadComposer
          variant="thread"
          onShortcutStop={running && card && !effectiveStopButton.isStopping ? requestStopFromComposer : undefined}
          providerUsage={usage}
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
            card && viewLines ? (
              <V1ThreadComposerBannerStack
                threadId={threadKey(card.id, card.machine)}
                card={card}
                cards={effectiveCards}
                lines={viewLines}
                runningItems={bannerRunning}
                agents={agents.entries}
                isRunning={running}
                fenced={fenced}
                parentAwaitingUser={hasBlockingOpenRequest(thread.openRequests) || dock.active === "approval"}
                hasBlockingTopDrawer={dock.active !== null}
                composerHasContent={composer.hasContent}
                runStop={activeRunStop}
                providerDriver={engineProvider?.driver ?? card.engineRef?.driver ?? null}
                activeRunId={activeRunId}
                providers={providerEntries}
                {...(handleForceStop ? { forceStopping, onForceStop: () => void handleForceStop() } : {})}
                {...(heldNativeTurnId !== null ? { stoppingHeldTurn, onStopHeldTurn: () => void handleStopHeldTurn(heldNativeTurnId) } : {})}
                stoppingBackgroundWork={stoppingBackgroundWork} currentCheckoutBranch={currentCheckoutBranch} restoringBranch={restoringBranch}
                onOpenThread={onOpenThreadKey} onStopBackgroundWork={handleStopBackgroundWork}
                goalControlPending={goalControlPending} onGoalControl={handleGoalControl} onRestoreBranch={handleRestoreBranch} usageLimit={usageLimit}
                {...(remoteLocked ? {} : {
                  onRetryUsageLimit: async (runId: string | null) => { const r = await run({ type: "retry_thread", threadId: card.id, ...(runId ? { expectedRunId: runId } : {}), ...threadMachine }); return r.ok ? null : r.error?.message ?? webT("worktree.setupRefusal.failed"); },
                  onDismissUsageLimit: async (requestId: string | null) => { if (!requestId) return null; const r = await run({ type: "resolve_request", threadId: card.id, requestId, outcome: "cancel", ...threadMachine }); return r.ok ? null : r.error?.message ?? webT("worktree.setupRefusal.failed"); },
                })}
                attachedAbove={attachedBanners}
                {...(remoteLocked ? {} : { onRetryProviderWait: retryPreparation, onChangeModel: requestModelPicker })}
              />
            ) : attachedBanners
          } drawer={dock.drawer}
          triggerMenu={<V1ComposerTriggerMenu issueSearchAvailable={triggers.issueSearchAvailable} open={triggers.open} triggerKind={triggers.trigger?.kind ?? null} items={triggers.items} highlightedIndex={triggers.highlightedIndex} isLoading={triggers.isLoading} emptyMessage={triggers.emptyMessage} errorText={triggers.errorText} onRetrySearch={triggers.onRetrySearch} onHighlightIndex={triggers.setHighlightedIndex} onSelect={triggers.selectItem} onDismiss={triggers.dismiss} />}
          stashBadge={!editing && dock.active !== "question" && composer.stashEntries.length > 0 ? <V1ComposerStashBadge count={composer.stashEntries.length} menuOpen={composer.stashMenuOpen} onToggleMenu={() => composer.setStashMenuOpen((open) => !open)} /> : null}
          stashMenu={!editing && dock.active !== "question" && composer.stashMenuOpen ? <V1ComposerStashMenu entries={composer.stashEntries} shortcutLabel={composer.stashShortcutLabel} onRestore={composer.restoreStashEntry} onDelete={composer.deleteStashEntry} onClose={() => composer.setStashMenuOpen(false)} /> : null}
          input={<>{editing === null && dock.active !== "question" ? <ComposerQuote quote={composer.quotedMessage} onRemove={() => { composer.setQuotedMessage(null); inputRef.current?.focusAtEnd(); }} /> : null}{card && reviewComments.length > 0 && <lineComments.Chips threadId={card.id} comments={reviewComments} />}{card && browserAnnotations.length > 0 && <previewAnnotations.Chips threadId={card.id} annotations={browserAnnotations} />}<V1ComposerEditor draftIdentity={`${keepsSideDraft ? "side" : "thread"}:${draftKey ?? "new"}:${editing ?? "draft"}`} ref={inputRef} secretDestination={newTarget.machine} value={editing !== null ? editingDraft : draft} placeholder={dock.placeholder ?? webT(cloudStart ? "thread.cloudComposerPlaceholder" : "thread.composerPlaceholder", undefined, locale)} suggestion={promptSuggestion} ariaLabel={webT("thread.composerAria", undefined, locale)} disabled={dock.inputDisabled} isRunning={runningPrimary && editing === null && dock.active !== "question"} largePastes={editing !== null ? [] : composer.largePastes}
            {...(editing === null ? { contextRecords: composer.contextRecords, onContextRecordsChange: composer.setContextRecords, draftChips: composer.draftChips, onDraftChipsChange: composer.setDraftChips } : {})}
            onChange={editing !== null ? setEditingDraft : changeDraft} onSubmit={submitFromComposer}
            onTriggerEvent={triggers.onTriggerEvent} onEditorKeyDown={triggers.onEditorKeyDown}
            onHistoryNavigate={(dir) => (editing !== null || dock.active === "question" ? false : composer.navigateHistory(dir))}
            onStash={() => (editing !== null || dock.active === "question" ? false : composer.stashCurrentDraft())}
            {...(editing === null && dock.active !== "question" ? { onPasteFiles: (files) => { if (uploads.available) uploads.add([...files]); else notifyFileAttachmentsUnavailable(); }, onPasteFolders: (folders) => addComposerFolders({ folders, editor: inputRef.current, remote: threadOnRemote }) } : {})}
            {...(editing === null ? { onLargePaste: composer.handleLargePaste, onRemoveLargePaste: composer.removeLargePaste, onExpandLargePaste: composer.expandLargePaste, onReplaceLargePaste: composer.replaceLargePaste, pasteUploadItems: uploads.items, pasteUploadsAvailable: !keepsSideDraft && uploads.available, onRetryPasteUpload: uploads.retry } : {})} /></>}
          picker={<div data-composer-model-phrase="" style={{ display: "flex", alignItems: "center", gap: 0, minWidth: 0, flexShrink: 1 }}><CloudModelSlot newThread={isNewThread} label={webT("thread.newThreadLabel", undefined, locale)} openRequestNonce={modelPickerNonce}><ModelChip accountScope="thread" deferRequest={accountSwitch} persistence={persistence.choice} disabled={modelLocked} scopeKey={viewId} selection={displayedSelection} onChange={pickModel} label={card?.title ?? webT("thread.newThreadLabel", undefined, locale)} error={modelChange.error} applying={card ? modelChange.applying : false} handoffReady={Boolean(card?.handoffPending && !running)} switchingStopsTurn={running} locked={providerLock} openRequestNonce={modelPickerNonce}
            {...(card?.machine ? { machine: card.machine, entriesOverride: threadMachineProviders.entries, ...(remoteLocked ? { lockedReason: [webT("modelChip.remoteLocked", { machine: card.machine.name || card.machine.nodeId }, locale), threadMachineProviders.error].filter(Boolean).join(" ") } : {}) } : !card && !openingThread && newTarget.machine ? { machine: newTarget.machine, entriesOverride: newTarget.providers } : {})} /><ContextUsageRing key={viewId ?? "new"} provider={openingThread ? null : engineProvider} machine={card ? card.machine : newTarget.machine} usage={contextUsage} fallbackMaxTokens={contextFallbackMaxTokens} modelName={contextModelName} onCompact={compaction.onCompact} compactDisabled={compaction.compactDisabled} compactBusy={compaction.compacting} compactDisabledReason={compaction.compactDisabledReason} compactError={compaction.compactError} preCompactionRecommended={card?.preCompactionRecommended} onPreCompactFork={preCompactFork.onPreCompactFork} preCompactForkBusy={preCompactFork.preCompactForkBusy} preCompactForkError={preCompactFork.preCompactForkError} /></CloudModelSlot></div>}
          voice={{ scopeKey: draftKey ?? sideChatOf?.id ?? "thread:new", disabled: dock.inputDisabled || editing !== null, onTranscript: (text) => inputRef.current?.insertTextAtCursor(text) }}
          runtimeMode={cloudStart ? undefined : runtimeMode} onRuntimeModeChange={remoteLocked || openingThread ? null : changeRuntimeMode}
          interactionMode={interactionMode} showInteractionModeToggle={planModeEnabled && !cloudStart}
          onToggleInteractionMode={() => { if (!openingThread) changeInteractionMode(interactionMode === "plan" ? "default" : "plan"); }}
          dropTargetKey={draftKey !== null ? `thread:${draftKey}` : sideChatOf ? `side:${sideChatOf.id}` : "thread:new"}
          editorRef={canDropThreadContext ? inputRef : undefined} pinnedSkills={triggers.pinnedSkills} folderDropRemote={threadOnRemote} workspaceCwd={providerCwd}
          onDropThreadContext={canDropThreadContext ? handleDropThreadContext : null}
          // A cloud start takes text. Files that the draft has already stay in sight, so a person can take them out.
          showAttach={!cloudStart} attachments={editing === null && dock.active !== "question" && !(cloudStart && uploads.items.length === 0) ? uploads : null}
          contextStrip={!card && !openingThread && sideChatOf === undefined ? <NewThreadToolbar supportsAdditionalFolders={supportsAdditionalFolders} trailing={<NewChatOpenTerminal onStart={startForTerminal} />} /> : undefined}
          send={dock.primary ?? sendButton} />
      </div>
      {!card && !openingThread && <div aria-hidden="true" style={{ flex: 1, minHeight: 0 }} />}
    </div></PanelThreadContext>
  );
}
