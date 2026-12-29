// The lazy English strings this screen names (src/i18n/groups, P14-4b): registered before any of its modules render.
import "../i18n/groups/bot.ts";
import { useStableCallback } from "../lib/useLatest.ts";
// The bot chat: the bot's session thread timeline, its composer and model picker.
import { useWelcomeBotModel } from "../bot-home/useWelcomeBotModel.ts";
import { Button as ProviderButton } from "../providers/ui.tsx";
import { effectiveThreadCwd } from "../host/threadCwd.ts";
import { useEffect, useRef, useState, type ReactNode } from "react";
import { isKnownTurnItem } from "@goat2/contracts-rs";
import type { RuntimeModeKnown } from "@goat2/contracts-rs";
import { useV1ProviderCommands } from "../surfaces.ts";
import * as P from "../paper/parts.tsx";
import { shallowEqual, useClient, useHostSelector, useThread, useThreadView } from "../host/HostProvider.tsx";
import { botCanSend, botSendTarget, outboxBelongsToBot, poolDraftKey, poolMainReaderFor } from "../bot-home/poolMainBot.ts";
import { remoteBotModelLock } from "../bot-home/remoteBotModel.ts";
import { useHostCapability } from "../host/hostCapabilityHook.ts";
import { botChatCardsEqual } from "../bot-home/botChatCards.ts";
import { INITIAL_COMPUTER_USE_STATE, usageLimitRecovery } from "@goat2/client";
import { couldBeSuppressedBotAssistantReplyPrefix, isBotWorkingNote, isSuppressedBotAssistantReply, sanitizeBotAssistantText } from "../bot-home/botReplySanitizer.ts";
import { useRemoteThreadCommands, useRemoteThreadCommandsFlag } from "../host/remoteThreadCommands.ts";
import { commandKeepingUncertainKey } from "../host/uncertainWrites.ts";
import { useDesktopAgentCursor } from "../host/useDesktopAgentCursor.ts";
import { useComposerDock } from "../requests/useDock.tsx";
import { useStashMenuYieldsTo } from "../composer/useThreadComposerState.ts";
import { insertDroppedThreadContext } from "../composer/insertDroppedThreadContext.ts";
import { useComposerPromptSuggestion } from "../composer/useComposerPromptSuggestion.ts";
import { signalFace } from "../face/faceStage.ts";
import { type BotRowData } from "../host/store.ts";
import { useBotPendingTimeline } from "./useBotPendingTimeline.ts";
import { remoteThreadContextUnsupportedError, useRemoteThreadContextSupported } from "../host/remoteThreadContextCapability.ts";
import { threadKey } from "../host/threadIdentity.ts";
import type { TurnItem } from "../host/wire.ts";
import { subscribeModelPickerToggle } from "../ui-state/v1ShortcutsDispatch.ts";
import { clock } from "../lib/format.ts";
import { isBotChatDraft } from "../bot-home/botChatRows.ts";
import { useBotChatRowsFilter } from "../bot-home/useBotChatRowsFilter.ts";
import type { OutboxEntry } from "../host/outbox.ts";
import { botTargetRecord, chatAddressesBots, isSessionCommand, otherBotTarget, outboxBotTarget } from "../composer/botTargetRecord.ts";
import { ComposerBotTargetBar } from "../composer/ComposerBotTargetBar.tsx";
import { BotChatReadError, BotChatTranscriptLayer, useBotChatPolish } from "../bot-home/BotChatPolish.tsx"; import { ComposerQuote } from "../quote/ComposerQuote.tsx"; import { toastManager } from "../components/ui/toast.tsx"; import { quoteMessage } from "../quote/quotedMessage.ts"; import { fallbackText } from "@goat2/client/quoted-reply";
import { BotEmptyState, isBotChatEmpty, seedEmptyDraft } from "../bot-home/BotEmptyState.tsx";
import { BotLiveStatusFooter, hasActiveBotTool, hasStreamedBotAssistantText } from "../bot-home/BotLiveStatusFooter.tsx";
import { useBotActiveWork } from "../bot-home/botActiveWork.ts";
import { useLocalNodeId } from "../fleet/fleetSnapshot.ts";
import { hasVisibleBotChatActivity, localizeAskAnswer } from "../bot-home/botChatText.ts";
import { addComposerFolders, notifyFileAttachmentsUnavailable } from "../surfaces.ts";
import { Face } from "../bot-home/Face.tsx";
import { executeReturnToBotAction, sendComputerUseControl } from "../threads/thread-mode/computerUse.ts";
import { clearThreadManualUnread, isThreadManuallyUnread, readByPerson, useAttendedRead } from "../threads/useReadBaselines.ts";
import { QueuedMessages } from "../threads/QueuedMessages.tsx";
import { buildGoalControlCommand } from "@goat2/client/goal-control";
import { isQueueRevisionMismatch } from "@goat2/client/queue-rpc";
import { useQueueCasControl } from "../composer/useQueueControl.ts";
import { botChatOwnsFind, useThreadFindShortcut } from "../threads/threadFindShortcut.ts";
import { PressureHoldBanner } from "../threads/PressureHoldBanner.tsx";
import { cardActiveRun, pendingBackgroundWorkHoldsTurn, collapseV1CapabilityContextForDraft, createV1ThreadChipInsertion, expandV1CapabilityChipsForSend, hasActiveComputerUseStrip, WorkspaceRestoreBanner, stopParentBackgroundWork, ThreadComputerUseStrip, useComposerAttachmentUploads, useFollowUpBehavior, useV1ComposerTriggers, useV1ThreadComposerState, V1Boundary, V1BotMarkdown, V1ComposerEditor, V1ComposerStashBadge, V1ComposerStashMenu, V1ComposerTriggerMenu, V1ThreadComposer, V1ThreadComposerBannerStack, V1ThreadTimeline, type V1ComposerEditorHandle, type V1DroppedThreadContextRef } from "../surfaces.ts";
import { useAgents } from "../agents/useAgents.ts";
import { deriveHostRunStop, usePersistentComposerStop } from "../threads/usePersistentComposerStop.ts";
import { ComposerPrimaryActionButton } from "../composer/ComposerPrimaryActionButton.tsx";
import { useComposerLiveAction } from "../voice/useComposerLiveAction.ts";
import { pastedTextInlineSendRefusal } from "../composer/largePaste.ts";
import { pullRequestSearchContext } from "../composer/pullRequestSearchContext.ts";
import { hasBlockingOpenRequest } from "../composer/threadComposerBanners.ts";
import { ContextUsageRing } from "../threads/ContextUsageRing.tsx";
import { resolveContextWindowFallbackMaxTokens, resolveContextWindowModelDisplayName } from "../threads/contextWindowCatalog.ts";
import { useManualCompaction } from "../threads/useManualCompaction.ts";
import { isStandaloneClearCommand } from "@goat2/client/composer-trigger";
import { hasCompactableConversation, isPlainCompactCommand, trimComposerMessage } from "../threads/compactAvailability.ts";
import { deriveStatusBanners, StatusBanners, useHostDiskCritical } from "../threads/StatusBanners.tsx";
import { useNavigate } from "~/npm-shims/tanstack-react-router.tsx";
import { useProviderUsage } from "../agents/useProviderUsage.ts";
import { WorkspaceRefusal } from "../workspace-transfer/WorkspaceRefusal.tsx";
import { DEFAULT_SELECTION, ModelChip, modelChangePending, useBotModelChange, useThreadModelChange, type Selection } from "../providers/ModelChip.tsx";
import { useProviderEntries } from "../providers/context.tsx";
import { useMachineProviders, type MachineProviders } from "../providers/machineProviders.ts";
import { followUpModeOf, followUpSendButtonLabels, providerSupportsActiveSteering } from "../host/followUpMode.ts";
import { appendSnapShotContextToMessage } from "../desktop/snapShot.ts";
import { t as webTForLocale, useWebLocale, webT } from "../i18n/index.ts";
import { useBotModelDock } from "../bot-home/BotModelDock.tsx";
import { BotStallDock } from "../bot-home/BotStallDock.tsx";
import { HostPoolFailoverBanner } from "../bot-home/PoolFailoverBanner.tsx";
import { ProactiveBriefingCard } from "../bot-home/deferredProactiveBriefingCard.tsx";
import { useDeferredMount } from "../bot-home/deferredMount.tsx";
import { BotHistoryPlaceholder, BotTranscriptSkeleton } from "../bot-home/BotTranscriptSkeleton.tsx";
import { BotBareHistoryFallback, useBotHistoryBridge } from "../bot-home/useBotHistoryBridge.tsx";
import { btn } from "./rail.tsx";

