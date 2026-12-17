import { rememberExecutionMachine } from "./lastExecutionMachine";
import {
  queuedMessageRetryRequestAtom,
  UPLOAD_RETRY_EXHAUSTED_REASON,
} from "./threadOutboxRetryRequests";
import { queuedAttachmentsStillUploading } from "../lib/composerAttachmentUploadQueue";
import { composerAttachmentUploadsAtom } from "./composer-attachment-upload-states";
import {
  beginDispatchingQueuedMessage,
  completeQueuedMessageDelivery,
  deliveryInputsAtom,
  finalizeCreationDelivery,
  findCreationProject,
  findThread,
  finishDispatchingQueuedMessage,
  isQueuedMessagePayloadCurrent,
  logThreadOutboxUploadFailure,
  parkUncertainQueuedMessage,
  prepareQueuedMessageAttachments,
  preserveUploadedAttachmentsForEditor,
  recoverEditedCreationAfterDelivery,
  recoveryDraftKey,
  removeAcknowledgedExistingThreadMessage,
  reportCommandFailure,
  restoreRejectedQueuedMessage,
  runDeliveryCommand,
  settingsCommandId,
  settledCreationOutcomeKeysAtom,
  setQueuedMessageRetrying,
} from "./threadOutboxDeliverySupport";
import { loadThreadOutbox } from "./threadOutboxLoading";
import {
  threadRuntimeIsActive,
  type EnvironmentThreadShell,
} from "@goat2/client-runtime/state/shell";
import { threadFamilyRead, type ThreadFamilyRead } from "@goat2/client-runtime/state/threads";
import { BOT_CHAT_UNAVAILABLE } from "@goat2/client-runtime/goatBot";
import { deriveThreadTitleSeed } from "@goat2/client-runtime/operations";
import {
  AuthOrchestrationOperateScope,
  DEFAULT_PROVIDER_INTERACTION_MODE,
  DEFAULT_RUNTIME_MODE,
  MessageId,
} from "@goat2/contracts";
import { AsyncResult } from "effect/reactivity";
import { scopedThreadKey } from "../lib/scopedEntities";
import { buildProjectThreadStartTurnInput } from "../lib/projectThreadStartTurn";
import { serializeComposerMessageForServer, uploadedComposerContext } from "../lib/composerContext";
import { type PreparedTurnAttachments } from "../lib/attachmentUpload";
import { queuedWorktreeBranchName } from "../lib/queuedWorktreeBranch";
import {
  describeUnavailableModelSelection,
  isModelSelectionUnavailable,
} from "../lib/modelOptions";
import { appAtomRegistry } from "./atom-registry";
import { clearPendingThreadCreationOutcome } from "./pending-thread-creation";
import { serverEnvironment } from "./server";
import { gitEnvironment } from "./git";
import { readEnvironmentScope } from "./session";
import {
  confirmThreadOutboxMessageQueued,
  threadOutboxManager,
  threadOutboxRevision,
} from "./thread-outbox";
import { removeThreadOutboxMessage } from "./thread-outbox-removal";
import { markOutboxMessageConflict } from "./threadOutboxConflicts";
import {
  isQueuedMessageInConflict,
  isQueuedThreadCreationSendable,
  resolveThreadOutboxDeliveryAction,
  resolveThreadOutboxDispatchStep,
  resolveQueuedThreadSettings,
  shouldRetryThreadOutboxDelivery,
  threadOutboxRetryDelayMs,
  type QueuedThreadCreation,
  type QueuedThreadMessage,
} from "./thread-outbox-model";
import { environmentThreadShells, threadEnvironment, threadFamilies } from "./threads";
import { composerDraftsAtom } from "./use-composer-drafts";
import { providerOffersPlan } from "./legacy-plan-mode";
import { editingQueuedMessageIdsAtom, retryingQueuedMessageIdsAtom } from "./use-thread-outbox";
import { clearAllUncertainQueuedMessages, pruneUncertainQueuedMessages, uncertainQueuedMessageIdsAtom } from "./threadOutboxUncertain";
import { interactionModeRefusalReason, queuedMessageWaitReasonsAtom, setQueuedMessageWaitReason, settingsRefusalReason } from "./threadOutboxWaitReasons";

// Five failed uploads bound repeated network transfers while allowing brief disconnects to recover.
const MAX_QUEUED_UPLOAD_ATTEMPTS = 5;

interface ThreadOutboxRetry {
  readonly attempt: number;
  readonly notBefore: number;
  readonly timer: ReturnType<typeof setTimeout>;
}

interface ThreadDispatch {
  readonly messageId: MessageId;
  started: boolean;
  retiring: boolean;
}

