import * as Effect from "effect/Effect";
import { BOT_CHAT_UNAVAILABLE } from "@goat2/client-runtime/goatBot";
import { compactBeforeSendTokens } from "@goat2/client-runtime/state/context-window";
import { restoreAttachmentOnlyBootstrapPrompt } from "@goat2/shared/composerContextReferences";
import {
  cloudRetryAllowed,
  deriveCloudTaskState,
  presentCloudRun,
} from "@goat2/client-runtime/state/cloud-task";
import { useComposerAttachmentActions } from "./use-composer-attachment-actions";
import { commandFailureText } from "../lib/commandFailureText";
import { usePersistThreadModel } from "./use-persist-thread-model";
import * as Dialog from "../components/ui/Dialog";
import { AuthOrchestrationOperateScope } from "@goat2/contracts";
import { readEnvironmentScope } from "./session";
import { useAtomValue } from "@effect/atom-react";
import { threadRuntimeIsActive } from "@goat2/client-runtime/state/shell";
import { getGoat2ProjectionFollowUpMode } from "@goat2/client/thread-confirmation";
import type { ThreadCheckpointSummary } from "@goat2/client-runtime/state/thread-checkpoints";
import {
  runStopRequested,
  threadSteersDuringCompaction,
} from "@goat2/client-runtime/state/thread-workflows";
import { resolvePendingHandoff } from "@goat2/client-runtime/handoff";
import {
  canResumeThread,
  deriveProviderSubagentStatus,
  deriveProviderExtensionStatuses,
  deriveResumableRunId,
  deriveLatestThreadRun,
  deriveRunlessWorkStartedAt,
  deriveThreadActivityRun,
  deriveThreadStructureRuntime,
  threadRuntimeHasInterruptibleRun,
} from "@goat2/client-runtime/state/thread-execution";
import {
  announcedRun,
  isDetailBehindShell,
} from "@goat2/client-runtime/state/thread-activity-announcement";
import { useCallback, useEffect, useRef, useState, useSyncExternalStore } from "react";
import { minuteTick } from "@goat2/client/clock";
import { foregroundResumeCoordinator } from "./foreground-resume-coordinator";

import {
  CommandId,
  DEFAULT_PROVIDER_INTERACTION_MODE,
  MessageId,
  PROVIDER_SEND_TURN_MAX_ATTACHMENTS,
  PROVIDER_SEND_TURN_MAX_INPUT_CHARS,
  type ModelSelection,
  type ProviderInteractionMode,
  type RuntimeMode,
} from "@goat2/contracts";
import { clampFileAttachmentUploadBytes } from "@goat2/client-runtime/state/attachments";
import { classifyComposerPaste, nextPastedTextFileName } from "@goat2/client";
import {
  parseCodexFeedbackCommand,
  submitCodexFeedback,
  type CodexFeedbackSubmission,
} from "@goat2/client-runtime/state/threads";
import { resolveThreadWorkingStartedAt } from "@goat2/client-runtime/state/models";
import { composerContextSendBlockReason } from "../lib/composerContext";
import * as MobileClock from "../lib/clock";

const NOOP_MINUTE_SUBSCRIBE = () => () => undefined;

function readMinuteTickToEpochMs(): ((minute: string) => number) | undefined {
  try {
    return typeof MobileClock.minuteTickToEpochMs === "function"
      ? MobileClock.minuteTickToEpochMs
      : undefined;
  } catch {
    return undefined;
  }
}

const MINUTE_TICK_TO_EPOCH_MS = readMinuteTickToEpochMs();

function subscribeBackgroundSafeMinuteTick(onChange: () => void): () => void {
  let stopTick: (() => void) | null = null;
  const attach = () => {
    if (stopTick === null) stopTick = minuteTick.subscribe(onChange);
  };
  const detach = () => {
    stopTick?.();
    stopTick = null;
  };
  if (!foregroundResumeCoordinator.isBackgroundRenderPaused()) {
    attach();
  }
  const stopBg = foregroundResumeCoordinator.subscribeBackground(detach);
  const stopResume = foregroundResumeCoordinator.subscribeResume("afterPaint", () => {
    attach();
    onChange();
  });
  return () => {
    detach();
    stopBg();
    stopResume();
  };
}

function makeResumeCompactionNowMinuteMsHook(
  toEpochMs: (minute: string) => number,
): (enabled: boolean) => number {
  return function useResumeCompactionNowMinuteMsDirect(enabled: boolean): number {
    const subscribe = enabled ? subscribeBackgroundSafeMinuteTick : NOOP_MINUTE_SUBSCRIBE;
    return toEpochMs(
      useSyncExternalStore(subscribe, minuteTick.getSnapshot, minuteTick.getSnapshot),
    );
  };
}

/**
 * Minute clock for resume-compaction checks without calling `useAppActive()` in the parent thread
 * route controller: skips subscribing when disabled and pauses in background without triggering
 * 3x synchronous `AppState` re-renders across `active -> inactive -> background -> active`.
 * Falls back to `MobileClock.useNowMinuteMs` only when a Vitest suite partially mocks `../lib/clock`.
 */
const useResumeCompactionNowMinuteMs: (enabled: boolean) => number =
  MINUTE_TICK_TO_EPOCH_MS !== undefined
    ? makeResumeCompactionNowMinuteMsHook(MINUTE_TICK_TO_EPOCH_MS)
    : MobileClock.useNowMinuteMs;