function BotModelPicker({ bot, running, openRequestNonce, welcome, machineProviders }: { machineProviders: MachineProviders; bot: BotRowData; running: boolean; openRequestNonce?: number; welcome: ReturnType<typeof useWelcomeBotModel> }) {
  const client = useClient();
  const profileSelection = useHostSelector((s) => (bot.poolProfile ?? s.state.bots[bot.botId])?.defaultModelSelection, Object.is);
  // A bot on another machine (a synced Hub bot): that machine's catalog; every change names it (update_bot via remoteBots,
  // change_thread/stop_thread via remoteThreadCommands), then the Hub roster (bot.poolProfile) is read again. Locked with
  // the reason when this host cannot forward it or the machine cannot be reached.
  const machine = bot.card?.machine ?? null;
  const remoteBots = useHostCapability(client, "remoteBots");
  const remoteThreadCommands = useRemoteThreadCommandsFlag();
  const lockedReason = remoteBotModelLock(
    { machine, tab: Boolean(bot.tabThreadId), remoteBots, remoteThreadCommands, catalogError: machineProviders.error },
    (m) => webTForLocale("modelChip.remoteLocked", { machine: m.name || m.nodeId }),
  );
  const remote = machine !== null && lockedReason === null ? machine : null;
  const botModel = useBotModelChange(bot.tabThreadId ? null : bot.botId, bot.threadId, bot.card?.engine.modelSelection ?? profileSelection, remote,
    () => poolMainReaderFor(client).refresh());
  // A chat tab (#4246) has its own model: change_thread on the tab, never the bot's default (update_bot).
  const tabModel = useThreadModelChange(bot.tabThreadId ?? null, bot.card?.engine.modelSelection ?? profileSelection, remote ?? undefined);
  const { change, error, selection, applying } = bot.tabThreadId ? tabModel : botModel;
  const locked = lockedReason !== null;
  const applySelection = welcome.kind === "needs-choice" || welcome.kind === "preference" || (welcome.kind === "error" && welcome.canChoose)
    ? (next: Selection) => { void welcome.choose(next); }
    : (next: Selection) => { welcome.release(); change?.(next); };
  const handleSwitchNow = change === null || locked || welcome.kind === "loading" || welcome.kind === "saving" || (welcome.kind === "error" && !welcome.canChoose) ? null : (next: Selection) => {
    if (bot.threadId && running) {
      void client.command({ type: "stop_thread", threadId: bot.threadId, ...(remote ? { machine: remote } : {}) }).finally(() => applySelection(next));
      return;
    }
    applySelection(next);
  };
  return (<>
    <ModelChip
      selection={welcome.kind === "needs-choice" || welcome.kind === "loading" || welcome.kind === "error" ? null : welcome.selected ?? selection ?? DEFAULT_SELECTION}
      onChange={locked || welcome.kind === "loading" || welcome.kind === "saving" || (welcome.kind === "error" && !welcome.canChoose) ? null : applySelection}
      onSwitchNow={handleSwitchNow}
      label={bot.name}
      error={welcome.error ?? error}
      applying={applying || welcome.kind === "saving"}
      switchingStopsTurn={running}
      scopeKey={bot.threadId ?? bot.botId}
      locked={null}
      {...(machine ? { machine, entriesOverride: machineProviders.entries, lockedReason } : {})}
      {...(openRequestNonce !== undefined ? { openRequestNonce } : {})}
    />
    {welcome.canRetry ? <ProviderButton onClick={welcome.retry}>{webTForLocale("status.action.retry")}</ProviderButton> : null}
  </>);
}

const BOT_NO_STREAMING: Readonly<Record<string, string>> = {};
const BOT_NO_RUNNING: Readonly<Record<string, TurnItem>> = {};
const BOT_NOOP_RESTORE = () => {};

/** For the export dialog, which reads it from this chunk: its own copy of the timeline's imports would split them out of the first frame's chunks. */
export { chatExportFile } from "../bot-home/botChatExport.ts";
export { BotChatTabs } from "../bot-home/BotChatTabs.tsx";