/** Delivers one message per thread as inputs change or a retry backoff expires. */
export function createThreadOutboxDelivery(): {
  readonly drain: () => void;
  readonly dispose: () => void;
} {
  let disposed = false;
  const dispatchingThreads = new Map<string, ThreadDispatch>();
  const markSending = (message: QueuedThreadMessage) => {
    const dispatch = dispatchingThreads.get(
      scopedThreadKey(message.environmentId, message.threadId),
    );
    if (dispatch?.messageId === message.messageId) dispatch.started = true;
  };
  const retries = new Map<MessageId, ThreadOutboxRetry>();
  const uploadFailures = new Map<MessageId, number>();
  const exhaustedUploads = new Set<MessageId>();
  const connectionStates = new Map<string, string>();
  // Existing-thread turns the server accepted but whose outbox removal has
  // not landed; the next pass retries only the removal, never the send.
  const acknowledgedExistingThreadMessageIds = new Set<MessageId>();
  const launchedCreations = new Map<
    MessageId,
    { readonly revision: number; readonly workspace: QueuedThreadCreation }
  >();
  // Targets the shell may have left out hold their thread family until they leave the queue, so
  // the row stays readable through dispatch.
  const familyMounts = new Map<MessageId, () => void>();
  const blockedRecoveries = new Map<
    MessageId,
    { readonly message: QueuedThreadMessage; readonly unsubscribe: () => void }
  >();

  const retryNotBefore = (messageId: MessageId): number => retries.get(messageId)?.notBefore ?? 0;

  const scheduleRetry = (messageId: MessageId): void => {
    if (disposed || exhaustedUploads.has(messageId)) return;
    const queued = Object.values(
      appAtomRegistry.get(threadOutboxManager.queuedMessagesByThreadKeyAtom),
    ).some((messages) => messages.some((message) => message.messageId === messageId));
    if (!queued) {
      clearRetry(messageId);
      return;
    }
    const previous = retries.get(messageId);
    if (previous !== undefined) clearTimeout(previous.timer);
    const attempt = (previous?.attempt ?? 0) + 1;
    const delayMs = threadOutboxRetryDelayMs(attempt);
    retries.set(messageId, {
      attempt,
      notBefore: Date.now() + delayMs,
      timer: setTimeout(drain, delayMs),
    });
    setQueuedMessageRetrying(messageId, true);
  };

  const clearRetry = (messageId: MessageId): void => {
    setQueuedMessageWaitReason(messageId, null);
    uploadFailures.delete(messageId);
    exhaustedUploads.delete(messageId);
    const retry = retries.get(messageId);
    if (retry !== undefined) clearTimeout(retry.timer);
    retries.delete(messageId);
    setQueuedMessageRetrying(messageId, false);
  };

  // A delivery that throws backs off like any failure. Releasing the slot
  // without a retry would re-run the drain straight into the same message.
  const settle = (threadKey: string, messageId: MessageId, delivery: Promise<boolean>): void => {
    const dispatch = dispatchingThreads.get(threadKey);
    void delivery
      .then(
        (sent) => {
          if (dispatchingThreads.get(threadKey) !== dispatch || dispatch?.retiring) return;
          if (!sent) return scheduleRetry(messageId);
          const queued = Object.values(
            appAtomRegistry.get(threadOutboxManager.queuedMessagesByThreadKeyAtom),
          ).some((messages) => messages.some((message) => message.messageId === messageId));
          const outcome = queued ? "deferred" : "delivered";
          if (outcome === "delivered") clearRetry(messageId);
        },
        (error: unknown) => {
          if (dispatchingThreads.get(threadKey) !== dispatch || dispatch?.retiring) return;
          console.warn("[thread-outbox] queued message delivery threw", { messageId, error });
          scheduleRetry(messageId);
        },
      )
      .finally(() => {
        if (dispatchingThreads.get(threadKey) !== dispatch) return;
        dispatchingThreads.delete(threadKey);
        finishDispatchingQueuedMessage(messageId);
        drain();
      });
  };

  // An over-cap draft blocks recovery until the user changes its attachments;
  // parking on the draft avoids hammering the restore with backoff retries.
  const restoreQueuedMessage = async (
    queuedMessage: QueuedThreadMessage,
    message: string,
  ): Promise<boolean> => {
    const result = await restoreRejectedQueuedMessage(queuedMessage, message);
    if (result !== "blocked") {
      return result !== "retry";
    }
    if (disposed || blockedRecoveries.has(queuedMessage.messageId)) {
      return true;
    }
    const draftKey = recoveryDraftKey(queuedMessage);
    const editorDraftKey = queuedMessage.creation
      ? `pending-task:${queuedMessage.messageId}`
      : null;
    const currentDrafts = appAtomRegistry.get(composerDraftsAtom);
    const blockedAttachments = currentDrafts[draftKey]?.attachments;
    const editorAttachments =
      editorDraftKey === null ? undefined : currentDrafts[editorDraftKey]?.attachments;
    const unsubscribe = appAtomRegistry.subscribe(composerDraftsAtom, (drafts) => {
      if (
        drafts[draftKey]?.attachments === blockedAttachments &&
        (editorDraftKey === null || drafts[editorDraftKey]?.attachments === editorAttachments)
      ) {
        return;
      }
      const active = blockedRecoveries.get(queuedMessage.messageId);
      if (!active) {
        return;
      }
      blockedRecoveries.delete(queuedMessage.messageId);
      active.unsubscribe();
      drain();
    });
    blockedRecoveries.set(queuedMessage.messageId, { message: queuedMessage, unsubscribe });
    return true;
  };

  // Disconnect clears operate scope before an in-flight command can report a lost receipt.
  // Park uncertain/conflicted attempts first. Only definite failures can wait for a new grant.
  const sendQueuedMessage = async (
    queuedMessage: QueuedThreadMessage,
    thread: EnvironmentThreadShell,
  ): Promise<boolean> => {
    const hasAccess = () =>
      readEnvironmentScope(queuedMessage.environmentId, AuthOrchestrationOperateScope);
    if (!hasAccess()) return true;
    const serverConfig = appAtomRegistry.get(
      serverEnvironment.configValueAtom(queuedMessage.environmentId),
    );
    if (!serverConfig) return false;
    const settings = resolveQueuedThreadSettings(queuedMessage, thread, serverConfig.providers);
    if (isModelSelectionUnavailable(serverConfig, settings.modelSelection, thread.projectId)) {
      const { title, detail } = describeUnavailableModelSelection(
        serverConfig,
        settings.modelSelection,
        thread.projectId,
      );
      return restoreQueuedMessage(queuedMessage, `${title}. ${detail}`);
    }

    if (settings.runtimeMode !== thread.runtimeMode) {
      if (!hasAccess()) return true;
      const runtimeResult = await runDeliveryCommand(threadEnvironment.setRuntimeMode, {
        environmentId: queuedMessage.environmentId,
        input: {
          commandId: settingsCommandId(queuedMessage, "runtime-mode"),
          threadId: queuedMessage.threadId,
          runtimeMode: settings.runtimeMode,
          createdAt: queuedMessage.createdAt,
        },
      });
      if (AsyncResult.isFailure(runtimeResult)) {
        reportCommandFailure(queuedMessage, runtimeResult, "settings-sync");
        setQueuedMessageWaitReason(queuedMessage.messageId, settingsRefusalReason(runtimeResult));
        return false;
      }
    }

    if (
      queuedMessage.interactionMode !== undefined &&
      providerOffersPlan(
        serverConfig.providers.find((provider) => provider.instanceId === settings.modelSelection.instanceId),
      ) &&
      settings.interactionMode !== thread.interactionMode
    ) {
      if (!hasAccess()) return true;
      const interactionResult = await runDeliveryCommand(threadEnvironment.setInteractionMode, {
        environmentId: queuedMessage.environmentId,
        input: {
          commandId: settingsCommandId(queuedMessage, "interaction-mode"),
          threadId: queuedMessage.threadId,
          interactionMode: settings.interactionMode,
          createdAt: queuedMessage.createdAt,
        },
      });
      if (AsyncResult.isFailure(interactionResult)) {
        reportCommandFailure(queuedMessage, interactionResult, "settings-sync");
        setQueuedMessageWaitReason(
          queuedMessage.messageId,
          interactionModeRefusalReason(
            interactionResult,
            serverConfig.environment?.label ?? queuedMessage.environmentId,
            settings.interactionMode,
          ),
        );
        return false;
      }
    }

    let prepared: PreparedTurnAttachments;
    let persistedMessage: QueuedThreadMessage;
    let deliveryRevision: number;
    if (!hasAccess()) return true;
    const uploadRevision = threadOutboxRevision(queuedMessage.messageId);
    try {
      const preparedResult = await prepareQueuedMessageAttachments(
        queuedMessage,
        serverConfig.environment.capabilities.attachmentUploads === true,
      );
      if (preparedResult.status === "abandoned") {
        return true;
      }
      prepared = preparedResult.prepared;
      persistedMessage = preparedResult.persistedMessage;
      deliveryRevision = preparedResult.deliveryRevision;
      if (appAtomRegistry.get(editingQueuedMessageIdsAtom)[queuedMessage.messageId]) {
        await preserveUploadedAttachmentsForEditor(queuedMessage, preparedResult.persistedMessage);
        return true;
      }
    } catch (error) {
      if (!hasAccess() || !isQueuedMessagePayloadCurrent(queuedMessage, uploadRevision))
        return true;
      logThreadOutboxUploadFailure(queuedMessage, error);
      if (!shouldRetryThreadOutboxDelivery(error)) {
        return restoreQueuedMessage(
          queuedMessage,
          error instanceof Error ? error.message : "An attachment could not upload.",
        );
      }
      const failures = (uploadFailures.get(queuedMessage.messageId) ?? 0) + 1;
      uploadFailures.set(queuedMessage.messageId, failures);
      if (failures >= MAX_QUEUED_UPLOAD_ATTEMPTS) {
        exhaustedUploads.add(queuedMessage.messageId);
        setQueuedMessageRetrying(queuedMessage.messageId, true);
        setQueuedMessageWaitReason(queuedMessage.messageId, UPLOAD_RETRY_EXHAUSTED_REASON);
      }
      return false;
    }
    if (!isQueuedMessagePayloadCurrent(persistedMessage, deliveryRevision)) {
      return true;
    }
    const currentConfig = appAtomRegistry.get(
      serverEnvironment.configValueAtom(queuedMessage.environmentId),
    );
    if (!currentConfig) return false;
    if (isModelSelectionUnavailable(currentConfig, settings.modelSelection, thread.projectId)) {
      const { title, detail } = describeUnavailableModelSelection(
        currentConfig,
        settings.modelSelection,
        thread.projectId,
      );
      return restoreQueuedMessage(persistedMessage, `${title}. ${detail}`);
    }
    const sendSettings = resolveQueuedThreadSettings(
      queuedMessage,
      settings,
      currentConfig.providers,
    );
    // Even a worker-looking shell can be replaced during upload or compaction.
    // startTurn checks the live card, but must use the original reading if it is a chat.
    const queuedBotChat = {
      owner: queuedMessage.poolOwnerAtEnqueue,
      botSession: queuedMessage.botSession === true || thread.source?.botSession === true,
    };
    if (queuedMessage.compactBeforeSend === true) {
      if (!hasAccess()) return true;
      markSending(queuedMessage);
      const compactionResult = await runDeliveryCommand(threadEnvironment.startTurn, {
        environmentId: queuedMessage.environmentId,
        queuedBotChat,
        input: {
          commandId: settingsCommandId(queuedMessage, "compact"),
          creationSource: "mobile",
          threadId: queuedMessage.threadId,
          message: {
            messageId: MessageId.make(`${queuedMessage.messageId}:compact`),
            role: "user",
            text: "/compact",
            attachments: [],
            idleCompaction: "onReturn",
          },
          modelSelection: sendSettings.modelSelection,
          runtimeMode: sendSettings.runtimeMode,
          interactionMode: sendSettings.interactionMode,
          createdAt: queuedMessage.createdAt,
          dispatchMode: "queue",
          resendAfterSocketLoss: false,
        },
      });
      const compactionFailure = reportCommandFailure(queuedMessage, compactionResult, "start-turn");
      if (compactionFailure?.action === "uncertain")
        return parkUncertainQueuedMessage(persistedMessage.messageId);
      if (compactionFailure && compactionFailure.action !== "conflict" && !hasAccess()) return true;
      if (compactionFailure?.action === "retry") return false;
      if (compactionFailure?.action === "conflict") {
        await markOutboxMessageConflict(
          persistedMessage.messageId,
          compactionFailure.message,
          compactionFailure.code,
        );
        clearRetry(persistedMessage.messageId);
        return true;
      }
      if (compactionFailure?.action === "restore")
        return restoreQueuedMessage(persistedMessage, compactionFailure.message);
      if (!isQueuedMessagePayloadCurrent(persistedMessage, deliveryRevision)) return true;
    }
    if (!hasAccess()) return true;
    markSending(queuedMessage);
    const deliveryResult = await runDeliveryCommand(threadEnvironment.startTurn, {
      environmentId: queuedMessage.environmentId,
      queuedBotChat,
      input: {
        commandId: queuedMessage.commandId,
        creationSource: "mobile",
        threadId: queuedMessage.threadId,
        message: {
          messageId: queuedMessage.messageId,
          role: "user",
          ...serializeComposerMessageForServer(
            queuedMessage.text,
            uploadedComposerContext(
              queuedMessage.context,
              queuedMessage.attachments,
              prepared.attachments,
            ),
            currentConfig.environment.capabilities.inlineMessageContext === true,
          ),
          attachments: prepared.attachments,
        },
        modelSelection: sendSettings.modelSelection,
        titleSeed: deriveThreadTitleSeed({
          text: queuedMessage.text,
          attachments: queuedMessage.attachments,
        }),
        runtimeMode: sendSettings.runtimeMode,
        interactionMode: sendSettings.interactionMode,
        createdAt: queuedMessage.createdAt,
        dispatchMode: queuedMessage.dispatchMode ?? "start",
        resendAfterSocketLoss: false,
      },
    });
    const failure = reportCommandFailure(queuedMessage, deliveryResult, "start-turn");
    if (failure?.action === "uncertain") return parkUncertainQueuedMessage(persistedMessage.messageId);
    if (failure && failure.action !== "conflict" && !hasAccess()) return true;
    if (failure?.action === "retry") return false;
    if (failure?.action === "conflict") {
      await markOutboxMessageConflict(persistedMessage.messageId, failure.message, failure.code);
      clearRetry(persistedMessage.messageId);
      return true;
    }
    if (failure?.action === "restore") return restoreQueuedMessage(persistedMessage, failure.message);
    acknowledgedExistingThreadMessageIds.add(persistedMessage.messageId);
    const delivered =
      (await completeQueuedMessageDelivery(
        persistedMessage,
        deliveryRevision,
        AsyncResult.isSuccess(deliveryResult) ? deliveryResult.value.sequence : undefined,
      )) === "removed";
    if (delivered) {
      acknowledgedExistingThreadMessageIds.delete(persistedMessage.messageId);
    }
    return delivered;
  };

  const sendQueuedCreation = async (
    queuedMessage: QueuedThreadMessage,
    creation: QueuedThreadCreation,
    projectCwd: string,
  ): Promise<boolean> => {
    const hasAccess = () =>
      readEnvironmentScope(queuedMessage.environmentId, AuthOrchestrationOperateScope);
    if (!hasAccess()) return true;
    const modelSelection = queuedMessage.modelSelection;
    if (modelSelection === undefined) {
      return false;
    }
    const serverConfig = appAtomRegistry.get(
      serverEnvironment.configValueAtom(queuedMessage.environmentId),
    );
    if (!serverConfig) return false;
    const settings = resolveQueuedThreadSettings(
      queuedMessage,
      {
        modelSelection,
        runtimeMode: DEFAULT_RUNTIME_MODE,
        interactionMode: DEFAULT_PROVIDER_INTERACTION_MODE,
      },
      serverConfig.providers,
    );
    if (isModelSelectionUnavailable(serverConfig, settings.modelSelection, creation.projectId)) {
      const { title, detail } = describeUnavailableModelSelection(
        serverConfig,
        settings.modelSelection,
        creation.projectId,
      );
      return restoreQueuedMessage(queuedMessage, `${title}. ${detail}`);
    }
    let prepared: PreparedTurnAttachments;
    let persistedMessage: QueuedThreadMessage;
    let deliveryRevision: number;
    const uploadRevision = threadOutboxRevision(queuedMessage.messageId);
    try {
      const preparedResult = await prepareQueuedMessageAttachments(
        queuedMessage,
        serverConfig.environment.capabilities.attachmentUploads === true,
      );
      if (preparedResult.status === "abandoned") {
        return true;
      }
      prepared = preparedResult.prepared;
      persistedMessage = preparedResult.persistedMessage;
      deliveryRevision = preparedResult.deliveryRevision;
      if (appAtomRegistry.get(editingQueuedMessageIdsAtom)[queuedMessage.messageId]) {
        await preserveUploadedAttachmentsForEditor(queuedMessage, preparedResult.persistedMessage);
        return true;
      }
    } catch (error) {
      if (!hasAccess() || !isQueuedMessagePayloadCurrent(queuedMessage, uploadRevision))
        return true;
      logThreadOutboxUploadFailure(queuedMessage, error);
      if (!shouldRetryThreadOutboxDelivery(error)) {
        return restoreQueuedMessage(
          queuedMessage,
          error instanceof Error ? error.message : "An attachment could not upload.",
        );
      }
      const failures = (uploadFailures.get(queuedMessage.messageId) ?? 0) + 1;
      uploadFailures.set(queuedMessage.messageId, failures);
      if (failures >= MAX_QUEUED_UPLOAD_ATTEMPTS) {
        exhaustedUploads.add(queuedMessage.messageId);
        setQueuedMessageRetrying(queuedMessage.messageId, true);
        setQueuedMessageWaitReason(queuedMessage.messageId, UPLOAD_RETRY_EXHAUSTED_REASON);
      }
      return false;
    }
    if (!isQueuedMessagePayloadCurrent(persistedMessage, deliveryRevision)) {
      return true;
    }
    const currentConfig = appAtomRegistry.get(
      serverEnvironment.configValueAtom(queuedMessage.environmentId),
    );
    if (!currentConfig) return false;
    if (isModelSelectionUnavailable(currentConfig, settings.modelSelection, creation.projectId)) {
      const { title, detail } = describeUnavailableModelSelection(
        currentConfig,
        settings.modelSelection,
        creation.projectId,
      );
      return restoreQueuedMessage(persistedMessage, `${title}. ${detail}`);
    }
    const sendSettings = resolveQueuedThreadSettings(
      queuedMessage,
      settings,
      currentConfig.providers,
    );
    if (!hasAccess()) return true;
    let workspace = creation;
    const launched = launchedCreations.get(persistedMessage.messageId);
    if (launched?.revision === deliveryRevision) {
      workspace = launched.workspace;
    } else if (creation.pullRequestReference) {
      const checkout = await runDeliveryCommand(gitEnvironment.preparePullRequestThread, {
        environmentId: queuedMessage.environmentId,
        input: { cwd: projectCwd, reference: creation.pullRequestReference, mode: "worktree" },
      });
      if (!isQueuedMessagePayloadCurrent(persistedMessage, deliveryRevision) || !hasAccess())
        return true;
      const failure = reportCommandFailure(queuedMessage, checkout, "start-turn");
      if (failure?.action === "retry") return false;
      if (failure?.action === "restore")
        return restoreQueuedMessage(persistedMessage, failure.message);
      if (!AsyncResult.isSuccess(checkout)) return false;
      if (!checkout.value.worktreePath || !checkout.value.isOnPullRequestHead) {
        return restoreQueuedMessage(
          persistedMessage,
          "The PR worktree could not advance to the latest commit. Your message is back in the draft.",
        );
      }
      workspace = {
        ...creation,
        workspaceMode: "local",
        branch: checkout.value.branch,
        worktreePath: checkout.value.worktreePath,
        startFromOrigin: false,
      };
    }
    launchedCreations.set(persistedMessage.messageId, { revision: deliveryRevision, workspace });
    markSending(queuedMessage);
    const deliveryResult = await runDeliveryCommand(threadEnvironment.startTurn, {
      environmentId: queuedMessage.environmentId,
      input: {
        resendAfterSocketLoss: false,
        ...buildProjectThreadStartTurnInput({
          projectId: creation.projectId,
          projectCwd,
          threadId: queuedMessage.threadId,
          commandId: queuedMessage.commandId,
          messageId: queuedMessage.messageId,
          createdAt: queuedMessage.createdAt,
          titleText: queuedMessage.text,
          ...serializeComposerMessageForServer(
            queuedMessage.text.trim(),
            uploadedComposerContext(
              queuedMessage.context,
              queuedMessage.attachments,
              prepared.attachments,
            ),
            currentConfig.environment.capabilities.inlineMessageContext === true,
          ),
          uploadedAttachments: prepared.attachments,
          modelSelection: sendSettings.modelSelection,
          runtimeMode: sendSettings.runtimeMode,
          interactionMode: sendSettings.interactionMode,
          workspaceMode: workspace.workspaceMode,
          branch: workspace.branch,
          worktreePath: workspace.worktreePath,
          startFromOrigin: workspace.startFromOrigin ?? false,
          worktreeBranchName: queuedWorktreeBranchName(queuedMessage.commandId),
        }),
      },
    });
    const failure = reportCommandFailure(queuedMessage, deliveryResult, "start-turn");
    if (failure?.action === "uncertain") return parkUncertainQueuedMessage(persistedMessage.messageId);
    if (failure && failure.action !== "conflict" && !hasAccess()) return true;
    if (failure?.action === "retry") return false;
    if (failure?.action === "conflict") {
      await markOutboxMessageConflict(persistedMessage.messageId, failure.message, failure.code);
      clearRetry(persistedMessage.messageId);
      return true;
    }
    if (failure?.action === "restore") return restoreQueuedMessage(persistedMessage, failure.message);
    const resolvedThreadId =
      AsyncResult.isSuccess(deliveryResult) &&
      "threadId" in deliveryResult.value &&
      deliveryResult.value.threadId
        ? deliveryResult.value.threadId
        : undefined;
    if (AsyncResult.isSuccess(deliveryResult) && creation.primaryHost) {
      rememberExecutionMachine(creation.primaryHost, queuedMessage.environmentId);
    }
    await finalizeCreationDelivery({
      persistedMessage,
      ...(resolvedThreadId !== undefined ? { resolvedThreadId } : {}),
    });
    const outcome = await completeQueuedMessageDelivery(
      persistedMessage,
      deliveryRevision,
      AsyncResult.isSuccess(deliveryResult) ? deliveryResult.value.sequence : undefined,
      resolvedThreadId,
    );
    if (outcome === "edited") {
      if (appAtomRegistry.get(editingQueuedMessageIdsAtom)[queuedMessage.messageId]) {
        return true;
      }
      return recoverEditedCreationAfterDelivery(persistedMessage, resolvedThreadId);
    }
    return outcome === "removed";
  };

  // A pass writes atoms the pass reads (family mounts, the dispatch slot), and the registry
  // notifies subscribers synchronously, so drain() can be called from inside a pass. That call
  // only asks for another pass; a nested pass would decide from inputs the outer one is still
  // acting on and could start a second delivery.
  let draining = false;
  let drainRequested = false;
  function drain(): void {
    if (disposed) return;
    if (draining) {
      drainRequested = true;
      return;
    }
    draining = true;
    try {
      do {
        if (disposed) return;
        drainRequested = false;
        drainPass();
      } while (drainRequested);
    } finally {
      draining = false;
    }
  }

  function drainPass(): void {
    const {
      editingQueuedMessageIds,
      queuedMessagesByThreadKey,
      creationOutcomes,
      shellStatuses,
      threads,
      projects,
      serverConfigs,
      connectedEnvironments,
      operableEnvironments,
    } = appAtomRegistry.get(deliveryInputsAtom);
    const queuedMessageIds = new Set(
      Object.values(queuedMessagesByThreadKey)
        .flat()
        .map((message) => message.messageId),
    );
    for (const messageId of new Set([...retries.keys(), ...uploadFailures.keys()])) {
      if (!queuedMessageIds.has(messageId)) clearRetry(messageId);
    }
    pruneUncertainQueuedMessages(queuedMessageIds);
    const uncertainMessageIds = appAtomRegistry.get(uncertainQueuedMessageIdsAtom);
    const reconnected = new Set<string>();
    const currentEnvironmentIds = new Set<string>(
      connectedEnvironments.map((environment) => environment.environmentId),
    );
    for (const environmentId of connectionStates.keys()) {
      if (!currentEnvironmentIds.has(environmentId)) connectionStates.delete(environmentId);
    }
    for (const environment of connectedEnvironments) {
      const previous = connectionStates.get(environment.environmentId);
      if (
        previous !== undefined &&
        previous !== "connected" &&
        environment.connectionState === "connected"
      ) {
        reconnected.add(environment.environmentId);
      }
      connectionStates.set(environment.environmentId, environment.connectionState);
    }
    for (const message of Object.values(queuedMessagesByThreadKey).flat()) {
      if (reconnected.has(message.environmentId)) clearRetry(message.messageId);
    }
    for (const [threadKey, dispatch] of dispatchingThreads) {
      if (
        !queuedMessagesByThreadKey[threadKey]?.some(
          (message) => message.messageId === dispatch.messageId,
        )
      ) {
        if (dispatch.started) {
          dispatch.retiring = true;
          continue;
        }
        dispatchingThreads.delete(threadKey);
        finishDispatchingQueuedMessage(dispatch.messageId);
      }
    }

    for (const messageId of acknowledgedExistingThreadMessageIds) {
      if (!queuedMessageIds.has(messageId)) {
        acknowledgedExistingThreadMessageIds.delete(messageId);
      }
    }
    for (const messageId of launchedCreations.keys()) {
      if (!queuedMessageIds.has(messageId)) launchedCreations.delete(messageId);
    }
    for (const [messageId, release] of familyMounts) {
      if (!queuedMessageIds.has(messageId)) {
        release();
        familyMounts.delete(messageId);
      }
    }

    for (const [threadKey, queuedMessages] of Object.entries(queuedMessagesByThreadKey)) {
      if (dispatchingThreads.has(threadKey)) continue;
      const nextQueuedMessage = queuedMessages[0];
      if (!nextQueuedMessage) {
        continue;
      }
      const messageId = nextQueuedMessage.messageId;
      if (
        exhaustedUploads.has(messageId) ||
        uncertainMessageIds[messageId] === true ||
        isQueuedMessageInConflict(nextQueuedMessage)
      )
        continue;
      if (
        nextQueuedMessage.creation === undefined &&
        acknowledgedExistingThreadMessageIds.has(messageId)
      ) {
        if (retryNotBefore(messageId) > Date.now()) {
          continue;
        }
        dispatchingThreads.set(threadKey, { messageId, started: false, retiring: false });
        beginDispatchingQueuedMessage(messageId);
        settle(
          threadKey,
          messageId,
          removeAcknowledgedExistingThreadMessage(
            nextQueuedMessage,
            acknowledgedExistingThreadMessageIds,
          ),
        );
        continue;
      }
      if (editingQueuedMessageIds[messageId]) {
        continue;
      }
      const blockedRecovery = blockedRecoveries.get(messageId);
      if (blockedRecovery) {
        if (blockedRecovery.message === nextQueuedMessage) {
          continue;
        }
        blockedRecoveries.delete(messageId);
        blockedRecovery.unsubscribe();
      }
      if (retryNotBefore(messageId) > Date.now()) {
        continue;
      }

      if (
        queuedAttachmentsStillUploading({
          environmentId: nextQueuedMessage.environmentId,
          attachments: nextQueuedMessage.attachments,
          states: appAtomRegistry.get(composerAttachmentUploadsAtom),
        })
      )
        continue;

      let thread = findThread(threads, nextQueuedMessage);
      if (thread && scopedThreadKey(thread.environmentId, thread.id) !== threadKey) {
        continue;
      }

      const creation = nextQueuedMessage.creation;
      const environment = connectedEnvironments.find(
        (candidate) => candidate.environmentId === nextQueuedMessage.environmentId,
      );
      const shellStatus = shellStatuses.get(nextQueuedMessage.environmentId) ?? "empty";
      const serverConfig = serverConfigs.get(nextQueuedMessage.environmentId);
      let familyRead: ThreadFamilyRead | undefined;
      if (
        thread === undefined &&
        creation === undefined &&
        serverConfig?.shellThreadFamilies === true
      ) {
        // The family keeps the row readable through dispatch once it loads; the current shell
        // generation's read decides whether the thread is gone.
        if (!familyMounts.has(nextQueuedMessage.messageId)) {
          familyMounts.set(
            nextQueuedMessage.messageId,
            threadFamilies.mount(
              appAtomRegistry,
              nextQueuedMessage.environmentId,
              nextQueuedMessage.threadId,
            ),
          );
        }
        familyRead = threadFamilyRead(
          appAtomRegistry.get(
            threadFamilies.familyAtom(nextQueuedMessage.environmentId, nextQueuedMessage.threadId),
          ),
        );
        if (familyRead === "settled") {
          // The rows read at the start of this pass can lag the family that just settled;
          // decide from the merged rows as they are now.
          thread = findThread(
            appAtomRegistry.get(environmentThreadShells.threadShellsAtom),
            nextQueuedMessage,
          );
        } else if (familyRead === "failed") {
          threadFamilies.refresh(
            appAtomRegistry,
            nextQueuedMessage.environmentId,
            nextQueuedMessage.threadId,
          );
        }
      }
      const resendLaunch =
        creation !== undefined &&
        launchedCreations.get(messageId)?.revision === threadOutboxRevision(messageId);
      const creationPendingShell = creationOutcomes[threadKey]?.kind === "delivered";
      const deliveryAction = resolveThreadOutboxDeliveryAction({
        isCreation: creation !== undefined,
        threadExists: thread !== undefined && !resendLaunch,
        shellStatus,
        environmentConnected: environment?.connectionState === "connected",
        threadBusy: threadRuntimeIsActive(thread?.runtime),
        ...(familyRead === undefined ? {} : { familyRead }),
        creationPendingShell,
      });
      if (
        deliveryAction === "wait" &&
        shellStatus === "live" &&
        familyRead !== undefined &&
        familyRead !== "settled"
      ) {
        // An empty family read changes no merged row, so nothing else would wake the drain.
        scheduleRetry(messageId);
        continue;
      }
      if (deliveryAction === "send" && !operableEnvironments.has(nextQueuedMessage.environmentId)) {
        continue;
      }
      const dispatchStep = resolveThreadOutboxDispatchStep({
        deliveryAction,
        fileAttachments: nextQueuedMessage.attachments.filter(
          (attachment) => attachment.type === "file",
        ),
        serverConfig: serverConfig
          ? {
              maxFileUploadBytes:
                serverConfig.environment.capabilities.fileAttachments?.maxUploadBytes,
            }
          : null,
      });
      if (dispatchStep.step === "wait") {
        continue;
      }
      if (dispatchStep.step === "retry") {
        scheduleRetry(messageId);
        continue;
      }
      if (dispatchStep.step === "restore") {
        const attachmentError = dispatchStep.reason;
        dispatchingThreads.set(threadKey, { messageId, started: false, retiring: false });
        beginDispatchingQueuedMessage(messageId);
        settle(
          threadKey,
          messageId,
          confirmThreadOutboxMessageQueued(nextQueuedMessage).then((queued) =>
            !queued || appAtomRegistry.get(editingQueuedMessageIdsAtom)[messageId]
              ? true
              : restoreQueuedMessage(nextQueuedMessage, attachmentError),
          ),
        );
        continue;
      }
      const creationProjectCwd =
        creation !== undefined
          ? (findCreationProject(projects, nextQueuedMessage)?.workspaceRoot ??
            creation.projectCwd ??
            null)
          : null;
      if (deliveryAction === "send" && creation !== undefined) {
        if (!isQueuedThreadCreationSendable(nextQueuedMessage)) {
          continue;
        }
        if (creationProjectCwd === null && shellStatus !== "live") {
          continue;
        }
      }

      dispatchingThreads.set(threadKey, { messageId, started: false, retiring: false });
      beginDispatchingQueuedMessage(messageId);
      const removeQueuedMessage = (warning: string) =>
        removeThreadOutboxMessage(nextQueuedMessage).then(
          () => true,
          (error) => {
            console.warn(warning, {
              environmentId: nextQueuedMessage.environmentId,
              threadId: nextQueuedMessage.threadId,
              messageId,
              error,
            });
            return false;
          },
        );
      // Confirm durability before sending; optimistic enqueue can still roll back on write failure.
      const delivery = confirmThreadOutboxMessageQueued(nextQueuedMessage).then((queued) => {
        if (!queued) {
          return true;
        }
        // Re-check editor ownership after confirmation; return true to defer without failure backoff.
        if (appAtomRegistry.get(editingQueuedMessageIdsAtom)[messageId]) {
          return true;
        }
        if (deliveryAction === "send") {
          const liveThread = findThread(
            appAtomRegistry.get(environmentThreadShells.threadShellsAtom),
            nextQueuedMessage,
          );
          const liveDeliveryAction = resolveThreadOutboxDeliveryAction({
            isCreation: creation !== undefined,
            threadExists: liveThread !== undefined && !resendLaunch,
            shellStatus,
            environmentConnected: environment?.connectionState === "connected",
            threadBusy: threadRuntimeIsActive(liveThread?.runtime),
          });
          if (liveDeliveryAction !== "send") {
            return true;
          }
        }
        if (deliveryAction === "remove" && (nextQueuedMessage.botSession || nextQueuedMessage.classificationUnknown)) {
          return restoreQueuedMessage(nextQueuedMessage, BOT_CHAT_UNAVAILABLE);
        }
        return deliveryAction === "remove"
          ? creation !== undefined
            ? // After restart, always recover delivered creations; lost in-memory state cannot distinguish edits from duplicate payloads.
              recoverEditedCreationAfterDelivery(nextQueuedMessage)
            : removeQueuedMessage("[thread-outbox] failed to remove message for a missing thread")
          : creation !== undefined
            ? creationProjectCwd !== null
              ? sendQueuedCreation(nextQueuedMessage, creation, creationProjectCwd)
              : removeQueuedMessage("[thread-outbox] dropped pending task for a missing project")
            : thread !== undefined
              ? sendQueuedMessage(nextQueuedMessage, thread)
              : Promise.resolve(false);
      });
      settle(threadKey, messageId, delivery);
    }
  }

  const stopRetryRequests = appAtomRegistry.subscribe(queuedMessageRetryRequestAtom, (request) => {
    if (request === null) return;
    clearRetry(request.messageId);
    drain();
  });
  const stopDraining = appAtomRegistry.subscribe(deliveryInputsAtom, drain, { immediate: true });
  const stopCollectingOutcomes = appAtomRegistry.subscribe(
    settledCreationOutcomeKeysAtom,
    (threadKeys) => {
      for (const threadKey of threadKeys) clearPendingThreadCreationOutcome(threadKey);
    },
    { immediate: true },
  );

  return {
    drain,
    dispose: () => {
      disposed = true;
      stopDraining();
      stopRetryRequests();
      stopCollectingOutcomes();
      for (const { messageId } of dispatchingThreads.values())
        finishDispatchingQueuedMessage(messageId);
      dispatchingThreads.clear();
      for (const retry of retries.values()) clearTimeout(retry.timer);
      retries.clear();
      appAtomRegistry.set(retryingQueuedMessageIdsAtom, {});
      appAtomRegistry.set(queuedMessageWaitReasonsAtom, {});
      clearAllUncertainQueuedMessages();
      for (const blocked of blockedRecoveries.values()) blocked.unsubscribe();
      blockedRecoveries.clear();
      for (const release of familyMounts.values()) release();
      familyMounts.clear();
    },
  };
}

/** App-lifetime: loads the persisted outbox and delivers queued messages. */
export function installThreadOutboxDelivery(): () => void {
  let active = true;
  loadThreadOutbox(() => active);
  const delivery = createThreadOutboxDelivery();
  return () => {
    active = false;
    delivery.dispose();
  };
}