import { makeQueuedMessageMetadata } from "../lib/commandMetadata";
import {
  describeUnavailableModelSelection,
  isModelSelectionUnavailable,
} from "../lib/modelOptions";
import {
  providerOffersPlan,
  resolveProviderInteractionMode,
  resolveSendInteractionMode,
} from "./legacy-plan-mode";
import {
  createPastedTextComposerAttachment,
  pasteComposerClipboard,
  removePersistedComposerAttachmentFile,
} from "../lib/composerImages";
import { scopedThreadKey } from "../lib/scopedEntities";
import { buildThreadFeed, createThreadFeedCache } from "../lib/threadActivity";
import {
  acknowledgedThreadMessagesAtom,
  pruneCaughtUpAcknowledgedThreadMessages,
} from "./acknowledged-thread-messages";
import {
  appendPendingThreadMessages,
  selectPendingAcknowledgedMessages,
} from "../features/threads/pending-thread-feed";
import { threadAllowsProviderSwitch } from "./thread-provider-switching";
import { appAtomRegistry } from "../state/atom-registry";
import { fullHistoryThreadKeysAtom, setKeepFullHistory } from "./full-history-threads";
import { pendingThreadCreationMessage } from "./pending-thread-creation";
import { isThreadMessageEchoed } from "./thread-message-confirmation";
import {
  composerAttachmentUploadBlockReason,
  composerAttachmentUploadsAtom,
  uploadComposerAttachmentShared,
} from "../state/composer-attachment-uploads";
import {
  appendComposerDraftAttachments,
  captureComposerDraftInsertion,
  countComposerDraftAttachmentsAfterSelection,
  insertComposerDraftText,
  clearComposerDraft,
  clearComposerDraftContent,
  composerContextImportsAtom,
  ensureComposerDraftsLoaded,
  getComposerDraftSnapshot,
  mergeComposerDraftContent,
  removeComposerDraftAttachment,
  scheduleUnusedComposerAttachmentCleanup,
  setComposerDraftText,
  updateComposerDraftSettings,
  useComposerDraftSettings,
} from "./use-composer-drafts";
import {
  compactionBlocksSteering,
  resolveComposerDispatchMode,
  type ActiveTurnComposerAction,
} from "@goat2/client-runtime/state/composer-dispatch";
import { Atom } from "effect/reactivity";
import { AsyncResult } from "effect/reactivity";
import { settlePromise, squashAtomCommandFailure } from "@goat2/client-runtime/state/runtime";
import { prepareTurnAttachments } from "../lib/attachmentUpload";
import { DEFAULT_FOLLOW_UP_BEHAVIOR } from "../lib/followUpBehavior";
import { mobilePreferencesAtom } from "./preferences";
import { environmentThreadDetails } from "./threads";
import {
  endQueuedRunEdit,
  getQueuedRunEdit,
  queuedEditDraftKey,
  removeQueuedRunEditAttachment,
  resolveQueuedEditPayload,
  startQueuedRunEditSave,
  useQueuedRunEdit,
} from "./queued-run-edit";
import { setPendingConnectionError } from "../state/use-remote-environment-registry";
import { clearThreadComposerError, setThreadComposerError } from "./thread-composer-error";
import { type RedirectBeforeDispatch, useSaveRuntimeModeBeforeRedirect } from "./redirectSettings";
import {
  useSelectedThreadProjection,
  useSelectedThreadVisibleTurnItems,
} from "../state/use-thread-detail";
import { useThreadSelection } from "../state/use-thread-selection";
import { enqueueThreadOutboxMessage } from "./thread-outbox";
import { dispatchingQueuedMessageIdAtom, useThreadOutboxMessages } from "./use-thread-outbox";
import {
  dispatchingQueuedMessageIdsAtom,
  selectedDispatchingMessage,
} from "./threadOutboxDispatching";
import { captureThreadPoolOwner } from "./mobilePoolReadings";
import { threadEnvironment } from "./threads";
import { useAtomCommand } from "./use-atom-command";
import { useSideChatCommand } from "../features/threads/useSideChatCommand";
import { turnCanStop } from "../features/threads/turn-settle";

const EMPTY_QUEUE_WORKFLOW_ATOM = Atom.make<null>(null).pipe(
  Atom.withLabel("mobile-thread-queue-workflow:empty"),
);
const EMPTY_CHECKPOINT_SUMMARIES_ATOM = Atom.make<ReadonlyArray<ThreadCheckpointSummary>>([]);
const EMPTY_THREAD_SEQUENCE_ATOM = Atom.make(0);

import { activeComposerDraftKey } from "./activeComposerDraftKey";