export function BotChat({ bot, rightPanelOpen = false, onOpenTask, onOpenWork, onOpenComputerUseSettings, onShowTurnDiff, onOpenBotSettings, onOpenProviderSettings }: { bot: BotRowData; rightPanelOpen?: boolean; onOpenTask: (id: string) => void; onOpenWork?: () => void; onOpenComputerUseSettings?: () => void; onShowTurnDiff?: () => void; onOpenBotSettings?: () => void; onOpenProviderSettings?: (instanceId: string) => void }) {
  const client = useClient();
  const providerEntries = useProviderEntries();
  const welcome = useWelcomeBotModel(client, bot.botId, bot.role === "main" && !bot.card?.machine);
  // Another thread's card or send never re-renders this chat (Bot-Perf-UX-2): only this bot's sends are selected, and the
  // cards map only when a card this bot's derivations read changes (botChatCards.ts, below).
  const snap = useHostSelector((s) => ({
    connection: s.connection,
    everConnected: s.everConnected,
    disconnectCount: s.disconnectCount,
    intentionallyClosed: s.intentionallyClosed,
    demo: s.demo,
  }));
  const botOutbox = useHostSelector(
    (s) => s.outbox.filter((e) => outboxBelongsToBot(e.target, bot)),
    shallowEqual,
  );
  const botAgentThreadKey = bot.card ? threadKey(bot.card.id, bot.card.machine) : bot.threadId;
  // The view of a bot thread on another machine lives under its machine-scoped key (the store keys remote threads so);
  // commands keep the raw id and name the machine.
  const chatKey = bot.threadId && bot.card?.machine ? threadKey(bot.threadId, bot.card.machine) : bot.threadId;
  const agents = useAgents(client, botAgentThreadKey);
  const agentIds = new Set<string>();
  for (const agent of agents.entries) {
    if (agent.childThreadId) agentIds.add(agent.childThreadId);
    if (agent.viewThreadId) agentIds.add(agent.viewThreadId);
  }
  const cards = useHostSelector((s) => s.state.cards, botChatCardsEqual(bot.card?.id ?? bot.threadId, agentIds));
  const activeWork = useBotActiveWork(botAgentThreadKey);
  // As the Active Work pill: a worker another machine launched never counts for this bot's same-id thread.
  const localNodeId = useLocalNodeId();
  const [stoppingBackgroundWork, setStoppingBackgroundWork] = useState(false);
  const thread = useThread(chatKey);
  const view = useThreadView(chatKey);
  // Bot entry: the composer below renders on this chat's first commit (the person can type at once); the timeline, whose
  // rows scale with the loaded history, renders in the deferred render right after, so a bot click paints immediately.
  const timelineMounted = useDeferredMount();
  const inputRef = useRef<V1ComposerEditorHandle | null>(null);
  // W3-Chat S2g: message Reply (a quote on the composer) and Copy, table copy, the unread jump pill and the document viewer.
  const polish = useBotChatPolish({ threadId: chatKey, lines: view?.lines, resultSeed: view?.botResultSeed, caughtUp: view?.caughtUp === true, onReply: (answer) => { if (editing !== null || dock.active === "question") { toastManager.add({ type: "warning", title: webTForLocale(editing !== null ? "threadView.quoteFinishEdit" : "threadView.answerQuestionFirst", undefined, locale) }); return; } composer.setQuotedMessage(quoteMessage({ markdown: answer.text, messageId: answer.key, authorKind: "bot", authorLabel: bot.name, authorBotId: bot.botId })); inputRef.current?.focusAtEnd(); } });
  const botCardSeq = bot.card?.appliedSeq ?? null;
  const botCardMachine = bot.card?.machine ?? null;
  const markBotRead = useStableCallback(() => {
    const id = bot.threadId;
    if (!id) return;
    const card = client.getSnapshot().state.cards[id];
    if (!card || card.machine) return;
    if (isThreadManuallyUnread(id)) return;
    clearThreadManualUnread(id);
    void client.command({ type: "mark_read", threadId: id, seq: card.appliedSeq, ...(client.readAttended() && !readByPerson(client, id) ? { attended: false } : {}) }).catch(() => undefined);
  });
  useAttendedRead(chatKey);
  // ratchet-allow react-effect-hooks -- Mark the visible bot chat read on open, card arrival, focus return, and leave so host unread state stays synced.
  useEffect(() => {
    const id = bot.threadId;
    if (!id || botCardSeq === null || botCardMachine !== null) return;
    if (typeof document === "undefined" || (document.visibilityState === "visible" && document.hasFocus())) {
      markBotRead();
    }
    const onFocus = () => {
      if (document.visibilityState === "visible" && document.hasFocus()) markBotRead();
    };
    window.addEventListener("focus", onFocus);
    document.addEventListener("visibilitychange", onFocus);
    return () => {
      window.removeEventListener("focus", onFocus);
      document.removeEventListener("visibilitychange", onFocus);
      if (!isThreadManuallyUnread(id)) markBotRead();
    };
  }, [bot.threadId, botCardSeq, botCardMachine, markBotRead]);
  const [editing, setEditing] = useState<string | null>(null);
  const [editingDraft, setEditingDraft] = useState("");
  const [queueOpen, setQueueOpen] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [modePending, setModePending] = useState<{ threadId: string; mode: RuntimeModeKnown } | null>(null);
  // ratchet-allow react-effect-hooks -- Clear the optimistic mode after the host acknowledges it or the bot changes.
  useEffect(() => {
    if (modePending && (modePending.threadId !== bot.threadId || modePending.mode === bot.card?.engine.runtimeMode)) setModePending(null);
  }, [modePending, bot.threadId, bot.card?.engine.runtimeMode]);
  const [modelPickerNonce, setModelPickerNonce] = useState(0);
  const rowsFilter = useBotChatRowsFilter(bot.botId, bot.card?.machine?.nodeId ?? null, bot.threadId ?? "", view?.lines);
  const canAddressBots = chatAddressesBots(bot);
  const [confirmModel, setConfirmModel] = useState<{ alternateModifier?: boolean; draftSignature: string; sendAfter: boolean } | null>(null);
  useEffect(() => subscribeModelPickerToggle(() => { if (document.activeElement?.closest("[data-split-thread-pane]")) return false; setModelPickerNonce((n) => n + 1); return true; }), []);
  const timelinePrompts = (() => {
    if (!view) return [];
    const out: string[] = [];
    for (const line of view.lines) {
      if (line.type === "item.completed" && isKnownTurnItem(line.item) && line.item.type === "user_message" && line.item.text.trim().length > 0) {
        out.push(collapseV1CapabilityContextForDraft(line.item.text.trim()));
      }
    }
    return out;
  })();
  // A chat tab (#4246) keeps its own draft; the session thread keeps the bot's draft key from before tabs.
  const botDraftKey = poolDraftKey(bot) ?? threadKey(bot.tabThreadId ? `bot:${bot.botId}:${bot.tabThreadId}` : `bot:${bot.botId}`, bot.card?.machine);
  const uploads = useComposerAttachmentUploads({ threadId: bot.threadId, machine: bot.card?.machine ?? null, draftKey: botDraftKey, anyThread: canAddressBots });
  const composer = useV1ThreadComposerState({
    botTargets: canAddressBots,
    threadId: bot.threadId,
    draftKey: botDraftKey, chatKey,
    timelinePrompts,
    editorRef: inputRef,
    suspended: editing !== null,
    onPasteUpload: (chip) => {
      uploads.addPastedText?.({
        pasteChipId: chip.id,
        fileName: chip.fileName,
        text: chip.text,
      });
    },
    onReleasePasteUpload: uploads.removeByPasteChipId,
    pasteUploadsAvailable: uploads.available,
    pasteUploadChipIds: uploads.items.flatMap((item) => (item.pasteChipId ? [item.pasteChipId] : [])),
    pasteUploadsHeld: uploads.sendInFlight === true,
  });
  const draft = composer.draft;
  const setDraft = composer.setDraft;
  const draftSignature = () => JSON.stringify([inputRef.current?.getValue() ?? draft, uploads.attachments.map((a) => a.id), composer.contextRecords, composer.largePastes, composer.botTarget]);
  const latestDraftSignature = useStableCallback(draftSignature);
  // Needs-you dock (docs/structure/70): the bot's asks are answered in the composer's top drawer, not in the transcript.
  const dock = useComposerDock({
    threadId: bot.threadId,
    ...(bot.card?.machine ? { machine: bot.card.machine } : {}),
    // Kept answers belong to this bot's thread on its machine (its answers still route as before).
    draftScope: bot.poolProfile ? botDraftKey : bot.threadId && bot.card?.machine ? `${bot.card.machine.nodeId}:${bot.threadId}` : bot.threadId,
    openRequests: thread.openRequests,
    requestItems: thread.requestItems,
    hasOlder: thread.hasOlder,
    draft, messageDraftKey: composer.draftKey,
    setDraft,
    suspended: editing !== null,
    pendingList: true,
    botName: bot.name,
    ...(onOpenComputerUseSettings ? { onOpenComputerUseSettings } : {}),
  });
  const locale = useWebLocale();
  const computerUseState = useHostSelector((s) => s.computerUseState ?? INITIAL_COMPUTER_USE_STATE, Object.is);
  const botCursorThreadKey = bot.threadId ? threadKey(bot.threadId, bot.card?.machine) : null;
  const desktopCursor = useDesktopAgentCursor(client, botCursorThreadKey);
  const openHandoffRequestId = thread.openRequests.find((r) => r.kind === "handoff")?.requestId ?? null;
  const handleReturnToBot = async () => {
    await executeReturnToBotAction({
      cardId: bot.threadId,
      cursorThreadKey: botCursorThreadKey,
      resumeComputerUsePause: dock.resumeComputerUsePause,
      openHandoffRequestId,
      emergencyStopped: computerUseState.emergencyStopped,
      resolveHandoff: (threadId, requestId) =>
        client.command({ type: "resolve_request", threadId, requestId, outcome: "accept", ...(bot.card?.machine ? { machine: bot.card.machine } : {}) }),
      resumeComputerUse: () => sendComputerUseControl(client, "resume", bot.card?.machine),
      clearThreadAgentCursor: (key) => client.clearThreadAgentCursor(key),
      setError,
      translate: (key) => webTForLocale(key, undefined, locale),
    });
  };
  const showCuaStrip = hasActiveComputerUseStrip({
    emergencyStopped: computerUseState.emergencyStopped,
    cursorPhase: desktopCursor?.phase ?? null,
    cursorTargetId: desktopCursor?.targetId ?? null,
    cursorNeedsYou: desktopCursor?.needsYou === true,
    dockState: dock.cuaState,
  });
  const profileSelection = useHostSelector((s) => (bot.poolProfile ?? s.state.bots[bot.botId])?.defaultModelSelection, Object.is);
  const explicitModelSelection = bot.card?.engine.modelSelection ?? profileSelection ?? null;
  const modelSelection = explicitModelSelection ?? DEFAULT_SELECTION;
  const engineProvider = providerEntries?.find((p) => p.instanceId === modelSelection.instanceId) ?? null;
  const machineProviders = useMachineProviders(bot.card?.machine);
  const contextProvider = bot.card?.machine ? machineProviders.entries?.find((p) => p.instanceId === modelSelection.instanceId) ?? null : engineProvider;
  const contextFallbackMaxTokens = resolveContextWindowFallbackMaxTokens(modelSelection, providerEntries);
  const contextModelName = resolveContextWindowModelDisplayName(modelSelection, providerEntries);
  const activeProvider = providerEntries?.find((p) => p.instanceId === modelSelection.instanceId);
  const activeProviderDriver = activeProvider?.driver ?? null;
  const providerCwd = effectiveThreadCwd(bot.card);
  const workspaceCommands = useV1ProviderCommands(
    activeProvider,
    bot.card?.machine ? null : providerCwd,
  );
  const fenced = bot.card?.fenced !== undefined && bot.card?.fenced !== null;
  const compactDisabledReason = !hasCompactableConversation(view, bot.card ?? null) ? webTForLocale(bot.card && bot.card.hasDeliveredConversation === undefined ? "context.historyUnknown" : "context.startBotFirst", undefined, locale)
    : snap.connection !== "open" ? webTForLocale("context.offline", undefined, locale)
    : modelChangePending(bot.threadId ?? `bot:${bot.botId}`) ? webTForLocale("context.waitModel", undefined, locale)
    : editing !== null ? webTForLocale("context.finishEditing", undefined, locale)
    : dock.active !== null ? webTForLocale("context.answerRequest", undefined, locale)
    : fenced ? webTForLocale("context.cannotAccept", undefined, locale)
    : null;
  const compaction = useManualCompaction({ threadId: bot.threadId, machine: bot.card?.machine, target: botSendTarget(bot), canSend: () => botCanSend(client, bot), provider: engineProvider, disabledReason: compactDisabledReason });
  const handleClearBotSession = async () => {
    if (!bot.threadId || fenced || !botCanSend(client, bot)) return;
    const res = await client.command({
      type: "clear_session",
      threadId: bot.threadId,
      reason: "bot_session_reset",
      ...(bot.card?.machine ? { machine: bot.card.machine } : {}),
    });
    if (res.ok) setError(null);
    else setError(res.error?.message ?? webTForLocale("thread.clearSessionFailed", undefined, locale));
  };
  const addressed = otherBotTarget(composer.botTarget, bot.botId);
  // While Enter answers this bot's question or edits its queue, the draft's recipient is not what it acts on.
  const shownTarget = editing === null && dock.active !== "question" ? addressed : null;
  const triggers = useV1ComposerTriggers({
    cwd: providerCwd,
    ...pullRequestSearchContext(bot.card, null),
    threadId: bot.threadId,
    providers: providerEntries,
    providerDriver: activeProviderDriver,
    providerSlashCommands: workspaceCommands.commands,
    providerSkills: workspaceCommands.skills,
    compactSlashCommandAvailable: Boolean(compaction.onCompact && !compaction.compactDisabled && !thread.openRequests.some((request) => request.kind !== "usage_limit") && uploads.items.length === 0 && composer.contextRecords.length === 0 && addressed === null && /^\/\S*$/.test(draft)),
    sideChatAvailable: false,
    canFork: false,
    canClear: Boolean(bot.threadId && !fenced && addressed === null),
    ...(canAddressBots ? { onAddressBot: composer.setBotTarget } : {}),
    suspended: editing !== null || dock.active === "question" || dock.inputDisabled,
    editorRef: inputRef,
    onOpenModelPicker: () => setModelPickerNonce((n) => n + 1),
    onClearSession: () => { void handleClearBotSession(); },
    ...(onOpenComputerUseSettings ? { onOpenComputerUseSettings } : {}),
  });
  useStashMenuYieldsTo(triggers.open, composer.setStashMenuOpen);
  // Lane C C5-3: the host stopped writing this bot's thread; nothing can be sent until its log is written again.
  // P0 "A running thread looks finished": the card's run counts while the loaded log has not caught up (cardActiveRun),
  // as in the bot's timeline, so Stop shows whenever the timeline says Working.
  const cardRun = fenced ? null : cardActiveRun(bot.card, view?.lines ?? []);
  const activeRunId = thread.activeRunId ?? cardRun?.runId ?? null;
  const running = !fenced && (thread.activeRunId !== null || cardRun !== null);
  const effectiveBotCards = bot.card && botAgentThreadKey && !cards[botAgentThreadKey]
    ? { ...cards, [botAgentThreadKey]: bot.card }
    : cards;
  const botCanSteer = providerSupportsActiveSteering(contextProvider);
  const botProviderDriver = contextProvider?.driver ?? bot.card?.engineRef?.driver ?? null;
  const stopState = usePersistentComposerStop({
    threadKey: botAgentThreadKey, rawThreadId: bot.card?.id ?? bot.threadId, activeRunId, running, fenced,
    providerDriver: botProviderDriver, providerEntry: contextProvider,
    onStop: () => (bot.threadId ? runCommand({ type: "stop_thread", threadId: bot.threadId, ...(activeRunId ? { expectedRunId: activeRunId } : {}), ...(bot.card?.machine ? { machine: bot.card.machine } : {}) }) : Promise.resolve({ ok: false })),
  });
  const handleStopBackgroundWork = async () => {
    if (!bot.card || stoppingBackgroundWork || running || fenced) return;
    const parentCard = bot.card;
    setStoppingBackgroundWork(true);
    await (async () => stopParentBackgroundWork({
        parentCard,
        cards: effectiveBotCards,
        localNodeId,
        run: runCommand as Parameters<typeof stopParentBackgroundWork>[0]["run"],
      }))().finally(() => setStoppingBackgroundWork(false));
  };
  const [goalControlPending, setGoalControlPending] = useState(false);
  const handleGoalControl = async (
    action: import("@goat2/contracts-rs").GoalControlAction,
    failureMessage: string,
  ) => {
    if (!bot.card || !bot.threadId || goalControlPending) return;
    const card = bot.card;
    const threadId = bot.threadId;
    setGoalControlPending(true);
    await (async () => {
      const r = await runCommand(buildGoalControlCommand({ threadId, action, machine: card.machine }));
      if (!r.ok) {
        setError(r.error?.message || failureMessage);
      } else {
        setError(null);
      }
    })().finally(() => setGoalControlPending(false));
  };
  const stopEditing = () => { setEditing(null); setEditingDraft(""); };
  // An open question owns the composer's text: the draft it set aside keeps its own recipient.
  const answering = dock.active === "question";
  const replaceDraft = (text: string, target: typeof composer.botTarget) => { if (!answering) composer.setBotTarget(target); dock.onInput(text); };
  const copyOutboxToComposer = useStableCallback((entry: OutboxEntry) => {
    const collapsed = collapseV1CapabilityContextForDraft(entry.text), target = outboxBotTarget(entry);
    if (target && (answering || !canAddressBots)) return setError(answering ? webTForLocale("context.answerRequest", undefined, locale) : webTForLocale("composer.botTarget.finishFirst", { name: target.name }, locale));
    stopEditing();
    replaceDraft(collapsed, target);
    composer.setQuotedMessage(entry.quotedMessage ?? null);
    requestAnimationFrame(() => {
      inputRef.current?.focusAtEnd();
    });
  });
  const { queued, outbox, hasActiveOutbox, pending, deliveredResultAt } = useBotPendingTimeline({
    chatKey,
    hasThread: Boolean(bot.threadId),
    thread,
    view,
    botOutbox,
    running,
    fenced,
    connection: snap.connection,
    client,
    onRetry: (id) => { if (welcome.isBlocked() || modelChangePending(bot.threadId ?? `bot:${bot.botId}`)) { if (welcome.kind === "preference") setConfirmModel({ draftSignature: latestDraftSignature(), sendAfter: false }); else setModelPickerNonce((n) => n + 1); return; } if (botCanSend(client, bot)) client.resend(id); },
    copyOutboxToComposer,
  });
  const ownOutbox = outbox.filter((entry) => outboxBotTarget(entry) === null); // another bot's refusal is not this one's model's
  const providerUsage = useProviderUsage(explicitModelSelection, bot.card?.machine ?? null);
  const contextUsage = view?.usage?.usage ?? bot.card?.contextUsage ?? null;
  const usageLimit = usageLimitRecovery(thread.openRequests, view?.lines ?? []);
  const remoteCommands = useRemoteThreadCommands();
  const navigate = useNavigate();
  const diskFull = useHostDiskCritical(client);
  const statusBanners = deriveStatusBanners({
    connection: snap.connection,
    everConnected: snap.everConnected,
    disconnectCount: snap.disconnectCount,
    intentionallyClosed: snap.intentionallyClosed,
    demo: snap.demo,
    fenced,
    fencedReason: bot.card?.fenced?.reason ?? null,
    diskFull,
    providerUsage,
    lines: view?.lines,
    usageLimitRecovery: usageLimit !== null,
    cardStatus: bot.card?.status ?? null,
    locale,
  });
  const followUpBehavior = useFollowUpBehavior();
  // S5c-C2: the model/offline dock above the composer and the reply captions (bot-home/BotModelDock.tsx).
  const modelDock = useBotModelDock({ bot, lines: view?.lines, outbox: ownOutbox, locale, mode: followUpModeOf(bot.card, { followUpBehavior, running, canPromoteToSteer: botCanSteer }), onOpenModelPicker: () => setModelPickerNonce((n) => n + 1), onOpenBotSettings, onOpenProviderSettings });
  const remoteThreadContextSupported = useRemoteThreadContextSupported(client);
  const runCommand = async (body: Parameters<typeof client.command>[0]) => {
    setError(null);
    const r = await client.command(body);
    if (!r.ok) setError(r.error?.message ?? webT("app.hostRefused"));
    return r;
  };
  const editCas = useQueueCasControl({ run: runCommand, threadId: bot.threadId, machine: bot.card?.machine, cardQueueRevision: bot.card?.queueRevision });
  const send = async (options?: { readonly alternateModifier?: boolean; readonly confirmedPreference?: boolean }) => {
    if (fenced || !botCanSend(client, bot)) return;
    if (editing && bot.threadId) {
      const rawText = trimComposerMessage(inputRef.current?.getValue() ?? editingDraft);
      if (!rawText) return;
      const text = expandV1CapabilityChipsForSend(rawText);
      const r = await editCas.runWithCas({ type: "edit_queued" as const, threadId: bot.threadId, ...(bot.card?.machine ? { machine: bot.card.machine } : {}), inputId: editing, text });
      if (r.ok) { setEditing(null); setEditingDraft(""); }
      else if (isQueueRevisionMismatch(r.error)) { setError(webTForLocale("composer.queued.revisionConflict", undefined, locale)); }
      return;
    }
    if (welcome.isBlocked() && dock.active !== "question") {
      if (welcome.kind === "preference" && !options?.confirmedPreference) setConfirmModel({ ...(options?.alternateModifier ? { alternateModifier: true } : {}), draftSignature: draftSignature(), sendAfter: true });
      else setModelPickerNonce((n) => n + 1);
      return;
    }
    // B2: while the dock checks the model or the bot's machine is offline, the draft stays in the box (never queued).
    if (modelDock.holdsDraft || dock.loading) return;
    const snapshot = composer.snapshotForSend();
    const unsupportedRemote = remoteThreadContextUnsupportedError(
      snapshot.contextRecords,
      remoteThreadContextSupported,
      locale,
    );
    if (unsupportedRemote) {
      setError(unsupportedRemote);
      return;
    }
    // A question in the dock: Enter answers it (Next question / Submit).
    if (dock.active === "question") { await dock.beforeSend(snapshot.text); return; }
    const target = otherBotTarget(snapshot.botTarget, bot.botId);
    if (target && isSessionCommand(snapshot.text)) return setError(webTForLocale("composer.botTarget.commandRefused", { name: target.name }, locale));
    const sentRecords = target ? [...snapshot.contextRecords, botTargetRecord(target)] : snapshot.contextRecords;
    if (bot.threadId && !fenced && uploads.items.length === 0 && composer.largePastes.length === 0 && isStandaloneClearCommand(snapshot.text)) {
      composer.clearAfterSend(snapshot.text);
      void handleClearBotSession();
      return;
    }
    if (uploads.pending || uploads.hasFailed) return;
    const sentAttachments = uploads.attachments;
    const uploadedPasteChipIds = uploads.readyPasteChipIdsFor?.(sentAttachments);
    const expanded = trimComposerMessage(composer.buildSubmitPayload(snapshot.text, uploadedPasteChipIds));
    if (isPlainCompactCommand(expanded, sentAttachments, sentRecords, activeProviderDriver) && !hasCompactableConversation(view, bot.card ?? null)) {
      setError(webTForLocale(bot.card && bot.card.hasDeliveredConversation === undefined ? "context.historyUnknown" : "context.startBotFirst", undefined, locale));
      return;
    }
    const outgoingText = appendSnapShotContextToMessage(expanded, uploads.items);
    const inlineRefusal = pastedTextInlineSendRefusal(snapshot.quotedMessage ? fallbackText(snapshot.quotedMessage, outgoingText) : outgoingText, snapshot.largePastes, uploadedPasteChipIds, locale); if (inlineRefusal) { setError(inlineRefusal); return; }
    // While a model change is pending the message stays in the composer (sending would race the change); an open
    // approval is declined only when the message really goes out.
    if ((!outgoingText && sentAttachments.length === 0) || modelChangePending(bot.threadId ?? `bot:${bot.botId}`)) return;
    // #5628: one send from this draft at a time, also across a remount (another chat opened and this one again). Its
    // message names the staged uploads, held until it has gone out or been refused; a second Enter meanwhile does nothing.
    const endSend = uploads.beginSend?.();
    if (endSend === null) return;
    await (async () => {
      // Writing to another bot answers nothing here: this bot's open approval stays open.
      if ((target === null && !(await dock.beforeSend(outgoingText))) || !botCanSend(client, bot)) return;
      if (welcome.isBlocked() || modelChangePending(bot.threadId ?? `bot:${bot.botId}`)) return;
      setError(null);
      client.sendMessage(
        botSendTarget(bot),
        outgoingText,
        // This bot's running turn says nothing about the other bot's: a routed message waits its turn there.
        target ? "followup" : followUpModeOf(bot.card, {
          followUpBehavior,
          running,
          alternateModifier: options?.alternateModifier,
          canPromoteToSteer: botCanSteer,
        }),
        sentAttachments.length > 0 ? sentAttachments : undefined,
        sentRecords.length > 0 ? sentRecords : undefined,
        undefined,
        snapshot.quotedMessage ?? undefined,
      );
      signalFace("send");
      polish.afterSend();
      // Text typed while the approval was being declined stays.
      if (expanded) composer.recordSent(expanded, undefined, target === null);
      composer.clearAfterSend(snapshot.text, snapshot.largePastes, snapshot.quotedMessage);
      if (sentAttachments.length > 0 || snapshot.largePastes.length > 0) uploads.clearSent(sentAttachments.map((a) => a.id), snapshot.largePastes.map((p) => p.id));
    })().finally(() => endSend?.());
  };
  // A live-html visual's follow-up button (goat-viz followUp) sends its prompt to the bot, as the mobile bot chat does
  // (GoatBotScreen.tsx onVisualFollowUp). While the bot cannot take a plain message (no model chosen, a model change
  // pending, the dock holding drafts, a question or approval open in the dock, a queued message being edited) the
  // prompt joins the composer after any text already there, so neither it nor the person's draft is lost.
  const sendVisualFollowUp = ({ prompt }: { readonly prompt: string }) => {
    const text = prompt.trim();
    if (!text || fenced || !botCanSend(client, bot)) return;
    // A prompt for this bot never joins a draft addressed to another one.
    const joinsDraft = welcome.isBlocked() || modelDock.holdsDraft || dock.active !== null || editing !== null || modelChangePending(bot.threadId ?? `bot:${bot.botId}`);
    if (joinsDraft && editing === null && addressed !== null) { setError(webTForLocale("composer.botTarget.finishFirst", { name: addressed.name }, locale)); return; }
    if (joinsDraft) {
      const draft = (inputRef.current?.getValue() ?? "").trimEnd();
      if (editing !== null) setEditingDraft(draft ? `${draft}\n${text}` : text);
      else dock.onInput(draft ? `${draft}\n${text}` : text);
      requestAnimationFrame(() => inputRef.current?.focusAtEnd());
      return;
    }
    setError(null);
    client.sendMessage(
      botSendTarget(bot),
      text,
      followUpModeOf(bot.card, { followUpBehavior, running, canPromoteToSteer: botCanSteer }),
    );
  };

  // Fallback Paper transcript only when the bot has no thread/view yet (e.g. cold offline before first bot thread).
  const fallbackTranscript = () => {
    const items: ReactNode[] = [];
    for (const e of thread.entries) {
      if (e.kind === "user" && e.source === "system") continue;
      else if (e.kind === "user") items.push(<UserBubble key={e.key} text={e.text} />);
      // The thread and its folder let a file link open in the bot thread's panel, as the timeline's do.
      else if (e.kind === "bot" && !isBotWorkingNote(e) && !(e.streaming ? couldBeSuppressedBotAssistantReplyPrefix(e.text) : isSuppressedBotAssistantReply(e.text))) items.push(<P.BotMessage key={e.key} text={<V1BotMarkdown text={sanitizeBotAssistantText(e.text, e.streaming)} streaming={e.streaming} streamingId={e.key.replace(/^stream-/, "")} threadId={chatKey} cwd={effectiveThreadCwd(bot.card)} />} />);
      // Worker threads (child entries) are tasks: the right panel lists them, the chat never shows task cards (D3/D4).
      else if (e.kind === "ask") {
        items.push(<P.AskedLine key={e.key} text={webTForLocale("botChat.askedPrefix", { summary: e.summary }, locale)} state={"· " + (e.answer ? localizeAskAnswer(e.answer, locale) : webTForLocale("botChat.waitingState", undefined, locale))} />);
      }
    }
    for (const o of outbox) {
      const status =
        o.status === "unconfirmed"
          ? webTForLocale("outbox.unconfirmed", undefined, locale)
          : o.status === "failed"
            ? o.error
              ? `${webTForLocale("outbox.failedPrefix", undefined, locale)} · ${o.error}`
              : webTForLocale("outbox.failedPrefix", undefined, locale)
            : snap.connection === "open"
              ? webTForLocale("outbox.sending", undefined, locale)
              : webTForLocale("outbox.waitingForHost", undefined, locale);
      const label = o.text || (o.attachments?.map((a) => a.name).join(", ") ?? "");
      items.push(
        <P.SentMessage key={o.clientRequestId} text={label} status={status}
          face={o.status === "unconfirmed" || o.status === "failed" ? null : <Face bot={bot} size={12} live reading />}
          actions={o.status === "unconfirmed" || o.status === "failed" ? <>
            {o.retryable === false ? null : (
              <TextButton label={webTForLocale("outbox.retry", undefined, locale)} onClick={() => { if (welcome.isBlocked() || modelChangePending(bot.threadId ?? `bot:${bot.botId}`)) { if (welcome.kind === "preference") setConfirmModel({ draftSignature: latestDraftSignature(), sendAfter: false }); else setModelPickerNonce((n) => n + 1); return; } if (botCanSend(client, bot)) client.resend(o.clientRequestId); }} />
            )}
            <TextButton label={webTForLocale("outbox.copyToComposer", undefined, locale)} onClick={() => copyOutboxToComposer(o)} />
            <TextButton label={webTForLocale("outbox.delete", undefined, locale)} onClick={() => client.discard(o.clientRequestId)} />
          </> : null} />,
      );
    }
    return <P.Transcript root={{ "data-transcript": "" }}>{items}</P.Transcript>;
  };

  // Worker threads are listed in the right panel (Tasks), not in the chat (owner 2026-11-30).
  // Cmd+F / Ctrl+F: find in the bot conversation, like a thread (owner 2026-12-10).
  useThreadFindShortcut(chatKey ?? null, botChatOwnsFind);
  const startingTurn = !fenced && (thread.starting.length > 0 || hasActiveOutbox);
  // Active Work pill: the bot's running workers, unless the composer's background-work banner (same inputs as
  // V1ThreadComposerBannerStack below) already lists them while the bot is idle: a running worker is a subagent task
  // there, and subagents hold the idle turn, so "holds" is exactly "the banner shows that work".
  const composerShowsBackgroundWork =
    activeWork.length > 0 && bot.card && botAgentThreadKey && view
      ? pendingBackgroundWorkHoldsTurn({ parentThreadId: botAgentThreadKey, cards: effectiveBotCards, parentCard: bot.card, agents: agents.entries, runningItems: fenced ? BOT_NO_RUNNING : view.running, isParentRunning: running, fenced, localNodeId })
      : false;
  const historyBridge = useBotHistoryBridge({ client, chatKey, view, hasOlder: thread.hasOlder, connected: snap.connection === "open", hasLocalActivity: outbox.length > 0 || pending.length > 0 || startingTurn || thread.openRequests.length > 0 || Object.keys(fenced ? BOT_NO_STREAMING : view?.streaming ?? BOT_NO_STREAMING).length > 0 });
  const showEmptyState = isBotChatEmpty({
    hasThread: chatKey !== null,
    caughtUp: view?.caughtUp === true,
    loadingOlder: view?.pageReqId !== null && view?.pageReqId !== undefined,
    hasOlder: thread.hasOlder,
    subscriptionError: view?.subscriptionError ?? null,
    hasVisibleActivity: hasVisibleBotChatActivity(view?.lines, fenced ? BOT_NO_STREAMING : view?.streaming, fenced ? BOT_NO_RUNNING : view?.running),
    running,
    starting: startingTurn,
    outboxCount: outbox.length,
    pendingCount: pending.length,
    openRequestCount: thread.openRequests.length,
    connected: snap.connection === "open",
    everConnected: Boolean(snap.everConnected),
    threadEntryCount: thread.entries.length,
  });
  const proactiveUnreadBriefings = useHostSelector((s) => s.state.proactiveStatus?.unreadBriefings ?? 0, Object.is);
  const hasUnreadProactiveBriefing = bot.role === "main" && !bot.card?.machine && proactiveUnreadBriefings > 0;
  const emptyStateNode = showEmptyState ? (
    <BotEmptyState
      bot={bot}
      disabled={Boolean(fenced || dock.inputDisabled)}
      hideStarters={hasUnreadProactiveBriefing}
      onPickPrompt={(prompt) => {
        if (fenced || dock.inputDisabled) return;
        stopEditing();
        const current = inputRef.current?.getValue() ?? draft;
        const next = seedEmptyDraft(current, prompt);
        if (next !== current) replaceDraft(next, null);
        requestAnimationFrame(() => {
          inputRef.current?.focusAtEnd();
        });
      }}
    />
  ) : null;
  const transcript =
    chatKey && !timelineMounted ? (
      <BotTranscriptSkeleton />
    ) : chatKey && view ? (
      // Scoped strictly to the transcript lane: Paper bot-home shell (header, sidebar, composer) stays outside [data-v1].
      <><BotChatReadError threadId={chatKey} error={view.subscriptionError} /><BotChatTranscriptLayer polish={polish} emptyState={emptyStateNode}>
      <V1Boundary
        data-bot-timeline={chatKey}
        data-transcript=""
        style={{ display: "flex", flex: 1, flexDirection: "column", minHeight: 0, minWidth: 0, position: "relative", width: "100%" }}
      >
        <V1ThreadTimeline
          threadId={chatKey}
          variant="bot"
          enableFind
          onShowTurnDiff={onShowTurnDiff}
          replyCaptions={modelDock.captions}
          lines={view.lines}
          botResultSeed={view.botResultSeed}
          streaming={fenced ? BOT_NO_STREAMING : view.streaming}
          streamKinds={view.streamKinds}
          running={fenced ? BOT_NO_RUNNING : view.running}
          stopped={fenced}
          cwd={effectiveThreadCwd(bot.card) ?? undefined}
          onOpenThread={onOpenTask}
          isCompacting={compaction.compacting}
          awaitingUser={hasBlockingOpenRequest(thread.openRequests) ? (dock.active === "approval" ? "approval" : dock.active === "question" ? "input" : null) : null}
          awaitingRequestId={dock.activeRequestId}
          history={{ hasOlder: thread.hasOlder, loading: view.pageReqId !== null, error: view.pageError ?? null, onLoadOlder: historyBridge.loadOlder }}
          pending={pending}
          starting={startingTurn}
          locale={locale}
          rowsFilter={rowsFilter}
          botGroupBreakIds={polish.groupBreakIds}
          onVisualFollowUp={fenced ? undefined : sendVisualFollowUp}
          footer={
            <BotLiveStatusFooter
              bot={bot}
              fenced={fenced}
              awaitingUser={hasBlockingOpenRequest(thread.openRequests) || (dock.active !== null && dock.active !== "question")}
              running={running || startingTurn}
              hasActiveTool={hasActiveBotTool(fenced ? BOT_NO_RUNNING : view.running, startingTurn ? null : deliveredResultAt)}
              hasStreamedAssistantText={hasStreamedBotAssistantText(fenced ? BOT_NO_STREAMING : view.streaming, view.streamKinds)}
              resultDelivered={!startingTurn && deliveredResultAt !== null}
              activeWork={activeWork}
              composerShowsBackgroundWork={composerShowsBackgroundWork && !rightPanelOpen}
              rightPanelOpen={rightPanelOpen}
              onOpenTask={onOpenTask}
              onOpenWork={onOpenWork}
            />
          }
        />
        <BotHistoryPlaceholder view={view} connected={snap.connection === "open"} sending={outbox.length > 0 || pending.length > 0 || startingTurn} />
        {historyBridge.showBareFallback ? <BotBareHistoryFallback loading={historyBridge.bridging} error={view.pageError ?? null} onLoadEarlier={historyBridge.continueFromFallback} /> : null}
      </V1Boundary>
      </BotChatTranscriptLayer></>
    ) : emptyStateNode ?? (
      fallbackTranscript()
    );

  const queueBanner =
    queued.length > 0 && bot.threadId ? (
      <QueuedMessages
        key={bot.threadId}
        queued={queued}
        threadId={bot.threadId}
        machine={bot.card?.machine}
        running={running}
        canPromoteToSteer={bot.card?.canPromoteToSteer}
        queueHeld={bot.card?.queueHeld}
        queueRevision={bot.card?.queueRevision}
        run={runCommand}
        editingInputId={editing}
        onCancelEdit={() => {
          setEditing(null);
          setEditingDraft("");
        }}
        expanded={queueOpen}
        onExpandedChange={setQueueOpen}
        displayText={collapseV1CapabilityContextForDraft}
        edit={(q) => {
          setEditing(q.inputId);
          setEditingDraft(collapseV1CapabilityContextForDraft(q.text));
        }}
      />
    ) : null;

  const activeDraft = editing !== null ? editingDraft : draft;
  const canSend = (editing !== null ? editingDraft.trim() !== "" : (composer.hasContent || uploads.attachments.length > 0) && !uploads.pending && !uploads.hasFailed && !uploads.sendInFlight && !modelDock.holdsDraft) && !fenced;
  const macPlatform = typeof navigator !== "undefined" && /mac|iphone|ipad|ipod/i.test(navigator.platform);
  const sendLabels = followUpSendButtonLabels({
    editing: editing !== null,
    running: running && shownTarget === null,
    card: bot.card,
    followUpBehavior,
    canPromoteToSteer: botCanSteer,
    macPlatform,
    locale,
  });
  const canDropThreadContext = editing === null && dock.active !== "question" && !dock.inputDisabled;
  const handleDropThreadContext = (refs: ReadonlyArray<V1DroppedThreadContextRef>) => insertDroppedThreadContext(client, bot.threadId ? { id: bot.threadId, machine: bot.card?.machine } : null, inputRef, refs);
  // The host's next prompt (#7088) under the thread composer's rules; it follows this bot's run, so never while the draft goes to another bot.
  const promptSuggestion = useComposerPromptSuggestion({
    suggestion: bot.card ? view?.promptSuggestion : null,
    idle: !running && !fenced && editing === null && shownTarget === null && dock.active === null && !dock.inputDisabled,
    needsYou: (bot.card?.openAsks ?? 0) > 0,
    planMode: bot.card?.engine.interactionMode === "plan",
  });
  const [stoppingHeldTurn, setStoppingHeldTurn] = useState(false);
  const heldNativeTurnId =
    bot.card && !bot.card.machine && bot.card.startHold?.reason === "unowned_turn"
      ? (bot.card.startHold.nativeTurnId ?? null)
      : null;
  const handleStopHeldTurn = async (nativeTurnId: string) => {
    if (!bot.card || bot.card.machine || !bot.threadId || stoppingHeldTurn) return;
    const threadId = bot.threadId;
    setStoppingHeldTurn(true);
    await (async () => {
      const r = await runCommand({ type: "stop_held_turn", threadId, nativeTurnId });
      if (!r.ok) {
        setError(r.error?.message || webTForLocale("botChat.stopTurnFailed", undefined, locale));
        return;
      }
      if (r.value?.stopHeldTurnOutcome === "none") {
        setError(webTForLocale("botChat.turnLostThread", undefined, locale));
      }
    })().finally(() => setStoppingHeldTurn(false));
  };
  const [forceStopping, setForceStopping] = useState(false);
  const hostRunStop = deriveHostRunStop({ card: bot.card, activeRunId, running, fenced, providerDriver: botProviderDriver, providerEntry: contextProvider });
  // Local-only: host orchestration_change force_stop operates on local threads; remote bots relay stop_thread.
  const canForceStopBotRun = !fenced && Boolean(bot.threadId && bot.card && !bot.card.machine && hostRunStop?.state === "unresponsive" && hostRunStop.forceStopSupported);
  const handleForceStop = async () => {
    if (!canForceStopBotRun || !bot.threadId || !hostRunStop || forceStopping) return;
    setForceStopping(true);
    await runCommand({ type: "orchestration_change", request: { op: "force_stop", input: { threadId: bot.threadId, runId: hostRunStop.runId, reason: webTForLocale("threadView.forceStop", undefined, locale) } } }).finally(() => setForceStopping(false));
  };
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
      hostRunStop?.state === "unresponsive" && bot.threadId
        ? () => {
            if (!bot.threadId) return;
            void runCommand({ type: "stop_thread", threadId: bot.threadId, expectedRunId: hostRunStop.runId, ...(bot.card?.machine ? { machine: bot.card.machine } : {}) });
          }
        : stopState.requestStop,
  };
  const hasRunningDraft = composer.hasContent || editing !== null || uploads.attachments.length > 0;
  const hasAnyDraftOrAttachment = hasRunningDraft || uploads.items.length > 0 || uploads.pending || uploads.hasFailed;
  const stopRequested = effectiveStopButton.isStopping || activeRunStop !== null;
  const requestStopFromComposer = useStableCallback(effectiveStopButton.requestStop);
  const showStop = Boolean(running && bot.threadId && (!hasRunningDraft || stopRequested));
  const liveAction = useComposerLiveAction({ scopeKey: chatKey ?? `bot:${bot.botId}`, mode: "bot_live", threadId: chatKey ?? undefined, botId: bot.botId, botName: bot.name, contextLabel: bot.name, disabled: dock.inputDisabled || editing !== null || fenced || dock.active !== null, hasAnyDraftOrAttachment, showStop });
  const stopAndSend = <ComposerPrimaryActionButton mode={liveAction.mode} canSend={canSend} sendAriaLabel={sendLabels.ariaLabel} sendTitle={sendLabels.title} onSend={(opts) => void send(opts)} stop={effectiveStopButton} stopDataAttrs={{ "data-bot-stop": "" }} liveMode={liveAction.liveMode} liveAriaLabel={liveAction.liveAriaLabel} liveTitle={liveAction.liveTitle} onLivePrepare={liveAction.onLivePrepare} onLiveAction={liveAction.onLiveAction} />;

  return (
    <P.ChatColumn
      transcript={transcript}
      composer={<div style={{ alignItems: "center", backgroundColor: "var(--goat2-canvas, #FFFFFF)", color: "var(--goat2-ink, #0D0D0D)", containerType: "inline-size", display: "flex", flexDirection: "column", minWidth: 0, width: "100%" }}>
        <StatusBanners items={statusBanners} onReconnect={() => client.reconnectNow()} onOpenStorage={() => void navigate({ to: "/settings/memory-storage", hash: "storage" })} workspace={bot.card?.workspace?.worktreePath ? <WorkspaceRestoreBanner key={bot.card.id} threadId={bot.card.id} worktreePath={bot.card.workspace.worktreePath} runKey={`${thread.activeRunId ?? ""}:${bot.card.status}`} /> : null} />
        {bot.threadId && <PressureHoldBanner threadId={bot.threadId} machine={bot.card?.machine} />}
        {/* W2-Pool Step 3: the Pool's failover notice (only with host_status.poolBrain.failover). */}
        {bot.role === "main" ? <HostPoolFailoverBanner /> : null}
        {bot.role === "main" && !bot.card?.machine ? <ProactiveBriefingCard onOpenThread={onOpenTask} /> : null}
        {modelDock.element}
        <BotStallDock botId={bot.botId} lines={view?.lines} onOpenTask={onOpenTask} />
        {bot.threadId && bot.card ? <WorkspaceRefusal threadId={bot.threadId} machine={bot.card.machine} instanceId={bot.card.engine.modelSelection.instanceId} openRequests={thread.openRequests} /> : null}
        {confirmModel && welcome.kind === "preference" && welcome.selected ? <div role="alert" data-composer-lane="" style={{ display: "flex", alignItems: "center", gap: 8, paddingBlock: 8 }}>
          <span>{webTForLocale("welcome.bot.confirmModel", { model: `${welcome.selected.instanceId} · ${welcome.selected.model}` }, locale)}</span>
          <ProviderButton onClick={() => { const selected = welcome.selected; if (!selected) return; void welcome.choose(selected).then((ok) => { if (ok) { setConfirmModel(null); if (confirmModel.sendAfter && latestDraftSignature() === confirmModel.draftSignature) void send({ ...(confirmModel.alternateModifier ? { alternateModifier: true } : {}), confirmedPreference: true }); } }); }}>{webTForLocale("welcome.bot.useModel", undefined, locale)}</ProviderButton>
          <ProviderButton onClick={() => setConfirmModel(null)}>{webTForLocale("welcome.bot.cancel", undefined, locale)}</ProviderButton>
        </div> : null}
        {dock.error && <div role="alert" data-composer-lane="" style={{ color: "var(--goat2-muted, #5D5D5D)", fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: 12, paddingBottom: 6 }}>{dock.error}</div>}
        {(error || editing) && (
          <div role={error ? "alert" : undefined} data-composer-lane="" style={{ color: "var(--goat2-muted, #5D5D5D)", fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: 12, paddingBottom: 6 }}>
            {error ?? <>{webTForLocale("thread.editingQueued", undefined, locale)} · <span {...(btn(webTForLocale("botChat.cancelEditing", undefined, locale), () => { setEditing(null); setEditingDraft(""); }) as object)} style={{ textDecoration: "underline" }}>{webTForLocale("welcome.bot.cancel", undefined, locale)}</span></>}
          </div>
        )}
        {dock.arrival}
        <V1ThreadComposer
          variant="bot"
          providerUsage={providerUsage}
          onShortcutStop={running && bot.threadId && !effectiveStopButton.isStopping ? requestStopFromComposer : undefined}
          runtimeMode={modePending?.threadId === bot.threadId ? modePending.mode : bot.card?.engine.runtimeMode}
          onRuntimeModeChange={bot.threadId && bot.card && (!bot.card.machine || remoteCommands) ? (mode: RuntimeModeKnown) => {
            const threadId = bot.threadId;
            if (!threadId) return;
            setModePending({ threadId, mode });
            void runCommand({ type: "change_thread", threadId, runtimeMode: mode, ...(bot.card?.machine ? { machine: bot.card.machine } : {}) }).then((result) => {
              if (!result.ok) setModePending((pending) => pending?.threadId === threadId && pending.mode === mode ? null : pending);
            });
          } : null}
          statusStrip={
            showCuaStrip ? (
              <ThreadComputerUseStrip
                emergencyStopped={computerUseState.emergencyStopped}
                emergencyReason={computerUseState.reason}
                stoppedAt={computerUseState.stoppedAt}
                cursorPhase={desktopCursor?.phase ?? null}
                cursorTargetId={desktopCursor?.targetId ?? null}
                cursorNeedsYou={desktopCursor?.needsYou === true}
                dockState={dock.cuaState}
                hasActiveDockDrawer={dock.active !== null}
                botName={bot.name}
                onStopComputerUse={(reason) => sendComputerUseControl(client, "stop", bot.card?.machine, reason)}
                onResumeComputerUse={() => sendComputerUseControl(client, "resume", bot.card?.machine)}
                onReturnToBot={handleReturnToBot}
                {...(dock.resumeComputerUsePause ? { onResumePause: dock.resumeComputerUsePause } : {})}
                {...(onOpenComputerUseSettings ? { onOpenSettings: onOpenComputerUseSettings } : {})}
                locale={locale}
              />
            ) : undefined
          }
          bannerDock={<>
            {bot.card && botAgentThreadKey && view ? (
              <V1ThreadComposerBannerStack
                threadId={botAgentThreadKey}
                card={bot.card}
                cards={effectiveBotCards}
                lines={view.lines}
                runningItems={fenced ? BOT_NO_RUNNING : view.running}
                agents={agents.entries}
                isRunning={running}
                fenced={fenced}
                parentAwaitingUser={hasBlockingOpenRequest(thread.openRequests) || dock.active === "approval"}
                hasBlockingTopDrawer={dock.active !== null}
                composerHasContent={composer.hasContent || editing !== null || uploads.attachments.length > 0}
                runStop={activeRunStop}
                providerDriver={engineProvider?.driver ?? bot.card.engineRef?.driver ?? null}
                activeRunId={activeRunId}
                providers={providerEntries}
                {...(canForceStopBotRun ? { forceStopping, onForceStop: () => void handleForceStop() } : {})}
                {...(heldNativeTurnId !== null
                  ? {
                      stoppingHeldTurn,
                      onStopHeldTurn: () => void handleStopHeldTurn(heldNativeTurnId),
                    }
                  : {})}
                stoppingBackgroundWork={stoppingBackgroundWork}
                currentCheckoutBranch={null}
                restoringBranch={false}
                onOpenThread={onOpenTask}
                onStopBackgroundWork={handleStopBackgroundWork}
                goalControlPending={goalControlPending}
                onGoalControl={handleGoalControl}
                onRestoreBranch={BOT_NOOP_RESTORE}
                usageLimit={usageLimit}
                {...(!bot.card.machine || remoteCommands ? {
                  onChangeModel: () => setModelPickerNonce((n) => n + 1),
                  onRetryUsageLimit: async (runId: string | null) => {
                    const card = bot.card;
                    if (!card) return webTForLocale("worktree.setupRefusal.failed");
                    const body = { type: "retry_thread" as const, threadId: card.id, ...(runId ? { expectedRunId: runId } : {}), ...(card.machine ? { machine: card.machine } : {}) };
                    const result = card.machine ? await commandKeepingUncertainKey(client, body) : await client.command(body);
                    return result.ok ? null : result.error?.message ?? webTForLocale("worktree.setupRefusal.failed");
                  },
                  onDismissUsageLimit: async (requestId: string | null) => {
                    if (!requestId) return null;
                    const card = bot.card;
                    if (!card) return webTForLocale("worktree.setupRefusal.failed");
                    const body = { type: "resolve_request" as const, threadId: card.id, requestId, outcome: "cancel" as const, ...(card.machine ? { machine: card.machine } : {}) };
                    const result = card.machine ? await commandKeepingUncertainKey(client, body) : await client.command(body);
                    return result.ok ? null : result.error?.message ?? webTForLocale("worktree.setupRefusal.failed");
                  },
                } : {})}
                attachedAbove={queueBanner}
                hideBackgroundWorkBanner={rightPanelOpen}
              />
            ) : queueBanner}
            {shownTarget ? <ComposerBotTargetBar target={shownTarget} onClear={() => { composer.setBotTarget(null); inputRef.current?.focusAtEnd(); }} /> : null}
          </>}
          drawer={dock.drawer}
          triggerMenu={<V1ComposerTriggerMenu issueSearchAvailable={triggers.issueSearchAvailable} open={triggers.open} triggerKind={triggers.trigger?.kind ?? null} items={triggers.items} highlightedIndex={triggers.highlightedIndex} isLoading={triggers.isLoading} emptyMessage={triggers.emptyMessage} errorText={triggers.errorText} onRetrySearch={triggers.onRetrySearch} onHighlightIndex={triggers.setHighlightedIndex} onSelect={triggers.selectItem} onDismiss={triggers.dismiss} />}
          stashBadge={!editing && dock.active !== "question" && composer.stashEntries.length > 0 ? <V1ComposerStashBadge count={composer.stashEntries.length} menuOpen={composer.stashMenuOpen} onToggleMenu={() => composer.setStashMenuOpen((open) => !open)} /> : null}
          stashMenu={!editing && dock.active !== "question" && composer.stashMenuOpen ? <V1ComposerStashMenu entries={composer.stashEntries} shortcutLabel={composer.stashShortcutLabel} onRestore={composer.restoreStashEntry} onDelete={composer.deleteStashEntry} onClose={() => composer.setStashMenuOpen(false)} /> : null}
          input={<>{editing === null && dock.active !== "question" ? <ComposerQuote quote={composer.quotedMessage} onRemove={() => { composer.setQuotedMessage(null); inputRef.current?.focusAtEnd(); }} /> : null}
            <V1ComposerEditor
              draftIdentity={`${botDraftKey}:${editing ?? "draft"}`}
              ref={inputRef}
              value={activeDraft}
              placeholder={dock.placeholder ?? webTForLocale("agents.detail.messageAria", { name: bot.name }, locale)}
              suggestion={promptSuggestion}
              ariaLabel={webTForLocale("agents.detail.messageAria", { name: bot.name }, locale)}
              disabled={dock.inputDisabled}
              isRunning={running && editing === null && dock.active !== "question"}
              largePastes={editing !== null ? [] : composer.largePastes}
              {...(editing === null ? { contextRecords: composer.contextRecords, onContextRecordsChange: composer.setContextRecords, draftChips: composer.draftChips, onDraftChipsChange: composer.setDraftChips } : {})}
              onChange={editing !== null ? setEditingDraft : (text) => { signalFace("typing"); dock.onInput(text); workspaceCommands.refresh(); }}
              onSubmit={(opts) => void send(opts)}
              onTriggerEvent={triggers.onTriggerEvent}
              onEditorKeyDown={triggers.onEditorKeyDown}
              onBackspaceAtStart={() => { if (shownTarget === null) return false; composer.setBotTarget(null); return true; }}
              onHistoryNavigate={(dir) => (editing !== null || dock.active === "question" ? false : composer.navigateHistory(dir))}
              onStash={() => (editing !== null || dock.active === "question" ? false : composer.stashCurrentDraft())}
              {...(editing === null && dock.active !== "question" ? { onPasteFiles: (files) => { if (uploads.available) uploads.add([...files]); else notifyFileAttachmentsUnavailable(); }, onPasteFolders: (folders) => addComposerFolders({ folders, editor: inputRef.current, remote: bot.card?.machine !== undefined }) } : {})}
              {...(editing === null ? { onLargePaste: composer.handleLargePaste, onRemoveLargePaste: composer.removeLargePaste, onExpandLargePaste: composer.expandLargePaste, onReplaceLargePaste: composer.replaceLargePaste, pasteUploadItems: uploads.items, pasteUploadsAvailable: uploads.available, onRetryPasteUpload: uploads.retry } : {})}
            />
          </>}
          dropTargetKey={`bot:${bot.botId}`}
          editorRef={canDropThreadContext ? inputRef : undefined} pinnedSkills={triggers.pinnedSkills} folderDropRemote={bot.card?.machine !== undefined} workspaceCwd={providerCwd}
          onDropThreadContext={canDropThreadContext ? handleDropThreadContext : null}
          attachments={editing === null && dock.active !== "question" ? uploads : null}
          picker={<div data-composer-model-phrase="" style={{ display: "flex", alignItems: "center", gap: 0, minWidth: 0, flexShrink: 1 }}><BotModelPicker machineProviders={machineProviders} welcome={welcome} bot={bot} running={running || (!fenced && bot.card?.status === "running")} openRequestNonce={modelPickerNonce} /><ContextUsageRing key={chatKey ?? bot.botId} provider={contextProvider} machine={bot.card?.machine} usage={contextUsage} fallbackMaxTokens={contextFallbackMaxTokens} modelName={contextModelName} onCompact={compaction.onCompact} compactDisabled={compaction.compactDisabled} compactBusy={compaction.compacting} compactDisabledReason={compaction.compactDisabledReason} compactError={compaction.compactError} /></div>}
          voice={{ scopeKey: bot.threadId ?? `bot:${bot.botId}`, disabled: dock.inputDisabled || editing !== null, onTranscript: (text) => inputRef.current?.insertTextAtCursor(text) }}
          send={dock.primary ?? stopAndSend}
        />
      </div>}
    />
  );
}

function TextButton({ label, onClick }: { label: string; onClick: () => void }) {
  return <span {...(btn(label, onClick) as object)} style={{ color: "var(--goat2-ink, #0D0D0D)", fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: 12, lineHeight: "16px", textDecoration: "underline", textUnderlineOffset: 2 }}>{label}</span>;
}

function UserBubble({ text }: { text: string }) {
  return <P.SentMessage text={text} face={null} status={null} actions={null} />;
}