export function useThreadComposerState() {
  const sideChatCommand = useSideChatCommand();
  const saveModeBeforeRedirect = useSaveRuntimeModeBeforeRedirect();
  const {
    selectedThread: selectedThreadShell,
    hasThreadShell,
    selectedThreadCreation,
    selectedThreadDetailRef,
    selectedEnvironmentRuntime,
  } = useThreadSelection();
  const selectedThreadProjection = useSelectedThreadProjection();
  const persistThreadModel = usePersistThreadModel();
  const selectedThreadVisibleTurnItems = useSelectedThreadVisibleTurnItems();
  const acknowledgedMessages = useAtomValue(acknowledgedThreadMessagesAtom);
  const queuedMessagesByThreadKey = useThreadOutboxMessages();
  const legacyDispatchingMessageId = useAtomValue(dispatchingQueuedMessageIdAtom);
  const dispatchingQueuedMessageIds = useAtomValue(dispatchingQueuedMessageIdsAtom);
  const [feedbackSubmissionsByThreadKey, setFeedbackSubmissionsByThreadKey] = useState<
    Record<string, ReadonlyArray<CodexFeedbackSubmission>>
  >({});
  const saveInteractionMode = useAtomCommand(threadEnvironment.setInteractionMode, {
    label: "set thread interaction mode",
    reportFailure: false,
  });
  const changingInteractionMode = useRef(false);
  const uploadThreadFeedback = useAtomCommand(threadEnvironment.uploadFeedback, {
    reportFailure: false,
  });
  const editQueuedRun = useAtomCommand(threadEnvironment.editQueuedRun, {
    label: "edit queued message",
    reportFailure: false,
  });
  const [isSavingQueuedEdit, setIsSavingQueuedEdit] = useState(false);
  const savingQueuedEditRef = useRef(false);
  const pastedTextFileNamesRef = useRef<{ threadKey: string | null; names: Set<string> }>({
    threadKey: null,
    names: new Set(),
  });
  const reservePastedTextFileName = (threadKey: string, existingNames: ReadonlyArray<string>) => {
    if (pastedTextFileNamesRef.current.threadKey !== threadKey) {
      pastedTextFileNamesRef.current = { threadKey, names: new Set() };
    }
    const names = pastedTextFileNamesRef.current.names;
    for (const name of existingNames) names.add(name);
    const nextName = nextPastedTextFileName([...names]);
    names.add(nextName);
    return nextName;
  };
  useEffect(() => {
    ensureComposerDraftsLoaded();
  }, []);
  const selectedThreadKey = selectedThreadShell
    ? scopedThreadKey(selectedThreadShell.environmentId, selectedThreadShell.id)
    : null;
  const selectedThreadQueuedMessages = selectedThreadKey
    ? (queuedMessagesByThreadKey[selectedThreadKey] ?? []).filter(
        (message) => message.creation === undefined,
      )
    : [];
  const dispatchingQueuedMessageId = selectedDispatchingMessage(
    [selectedThreadCreation?.message, ...selectedThreadQueuedMessages],
    dispatchingQueuedMessageIds,
    legacyDispatchingMessageId,
  );
  const feedbackSubmissions = selectedThreadKey
    ? (feedbackSubmissionsByThreadKey[selectedThreadKey] ?? [])
    : [];
  const dismissFeedback = (id: MessageId) => {
    if (!selectedThreadKey) return;
    setFeedbackSubmissionsByThreadKey((current) => ({
      ...current,
      [selectedThreadKey]: (current[selectedThreadKey] ?? []).filter((entry) => entry.id !== id),
    }));
  };
  const selectedThreadMessages = selectedThreadProjection?.projection.messages;
  const selectedThreadAttempts = selectedThreadProjection?.projection.attempts;
  const selectedThreadNodes = selectedThreadProjection?.projection.nodes;
  const selectedThreadSequence = useAtomValue(
    selectedThreadDetailRef === null || acknowledgedMessages.length === 0
      ? EMPTY_THREAD_SEQUENCE_ATOM
      : environmentThreadDetails.sequenceAtom(selectedThreadDetailRef),
  );
  const checkpointSummaries = useAtomValue(
    selectedThreadDetailRef === null
      ? EMPTY_CHECKPOINT_SUMMARIES_ATOM
      : environmentThreadDetails.checkpointSummariesAtom(selectedThreadDetailRef),
  );
  // A thread whose creation has not delivered its turn yet: the prompt only
  // exists in the outbox, so it is appended to whatever the server has. The
  // detail is usually present but empty during a worktree checkout, so this
  // cannot be an either/or with the loaded messages.
  const pendingCreationMessage = selectedThreadCreation?.message ?? null;
  const [feedCache] = useState(createThreadFeedCache);
  const cloudRun = presentCloudRun(selectedThreadProjection?.projection);
  const selectedThreadFeed = (() => {
    const pendingCreation =
      pendingCreationMessage !== null &&
      !isThreadMessageEchoed(pendingCreationMessage, selectedThreadMessages)
        ? [pendingThreadCreationMessage(pendingCreationMessage)]
        : [];
    // The cloud run card above the composer already says what these rows repeat.
    const visibleTurnItems =
      cloudRun === null
        ? selectedThreadVisibleTurnItems
        : selectedThreadVisibleTurnItems.filter((row) => !cloudRun.hiddenItemIds.has(row.item.id));
    const feed = buildThreadFeed(visibleTurnItems, {
      anchoredMessages: pendingCreation,
      attempts: selectedThreadAttempts,
      nodes: selectedThreadNodes,
      checkpointSummaries,
      cache: feedCache,
    });
    const pendingAcknowledgments = selectPendingAcknowledgedMessages(acknowledgedMessages, {
      threadKey: selectedThreadKey,
      queuedMessages: selectedThreadQueuedMessages,
      sequence: selectedThreadSequence,
      projectedMessages: selectedThreadMessages,
    });
    const accepted =
      pendingCreation.length > 0 && pendingCreationMessage !== null
        ? [...pendingAcknowledgments, pendingCreationMessage]
        : pendingAcknowledgments;
    if (accepted.length === 0) return feed;
    return appendPendingThreadMessages(feed, feed, accepted).map((entry) =>
      entry.pendingMessage ? { ...entry, acknowledged: true } : entry,
    );
  })();
  useEffect(() => {
    if (selectedThreadKey === null || acknowledgedMessages.length === 0) return;
    pruneCaughtUpAcknowledgedThreadMessages(selectedThreadKey, {
      sequence: selectedThreadSequence,
      messages: selectedThreadMessages,
    });
  }, [acknowledgedMessages, selectedThreadKey, selectedThreadSequence, selectedThreadMessages]);
  const preferencesResult = useAtomValue(mobilePreferencesAtom);
  const followUpBehavior = AsyncResult.isSuccess(preferencesResult)
    ? (preferencesResult.value.followUpBehavior ?? DEFAULT_FOLLOW_UP_BEHAVIOR)
    : DEFAULT_FOLLOW_UP_BEHAVIOR;
  const queueWorkflow = useAtomValue(
    selectedThreadDetailRef === null
      ? EMPTY_QUEUE_WORKFLOW_ATOM
      : environmentThreadDetails.queueWorkflowAtom(selectedThreadDetailRef),
  );
  const queuedRunEdit = useQueuedRunEdit(selectedThreadKey);
  const composerDraftKey =
    selectedThreadKey === null
      ? null
      : queuedRunEdit === null
        ? selectedThreadKey
        : queuedEditDraftKey(selectedThreadKey, queuedRunEdit.runId);
  const selectedDraft = useComposerDraftSettings(selectedThreadKey);
  const selectedThreadQueueCount = selectedThreadQueuedMessages.length;
  const selectedThread = selectedThreadShell;
  const modelSelection = selectedDraft.modelSelection ?? selectedThread?.modelSelection ?? null;
  const serverConfig = selectedEnvironmentRuntime?.serverConfig;
  const pendingHandoff = resolvePendingHandoff(
    selectedThreadProjection?.projection,
    isModelSelectionUnavailable(serverConfig, modelSelection, selectedThread?.projectId ?? null)
      ? null
      : modelSelection,
    serverConfig?.providers ?? [],
  );
  const runtimeMode = selectedDraft.runtimeMode ?? selectedThread?.runtimeMode ?? null;
  const selectedProvider = selectedEnvironmentRuntime?.serverConfig?.providers.find(
    (provider) => provider.instanceId === modelSelection?.instanceId,
  );
  const cloudState = deriveCloudTaskState(selectedThreadProjection?.projection, selectedProvider);
  const cloudRunRetryAllowed = cloudRetryAllowed(
    cloudRun,
    selectedThreadProjection?.projection,
    serverConfig?.providers ?? [],
  );
  const interactionMode = selectedThread
    ? selectedThreadCreation !== null
      ? resolveProviderInteractionMode(selectedProvider, selectedDraft.interactionMode ?? selectedThread.interactionMode)
      : resolveSendInteractionMode(selectedProvider, undefined, selectedThread.interactionMode)
    : null;
  const canSwitchThreadProvider = threadAllowsProviderSwitch({
    thread: selectedThreadShell,
    projection: selectedThreadProjection?.projection,
    capabilities: serverConfig?.environment.capabilities,
  });
  const selectedThreadRuntime = selectedThreadProjection
    ? deriveThreadStructureRuntime(selectedThreadProjection.projection, serverConfig?.providers)
    : (selectedThreadShell?.runtime ?? null);
  const selectedThreadActivityRun = selectedThreadProjection
    ? deriveThreadActivityRun(selectedThreadProjection.projection, serverConfig?.providers)
    : (selectedThreadShell?.latestRun ?? null);
  const selectedThreadAnnouncedRun = announcedRun(
    selectedThreadActivityRun,
    selectedThreadProjection?.projection.runs ?? [],
  );
  const selectedThreadDetailBehindShell = isDetailBehindShell(
    selectedThreadProjection ? deriveLatestThreadRun(selectedThreadProjection.projection) : null,
    selectedThreadShell?.latestRun ?? null,
  );
  const activeRunId =
    selectedThreadRuntime?.activeRunId && threadRuntimeIsActive(selectedThreadRuntime)
      ? selectedThreadRuntime.activeRunId
      : null;
  const compactCommandIsActive = (() => {
    const queuedCompact = selectedThreadQueuedMessages.some(
      (message) =>
        message.messageId === dispatchingQueuedMessageId &&
        message.text.trim().toLowerCase() === "/compact" &&
        message.attachments.length === 0,
    );
    if (queuedCompact) return true;
    if (!activeRunId) return false;
    const compactMessage = selectedThreadVisibleTurnItems.findLast(
      ({ item }) =>
        item.runId === activeRunId &&
        item.type === "user_message" &&
        item.text.trim().toLowerCase() === "/compact" &&
        item.attachments.length === 0,
    );
    if (!compactMessage) return false;
    return !selectedThreadVisibleTurnItems.some(
      ({ item }) =>
        item.runId === activeRunId &&
        item.type === "compaction" &&
        (item.status === "completed" ||
          item.status === "failed" ||
          item.status === "interrupted" ||
          item.status === "cancelled"),
    );
  })();
  const compactionRunning =
    activeRunId !== null &&
    selectedThreadVisibleTurnItems.some(
      ({ item }) =>
        item.runId === activeRunId && item.type === "compaction" && item.status === "running",
    );
  const isCompacting = compactCommandIsActive || compactionRunning;
  const compactionBlocksSteer = compactionBlocksSteering({
    compactCommandIsActive,
    compactionRunning,
    steersDuringCompaction: threadSteersDuringCompaction(selectedThreadProjection?.projection),
    run: selectedThreadProjection?.projection.runs.find((run) => run.id === activeRunId),
    messages: selectedThreadMessages,
  });
  const goat2FollowUpMode = getGoat2ProjectionFollowUpMode(
    selectedThreadProjection?.projection, selectedThreadShell?.environmentId, selectedThreadShell?.id,
  );
  const goat2Running = goat2FollowUpMode !== undefined && selectedThreadActivityRun?.status === "running";
  const canSteerActiveTurn =
    (queueWorkflow?.canPromoteToSteer === true || goat2Running) &&
    !compactionBlocksSteer &&
    !runStopRequested(selectedThreadProjection?.projection, activeRunId);
  // A stop or a restart holds the queue, completion wakes included, until it
  // is resumed; the queue sheet lists only the user's own messages.
  const queueHeld = queueWorkflow?.isHeld === true;
  const resumableRunId = selectedThreadProjection
    ? deriveResumableRunId(selectedThreadProjection.projection, selectedThreadRuntime)
    : null;
  const canResume = selectedThreadProjection
    ? canResumeThread(selectedThreadProjection.projection, resumableRunId, queueHeld)
    : queueHeld;
  const runlessWorkStartedAt = selectedThreadProjection
    ? deriveRunlessWorkStartedAt(selectedThreadProjection.projection)
    : null;
  const activeWorkStartedAt = (() => {
    if (!selectedThreadShell) {
      return null;
    }
    return (
      resolveThreadWorkingStartedAt({
        latestRun: selectedThreadActivityRun,
        runtime: selectedThreadRuntime,
      }) ?? runlessWorkStartedAt
    );
  })();
  const runlessWorkActive = runlessWorkStartedAt !== null;
  const providerSubagentStatus = selectedThreadProjection
    ? deriveProviderSubagentStatus(selectedThreadProjection.projection)
    : null;
  const activeThreadBusy = threadRuntimeIsActive(selectedThreadRuntime);
  const threadIdleForResumeCompaction =
    !activeThreadBusy &&
    !runlessWorkActive &&
    !isCompacting &&
    selectedThreadQueuedMessages.length === 0;
  const resumeCompactionEligible =
    selectedEnvironmentRuntime?.connectionState === "connected" &&
    selectedThreadProjection !== null &&
    serverConfig != null &&
    modelSelection !== null;
  const resumeCompactionTokens = (selection: ModelSelection | null, text: string, now: string) =>
    selectedEnvironmentRuntime?.connectionState === "connected" &&
    selectedThreadProjection !== null &&
    serverConfig != null &&
    selection !== null
      ? compactBeforeSendTokens({
          projection: selectedThreadProjection.projection,
          visibleTurnItems: selectedThreadVisibleTurnItems,
          selection,
          providers: serverConfig.providers,
          settings: serverConfig.settings,
          text,
          threadIdle: threadIdleForResumeCompaction,
          now,
        })
      : null;
  const nowMinuteMs = useResumeCompactionNowMinuteMs(
    resumeCompactionEligible && threadIdleForResumeCompaction,
  );
  const compactTokens = resumeCompactionTokens(
    modelSelection,
    "",
    new Date(nowMinuteMs).toISOString(),
  );
  const fullHistoryThreadKeys = useAtomValue(fullHistoryThreadKeysAtom);
  const keepFullHistory =
    selectedThreadKey !== null && fullHistoryThreadKeys[selectedThreadKey] === true;
  const interruptibleRunId = threadRuntimeHasInterruptibleRun(selectedThreadRuntime)
    ? (selectedThreadRuntime?.activeRunId ?? null)
    : null;
  const canStopTurn = turnCanStop(interruptibleRunId, selectedThreadActivityRun);
  const cancelQueuedRunEdit = () => {
    if (selectedThreadKey === null || savingQueuedEditRef.current) return;
    endQueuedRunEdit(selectedThreadKey);
  };
  const onRemoveQueuedEditAttachment = (attachmentId: string) => {
    if (selectedThreadKey === null) return;
    removeQueuedRunEditAttachment(selectedThreadKey, attachmentId);
  };
  const saveQueuedRunEdit = async () => {
    const thread = selectedThreadShell;
    if (!thread || savingQueuedEditRef.current) return;
    const threadKey = scopedThreadKey(thread.environmentId, thread.id);
    const edit = getQueuedRunEdit(threadKey);
    if (edit === null) return;
    const draft = getComposerDraftSnapshot(queuedEditDraftKey(threadKey, edit.runId));
    const text = draft.text.trim();
    if (
      text.length === 0 &&
      edit.existingAttachments.length === 0 &&
      draft.attachments.length === 0
    ) {
      Dialog.alert("Add a message", "A queued message cannot be left empty.");
      return;
    }
    if (
      edit.existingAttachments.length + draft.attachments.length >
      PROVIDER_SEND_TURN_MAX_ATTACHMENTS
    ) {
      Dialog.alert(
        "Too many attachments",
        `Remove attachments until there are at most ${PROVIDER_SEND_TURN_MAX_ATTACHMENTS}.`,
      );
      return;
    }
    const finishSave = startQueuedRunEditSave(threadKey);
    if (finishSave === null) return;
    savingQueuedEditRef.current = true;
    setIsSavingQueuedEdit(true);
    const capabilities = selectedEnvironmentRuntime?.serverConfig?.environment.capabilities;
    const prepared = await settlePromise(() =>
      prepareTurnAttachments({
        environmentId: thread.environmentId,
        attachments: draft.attachments,
        supportsImageUploads: capabilities?.attachmentUploads === true,
        uploadAttachment: (attachment, signal) =>
          Effect.runPromise(uploadComposerAttachmentShared(thread.environmentId, attachment), {
            signal,
          }),
      }),
    );
    if (AsyncResult.isFailure(prepared)) {
      savingQueuedEditRef.current = false;
      setIsSavingQueuedEdit(false);
      if (!finishSave(false)) return;
      const error = squashAtomCommandFailure(prepared);
      Dialog.alert(
        "Could not save the queued message",
        error instanceof Error ? error.message : "Your edit is still in the composer.",
      );
      return;
    }
    if (prepared.value.status !== "ready") {
      savingQueuedEditRef.current = false;
      setIsSavingQueuedEdit(false);
      finishSave(false);
      return;
    }
    const payload = resolveQueuedEditPayload({
      edit,
      draftContext: draft.context,
      draftAttachments: draft.attachments,
      uploaded: prepared.value.attachments,
    });
    const result = await editQueuedRun({
      environmentId: thread.environmentId,
      input: {
        threadId: thread.id,
        runId: edit.runId,
        text: restoreAttachmentOnlyBootstrapPrompt(text, payload.attachments.length > 0),
        edit: {
          messageId: edit.messageId,
          attachments: payload.attachments,
          ...(payload.context ? { context: payload.context } : {}),
        },
      },
    });
    savingQueuedEditRef.current = false;
    setIsSavingQueuedEdit(false);
    if (result._tag !== "Success") {
      // The run left the queue during the save; its exit already told the composer what happened.
      if (!finishSave(false)) return;
      Dialog.alert(
        "Could not save the queued message",
        "It may have already started. Your edit is still in the composer.",
      );
      return;
    }
    // False when the edit was cancelled or begun again meanwhile; its draft is the newer edit's.
    if (finishSave(true)) {
      clearComposerDraft(queuedEditDraftKey(threadKey, edit.runId), {
        deferAttachmentCleanup: true,
      });
    }
    scheduleUnusedComposerAttachmentCleanup(draft.attachments);
  };

  const onSendMessage = async (
    followUpOverride?: ActiveTurnComposerAction,
    beforeDispatch?: RedirectBeforeDispatch,
    onWillEnqueue?: () => void,
  ) => {
    if (
      selectedThreadShell &&
      selectedEnvironmentRuntime?.connectionState === "connected" &&
      !readEnvironmentScope(selectedThreadShell.environmentId, AuthOrchestrationOperateScope)
    )
      return null;
    if (!selectedThreadShell || selectedEnvironmentRuntime?.connectionRefused) {
      return null;
    }
    // Before thread creation succeeds, follow-ups could become orphaned and be dropped by the drain.
    if (selectedThreadCreation !== null) {
      return null;
    }

    const editKey = scopedThreadKey(selectedThreadShell.environmentId, selectedThreadShell.id);
    if (getQueuedRunEdit(editKey) !== null) {
      await saveQueuedRunEdit();
      return null;
    }

    const threadKey = scopedThreadKey(selectedThreadShell.environmentId, selectedThreadShell.id);
    const draft = getComposerDraftSnapshot(threadKey);
    if (appAtomRegistry.get(composerContextImportsAtom)[threadKey]) return null;
    const thread = selectedThreadShell;
    const text = draft.text.trim();
    const attachments = draft.attachments;
    if (
      composerAttachmentUploadBlockReason({
        environmentId: selectedThreadShell.environmentId,
        attachments,
        connected: selectedEnvironmentRuntime?.connectionState === "connected",
        serverConfig: selectedEnvironmentRuntime?.serverConfig ?? null,
        states: appAtomRegistry.get(composerAttachmentUploadsAtom),
      }) !== null
    )
      return null;
    if (text.length === 0 && attachments.length === 0) {
      return null;
    }
    // A detail-only view can gain its bot card while side chat or approvals are pending.
    const poolOwnerAtEnqueue = captureThreadPoolOwner(thread.environmentId);
    const botSession = thread.source?.botSession === true;
    if (botSession && poolOwnerAtEnqueue === null) {
      setThreadComposerError(threadKey, BOT_CHAT_UNAVAILABLE);
      return null;
    }
    if (
      await sideChatCommand({
        thread,
        threadKey,
        text: draft.text,
        hasAttachmentsOrContext: attachments.length > 0 || (draft.context?.records.length ?? 0) > 0,
        connected: selectedEnvironmentRuntime?.connectionState === "connected",
      })
    )
      return null;
    // Recovery preserves over-cap attachments; require trimming or outbox delivery would reject indefinitely.
    if (attachments.length > PROVIDER_SEND_TURN_MAX_ATTACHMENTS) {
      Dialog.alert(
        "Too many attachments",
        `Remove attachments until there are at most ${PROVIDER_SEND_TURN_MAX_ATTACHMENTS}.`,
      );
      return null;
    }

    const contextBlockReason = composerContextSendBlockReason(draft.context);
    if (contextBlockReason) {
      Dialog.alert("Too much context", contextBlockReason);
      return null;
    }

    const modelSelection = draft.modelSelection ?? thread.modelSelection;
    const serverConfig = selectedEnvironmentRuntime?.serverConfig;
    if (
      selectedEnvironmentRuntime?.connectionState === "connected" &&
      isModelSelectionUnavailable(serverConfig, modelSelection, thread.projectId)
    ) {
      const { title, detail } = describeUnavailableModelSelection(
        serverConfig,
        modelSelection,
        thread.projectId,
      );
      Dialog.alert(title, detail);
      return null;
    }
    const provider = serverConfig?.providers.find(
      (entry) => entry.instanceId === modelSelection.instanceId,
    );
    const feedbackCommand =
      attachments.length === 0 && provider?.driver === "codex"
        ? parseCodexFeedbackCommand(text)
        : null;
    if (feedbackCommand) {
      if (!readEnvironmentScope(selectedThreadShell.environmentId, AuthOrchestrationOperateScope))
        return null;
      if (thread.activeProviderThreadId === null) {
        Dialog.alert("Start a Codex thread first", "Send a message before you submit feedback.");
        return null;
      }
      const metadata = makeQueuedMessageMetadata();
      await submitCodexFeedback({
        submission: {
          id: MessageId.make(metadata.messageId),
          command: text,
          createdAt: metadata.createdAt,
        },
        clearDraft: () => clearComposerDraftContent(threadKey),
        onUpdate: (submission) => {
          setFeedbackSubmissionsByThreadKey((current) => {
            const existing = current[threadKey] ?? [];
            const found = existing.some((entry) => entry.id === submission.id);
            return {
              ...current,
              [threadKey]: found
                ? existing.map((entry) => (entry.id === submission.id ? submission : entry))
                : [...existing, submission],
            };
          });
        },
        upload: () =>
          uploadThreadFeedback({
            environmentId: thread.environmentId,
            input: { threadId: thread.id, ...feedbackCommand },
          }),
      });
      return null;
    }

    const metadata = makeQueuedMessageMetadata();
    if (beforeDispatch !== undefined) {
      const response = await beforeDispatch(
        text,
        attachments.length > 0 || draft.context !== undefined,
        async () => {
          const refusal = await saveModeBeforeRedirect(thread, draft.runtimeMode, metadata);
          if (refusal !== null) setThreadComposerError(threadKey, refusal);
          return refusal === null;
        },
      );
      if (!response) return null;
      // A context paste still landing, or any draft or settings change while approvals were
      // declined, means this snapshot is no longer what the user sent.
      if (appAtomRegistry.get(composerContextImportsAtom)[threadKey]) return null;
      const current = getComposerDraftSnapshot(threadKey);
      if (
        current.text !== draft.text ||
        JSON.stringify(current.context) !== JSON.stringify(draft.context) ||
        JSON.stringify(current.modelSelection) !== JSON.stringify(draft.modelSelection) ||
        current.runtimeMode !== draft.runtimeMode ||
        current.interactionMode !== draft.interactionMode ||
        current.attachments.length !== attachments.length ||
        current.attachments.some((attachment, index) => attachment.id !== attachments[index]?.id)
      )
        return null;
      if (response === "responded") {
        clearComposerDraftContent(threadKey);
        return null;
      }
    }

    // Resolve at send time because outbox delivery may be delayed.
    // An approval redirect must steer the waiting turn instead of queueing behind it.
    const activeTurnDefault = beforeDispatch !== undefined
      ? "steer"
      : goat2FollowUpMode === "followup" ? "queue" : followUpBehavior;
    const followUpAction =
      goat2FollowUpMode === "collect" && followUpOverride === undefined && beforeDispatch === undefined
        ? "auto"
        : resolveComposerDispatchMode({
            running: activeThreadBusy && (canSteerActiveTurn || goat2Running),
            canSteer: canSteerActiveTurn,
            alternateModifier: followUpOverride !== undefined && followUpOverride !== activeTurnDefault,
            activeTurnDefault,
          });
    const setupRunning = [selectedThreadActivityRun?.status, selectedThreadRuntime?.status].some(
      (status) => status === "preparing" || status === "starting",
    );
    const followUpDispatchMode = setupRunning
      ? "queue"
      : followUpAction === "auto"
        ? null
        : followUpAction;

    // Only a send the notice announced compacts, since the notice's minute clock can trail the
    // exact deadline.
    const compactBeforeSend =
      compactTokens !== null &&
      followUpDispatchMode === null &&
      beforeDispatch === undefined &&
      appAtomRegistry.get(fullHistoryThreadKeysAtom)[threadKey] !== true &&
      resumeCompactionTokens(modelSelection, text, metadata.createdAt) !== null;
    const messageId = MessageId.make(metadata.messageId);
    onWillEnqueue?.();
    clearThreadComposerError(threadKey);
    const enqueuePromise = enqueueThreadOutboxMessage({
      poolOwnerAtEnqueue,
      ...(hasThreadShell || botSession ? { botSession } : { classificationUnknown: true }),
      environmentId: selectedThreadShell.environmentId,
      threadId: selectedThreadShell.id,
      messageId,
      commandId: CommandId.make(metadata.commandId),
      text,
      attachments,
      context: draft.context,
      modelSelection,
      runtimeMode: draft.runtimeMode ?? thread.runtimeMode,
      // Existing thread modes live on the host; no queued override is needed.
      ...(compactBeforeSend
        ? { compactBeforeSend, dispatchMode: "queue" as const }
        : followUpDispatchMode === null
          ? {}
          : { dispatchMode: followUpDispatchMode }),
      createdAt: metadata.createdAt,
    });
    clearComposerDraftContent(threadKey, { deferAttachmentCleanup: true });
    enqueuePromise.then(
      () => {
        setKeepFullHistory(threadKey, false);
        scheduleUnusedComposerAttachmentCleanup(attachments);
      },
      (error: unknown) => {
        // Restore with uncapped append; capped merge could drop attachments added during the failed write.
        void mergeComposerDraftContent(threadKey, {
          text,
          context: draft.context,
          attachments: [],
        });
        appendComposerDraftAttachments(threadKey, attachments, { allowOverflow: true });
        setThreadComposerError(
          threadKey,
          error instanceof Error ? error.message : "Failed to save the queued message.",
        );
      },
    );
    return messageId;
  };

  const selectedThreadEnvironmentId = selectedThreadShell?.environmentId ?? null;
  const selectedThreadId = selectedThreadShell?.id ?? null;
  const onChangeDraftMessage = useCallback(
    (value: string) => {
      if (selectedThreadEnvironmentId === null || selectedThreadId === null) {
        return;
      }

      const threadKey = activeComposerDraftKey({
        environmentId: selectedThreadEnvironmentId,
        id: selectedThreadId,
      });
      setComposerDraftText(threadKey, value);
    },
    [selectedThreadEnvironmentId, selectedThreadId],
  );

  const { onPickDraftMedia, onPickDraftFiles, onCaptureDraftPhoto, onNativePasteImages, onNativePasteText } =
    useComposerAttachmentActions({
      draftKey: selectedThreadShell ? activeComposerDraftKey(selectedThreadShell) : null,
      serverConfig: selectedEnvironmentRuntime?.serverConfig,
    });

  const onPasteIntoDraft = async () => {
    if (!selectedThreadShell) {
      return;
    }

    const threadKey = activeComposerDraftKey(selectedThreadShell);
    const insertion = captureComposerDraftInsertion(threadKey);
    const result = await pasteComposerClipboard({
      existingCount: countComposerDraftAttachmentsAfterSelection(threadKey, insertion),
    });
    const rejectedPasteCount = appendComposerDraftAttachments(threadKey, result.images, {
      appendReference: true,
      insertion,
    });
    if (result.text) {
      const currentDraft = getComposerDraftSnapshot(threadKey);
      const currentAttachments = currentDraft.attachments;
      const capabilities = selectedEnvironmentRuntime?.serverConfig?.environment.capabilities;
      const advertisedMax =
        capabilities?.attachmentUploads === true
          ? capabilities.fileAttachments?.maxUploadBytes
          : undefined;
      const maxBytes =
        advertisedMax === undefined ? null : clampFileAttachmentUploadBytes(advertisedMax);
      const wouldExceedInputLimit =
        currentDraft.text.length -
          (currentDraft.text === insertion.text
            ? Math.max(0, insertion.end - insertion.start)
            : 0) +
          result.text.length >
        PROVIDER_SEND_TURN_MAX_INPUT_CHARS;
      const classification = classifyComposerPaste({
        text: result.text,
        wouldExceedInputLimit,
        canAttach: true,
      });
      const sanitizedText = classification.sanitizedText;
      const shouldFold = classification.disposition === "attachment";
      const canAttach =
        maxBytes !== null &&
        countComposerDraftAttachmentsAfterSelection(threadKey, insertion) <
          PROVIDER_SEND_TURN_MAX_ATTACHMENTS &&
        classification.byteLength <= maxBytes;
      if (shouldFold && canAttach && maxBytes !== null) {
        try {
          const attachment = await createPastedTextComposerAttachment({
            text: sanitizedText,
            name: reservePastedTextFileName(
              threadKey,
              currentAttachments.map((item) => item.name),
            ),
            maxBytes,
          });
          if (
            appendComposerDraftAttachments(threadKey, [attachment], {
              appendReference: true,
              insertion,
            }) > 0
          ) {
            await removePersistedComposerAttachmentFile(attachment.fileUri);
            setPendingConnectionError(
              `You can attach up to ${PROVIDER_SEND_TURN_MAX_ATTACHMENTS} files per message.`,
            );
          }
        } catch (error) {
          setPendingConnectionError(
            error instanceof Error ? error.message : "Could not attach pasted text.",
          );
        }
      } else if (shouldFold && !wouldExceedInputLimit) {
        insertComposerDraftText(threadKey, sanitizedText, insertion);
      } else if (shouldFold) {
        setPendingConnectionError(
          wouldExceedInputLimit
            ? "Pasted text is too large for this message. Remove some text or an attachment, then paste again."
            : "Could not attach pasted text. Remove an attachment or use a smaller paste, then try again.",
        );
      } else if (sanitizedText.length > 0) {
        insertComposerDraftText(threadKey, sanitizedText, insertion);
      }
    }
    if (result.error) {
      setPendingConnectionError(result.error);
    } else if (rejectedPasteCount > 0) {
      setPendingConnectionError(
        `You can attach up to ${PROVIDER_SEND_TURN_MAX_ATTACHMENTS} files per message.`,
      );
    }
  };

  const onRemoveDraftImage = (imageId: string) => {
    if (!selectedThreadShell) {
      return;
    }

    const threadKey = activeComposerDraftKey(selectedThreadShell);
    removeComposerDraftAttachment(threadKey, imageId);
  };

  const onUpdateModelSelection = (value: ModelSelection) => {
    if (!selectedThreadKey) return;
    updateComposerDraftSettings(selectedThreadKey, {
      modelSelection: value,
    });
    if (selectedThreadCreation === null) {
      persistThreadModel(selectedThreadShell, value, { allowProviderSwitch: canSwitchThreadProvider });
    }
  };

  const onUpdateRuntimeMode = (value: RuntimeMode) => {
    if (!selectedThreadKey) {
      return;
    }
    updateComposerDraftSettings(selectedThreadKey, { runtimeMode: value });
  };

  const onUpdateInteractionMode = (value: ProviderInteractionMode) => {
    if (!selectedThreadKey) {
      return;
    }
    const modelSelection =
      getComposerDraftSnapshot(selectedThreadKey).modelSelection ?? selectedThread?.modelSelection;
    const provider = selectedEnvironmentRuntime?.serverConfig?.providers.find(
      (candidate) => candidate.instanceId === modelSelection?.instanceId,
    );
    if (!providerOffersPlan(provider)) return;
    const mode = resolveProviderInteractionMode(provider, value);
    if (selectedThreadCreation !== null || !selectedThreadShell) {
      updateComposerDraftSettings(selectedThreadKey, { interactionMode: mode });
      return;
    }
    if (!readEnvironmentScope(selectedThreadShell.environmentId, AuthOrchestrationOperateScope)) {
      updateComposerDraftSettings(selectedThreadKey, { interactionMode: mode });
      Dialog.alert("Mode not changed", "This connection does not have permission to change the mode.");
      return;
    }
    if (changingInteractionMode.current) return;
    changingInteractionMode.current = true;
    const key = selectedThreadKey;
    void saveInteractionMode({
      environmentId: selectedThreadShell.environmentId,
      input: { threadId: selectedThreadShell.id, interactionMode: mode, createdAt: new Date().toISOString() },
    }).then((result) => {
      changingInteractionMode.current = false;
      updateComposerDraftSettings(key, { interactionMode: undefined });
      if (result._tag === "Failure") {
        Dialog.alert("Mode not changed", commandFailureText(result));
      }
    }, () => {
      changingInteractionMode.current = false;
      updateComposerDraftSettings(key, { interactionMode: undefined });
      Dialog.alert("Mode not changed", "The change was not saved. Try again.");
    });
  };

  return {
    cloudState,
    cloudRun,
    cloudRunRetryAllowed,
    feedbackSubmissions,
    dismissFeedback,
    selectedThreadFeed,
    selectedThreadActivityRun,
    selectedThreadAnnouncedRun,
    selectedThreadDetailBehindShell,
    selectedThreadQueueCount,
    selectedThreadQueuedMessages,
    dispatchingQueuedMessageId,
    activeWorkStartedAt,
    runlessWorkActive,
    extensionStatuses: deriveProviderExtensionStatuses(
      selectedThreadProjection?.projection ?? null,
    ),
    providerSubagentStatus,
    isCompacting,
    compactBeforeSend:
      compactTokens === null || selectedThreadKey === null
        ? null
        : {
            tokens: compactTokens,
            keepFullHistory,
            toggleKeepFullHistory: () => setKeepFullHistory(selectedThreadKey, !keepFullHistory),
          },
    composerDraftKey,
    followUpBehavior,
    canSteerActiveTurn,
    queueHeld,
    resumableRunId,
    canResume,
    queuedRunEdit,
    isSavingQueuedEdit,
    cancelQueuedRunEdit,
    onRemoveQueuedEditAttachment,
    modelSelection,
    hasDraftModelSelection: selectedDraft.modelSelection !== undefined,
    pendingHandoff,
    canSwitchThreadProvider,
    runtimeMode,
    interactionMode,
    activeThreadBusy,
    interruptibleRunId,
    canStopTurn,
    onChangeDraftMessage,
    onPickDraftMedia,
    onPickDraftFiles,
    onCaptureDraftPhoto,
    onPasteIntoDraft,
    onNativePasteImages,
    onNativePasteText,
    onRemoveDraftImage,
    onSendMessage,
    onUpdateModelSelection,
    onUpdateRuntimeMode,
    onUpdateInteractionMode,
  };
}
