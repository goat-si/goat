import * as Dialog from "../components/ui/Dialog";
import { useServerConfigs } from "./entities";
import {
  questionAttachmentDraftKey,
  questionAttachmentDraftPrefix,
  questionAttachmentPreparationAtom,
} from "./question-attachments";
import {
  clearComposerDraft,
  composerDraftsAtom,
  questionAttachmentDraftsAtom,
  schedulePersistComposerState,
} from "./use-composer-drafts";
import {
  returnUnsentAnswersToThreadDraft,
  setUserInputDraftCustomAnswer,
  setUserInputDraftOption,
  userInputDraftsByRequestKeyAtom,
} from "./user-input-drafts";
import {
  composerAttachmentUploadsAtom,
  composerAttachmentUploadBlockReason,
  composerAttachmentsStillUploading,
} from "./composer-attachment-uploads";
import { useAtomValue } from "@effect/atom-react";
import { isAtomCommandInterrupted, squashAtomCommandFailure } from "@goat2/client-runtime/state/runtime";
import { useCallback, useEffect, useRef, useState } from "react";

import {
  type EnvironmentId,
  type ProviderApprovalDecision,
  type RuntimeRequestId,
  type ThreadId,
} from "@goat2/contracts";
import {
  type PendingThreadRequests,
  type ThreadUserInputQuestion,
  onThreadRequestsResolved,
  pruneResolvedUserInputDrafts,
  resolvedQuestionDraftKeys,
  seedUserInputDraftAnswers,
  userInputDraftKey,
} from "@goat2/client-runtime/state/thread-requests";
import { AuthOrchestrationOperateScope } from "@goat2/contracts";

import { environmentThreadDetails, threadEnvironment } from "../state/threads";
import { buildPendingUserInputAnswers } from "../lib/threadActivity";
import { appAtomRegistry } from "./atom-registry";
import { useSelectedThreadPendingRequests } from "./use-thread-detail";
import { useThreadSelection } from "./use-thread-selection";
import { useAtomCommand } from "./use-atom-command";
import { readEnvironmentScope } from "./session";
import { canStartSideChat, questionDraftHasContent, sideChatAnswer } from "./answer-side-chat";
import { useSideChatCommand } from "../features/threads/useSideChatCommand";

const EMPTY_PENDING_REQUESTS: PendingThreadRequests = { approvals: [], userInputs: [] };

/** Drops a thread's answer and attachment drafts for every request outside `pendingRequestIds`. */
function pruneResolvedRequestDrafts(
  environmentId: EnvironmentId,
  threadId: ThreadId,
  pendingRequestIds: ReadonlyArray<RuntimeRequestId>,
): void {
  const drafts = appAtomRegistry.get(userInputDraftsByRequestKeyAtom);
  const prunedDrafts = pruneResolvedUserInputDrafts(
    drafts,
    environmentId,
    threadId,
    pendingRequestIds,
  );
  if (prunedDrafts !== drafts) appAtomRegistry.set(userInputDraftsByRequestKeyAtom, prunedDrafts);

  const prefix = questionAttachmentDraftPrefix(environmentId, threadId);
  const attachmentDrafts = appAtomRegistry.get(questionAttachmentDraftsAtom(prefix));
  const counts = { ...appAtomRegistry.get(questionAttachmentPreparationAtom) };
  let changed = false;
  for (const key of resolvedQuestionDraftKeys(
    new Set([...Object.keys(attachmentDrafts), ...Object.keys(counts)]),
    prefix,
    pendingRequestIds,
  )) {
    if (attachmentDrafts[key]) clearComposerDraft(key);
    if (key in counts) {
      delete counts[key];
      changed = true;
    }
  }
  if (changed) appAtomRegistry.set(questionAttachmentPreparationAtom, counts);
}

// Resolution can come from anywhere: another device, an interrupt, the turn
// ending, or a reload over drafts for requests that resolved meanwhile. Unsent
// answers move to the thread draft before their drafts are pruned.
onThreadRequestsResolved(({ environmentId, threadId, pendingRequestIds, unansweredRequestIds }) => {
  const drafts = appAtomRegistry.get(composerDraftsAtom);
  const next = returnUnsentAnswersToThreadDraft({
    drafts,
    answers: appAtomRegistry.get(userInputDraftsByRequestKeyAtom),
    environmentId,
    threadId,
    unansweredRequestIds,
  });
  if (next !== drafts) {
    appAtomRegistry.set(composerDraftsAtom, next);
    schedulePersistComposerState();
  }
  pruneResolvedRequestDrafts(environmentId, threadId, pendingRequestIds);
});

/**
 * Drops `answeredRequestId`'s drafts as soon as the server accepts the
 * response, before the projection push that resolves it lands.
 */
function collectAnsweredRequestDrafts(
  environmentId: EnvironmentId,
  threadId: ThreadId,
  answeredRequestId: RuntimeRequestId,
) {
  const current = appAtomRegistry.get(
    environmentThreadDetails.pendingRequestsAtom({ environmentId, threadId }),
  );
  // Missing detail is not resolution.
  if (current === null) return;
  pruneResolvedRequestDrafts(
    environmentId,
    threadId,
    [...current.approvals, ...current.userInputs]
      .map((request) => request.requestId)
      .filter((requestId) => requestId !== answeredRequestId),
  );
}

import {
  resolvePagedRequestSelection,
  stepPagedRequestId,
} from "./pending-request-pager";

export { resolvePagedRequestSelection, stepPagedRequestId };

export function useSelectedThreadRequests() {
  const respondToApproval = useAtomCommand(
    threadEnvironment.respondToApproval,
    "thread approval response",
  );
  const respondToUserInput = useAtomCommand(
    threadEnvironment.respondToUserInput,
    "thread user input response",
  );
  const dismissUserInput = useAtomCommand(
    threadEnvironment.dismissUserInput,
    "thread user input dismissal",
  );
  const { selectedThread: selectedThreadShell, selectedEnvironmentRuntime } = useThreadSelection();
  const sideChatCommand = useSideChatCommand();
  const pendingRequests = useSelectedThreadPendingRequests();
  const userInputDraftsByRequestKey = useAtomValue(userInputDraftsByRequestKeyAtom);
  const userInputResponsesInFlight = useRef(new Set<string>());
  const [respondingApprovalId, setRespondingApprovalId] = useState<RuntimeRequestId | null>(null);
  const [respondingUserInputId, setRespondingUserInputId] = useState<RuntimeRequestId | null>(null);
  const threadSelectionKey = selectedThreadShell
    ? `${selectedThreadShell.environmentId}:${selectedThreadShell.id}`
    : null;
  const [pagedApprovalSelection, setPagedApprovalSelection] = useState<{
    readonly threadKey: string | null;
    readonly requestId: RuntimeRequestId | null;
  }>({ threadKey: null, requestId: null });
  const [pagedUserInputSelection, setPagedUserInputSelection] = useState<{
    readonly threadKey: string | null;
    readonly requestId: RuntimeRequestId | null;
  }>({ threadKey: null, requestId: null });

  const activePendingApprovals = pendingRequests?.approvals ?? EMPTY_PENDING_REQUESTS.approvals;
  const selectedApprovalRequestId =
    pagedApprovalSelection.threadKey === threadSelectionKey
      ? pagedApprovalSelection.requestId
      : null;
  const approvalSelection = resolvePagedRequestSelection(
    activePendingApprovals,
    selectedApprovalRequestId,
  );
  const activePendingApproval = approvalSelection.activeItem;

  const activePendingUserInputs = pendingRequests?.userInputs ?? EMPTY_PENDING_REQUESTS.userInputs;
  const selectedUserInputRequestId =
    pagedUserInputSelection.threadKey === threadSelectionKey
      ? pagedUserInputSelection.requestId
      : null;
  const userInputSelection = resolvePagedRequestSelection(
    activePendingUserInputs,
    selectedUserInputRequestId,
  );
  const activePendingUserInput = userInputSelection.activeItem;

  const onSelectPrevApproval = useCallback(() => {
    const nextId = stepPagedRequestId(activePendingApprovals, selectedApprovalRequestId, -1);
    setPagedApprovalSelection({ threadKey: threadSelectionKey, requestId: nextId });
  }, [activePendingApprovals, selectedApprovalRequestId, threadSelectionKey]);

  const onSelectNextApproval = useCallback(() => {
    const nextId = stepPagedRequestId(activePendingApprovals, selectedApprovalRequestId, 1);
    setPagedApprovalSelection({ threadKey: threadSelectionKey, requestId: nextId });
  }, [activePendingApprovals, selectedApprovalRequestId, threadSelectionKey]);

  const onSelectPrevUserInput = useCallback(() => {
    const nextId = stepPagedRequestId(activePendingUserInputs, selectedUserInputRequestId, -1);
    setPagedUserInputSelection({ threadKey: threadSelectionKey, requestId: nextId });
  }, [activePendingUserInputs, selectedUserInputRequestId, threadSelectionKey]);

  const onSelectNextUserInput = useCallback(() => {
    const nextId = stepPagedRequestId(activePendingUserInputs, selectedUserInputRequestId, 1);
    setPagedUserInputSelection({ threadKey: threadSelectionKey, requestId: nextId });
  }, [activePendingUserInputs, selectedUserInputRequestId, threadSelectionKey]);
  useEffect(() => {
    // Answers held until the projection resolved their question are released here. A leftover
    // responding id is harmless: it is only compared with a question still pending.
    if (!selectedThreadShell || !pendingRequests) return;
    const prefix = questionAttachmentDraftPrefix(
      selectedThreadShell.environmentId,
      selectedThreadShell.id,
    );
    const held = new Set(
      pendingRequests.userInputs.map((request) =>
        questionAttachmentDraftKey(
          selectedThreadShell.environmentId,
          selectedThreadShell.id,
          request.requestId,
          "",
        ),
      ),
    );
    for (const key of userInputResponsesInFlight.current) {
      if (key.startsWith(prefix) && !held.has(key)) userInputResponsesInFlight.current.delete(key);
    }
  }, [pendingRequests, selectedThreadShell]);
  const questionServerConfigs = useServerConfigs();
  const attachmentDrafts = useAtomValue(
    questionAttachmentDraftsAtom(
      selectedThreadShell
        ? questionAttachmentDraftPrefix(selectedThreadShell.environmentId, selectedThreadShell.id)
        : "",
    ),
  );
  const preparationCounts = useAtomValue(questionAttachmentPreparationAtom);
  const uploadStates = useAtomValue(composerAttachmentUploadsAtom);
  // Suggested answers are shown until the user edits them; only edits are stored.
  const activePendingUserInputAnswerDrafts =
    activePendingUserInput && selectedThreadShell
      ? seedUserInputDraftAnswers(
          activePendingUserInput.questions,
          userInputDraftsByRequestKey[
            userInputDraftKey(
              selectedThreadShell.environmentId,
              selectedThreadShell.id,
              activePendingUserInput.requestId,
            )
          ] ?? {},
        )
      : {};
  const activePendingUserInputDrafts =
    activePendingUserInput && selectedThreadShell
      ? Object.fromEntries(
          activePendingUserInput.questions.map((question) => {
            const key = questionAttachmentDraftKey(
              selectedThreadShell.environmentId,
              selectedThreadShell.id,
              activePendingUserInput.requestId,
              question.id,
            );
            const attachments = attachmentDrafts[key]?.attachments ?? [];
            const uploadInput = {
              environmentId: selectedThreadShell.environmentId,
              attachments,
              serverConfig: questionServerConfigs.get(selectedThreadShell.environmentId) ?? null,
              states: uploadStates,
            };
            return [
              question.id,
              {
                ...activePendingUserInputAnswerDrafts[question.id],
                attachmentCount: attachments.length,
                attachmentsBlocked:
                  (attachments.length > 0 &&
                    questionServerConfigs.get(selectedThreadShell.environmentId)?.environment
                      .capabilities.questionAttachments !== true) ||
                  (preparationCounts[key] ?? 0) > 0 ||
                  composerAttachmentsStillUploading(uploadInput) ||
                  composerAttachmentUploadBlockReason({
                    ...uploadInput,
                    connected: true,
                  }) !== null,
              },
            ];
          }),
        )
      : {};
  const activePendingUserInputAnswers = activePendingUserInput
    ? buildPendingUserInputAnswers(activePendingUserInput.questions, activePendingUserInputDrafts)
    : null;

  const onSelectUserInputOption = useCallback(
    (requestId: RuntimeRequestId, question: ThreadUserInputQuestion, value: string) => {
      if (!selectedThreadShell) {
        return;
      }

      const requestKey = userInputDraftKey(
        selectedThreadShell.environmentId,
        selectedThreadShell.id,
        requestId,
      );
      setUserInputDraftOption(requestKey, question, value);
    },
    [selectedThreadShell],
  );

  const onChangeUserInputCustomAnswer = useCallback(
    (requestId: RuntimeRequestId, questionId: string, customAnswer: string) => {
      const question = activePendingUserInputs
        .find((request) => request.requestId === requestId)
        ?.questions.find((entry) => entry.id === questionId);
      if (!selectedThreadShell || !question) {
        return;
      }

      const requestKey = userInputDraftKey(
        selectedThreadShell.environmentId,
        selectedThreadShell.id,
        requestId,
      );
      setUserInputDraftCustomAnswer(requestKey, question, customAnswer);
    },
    [activePendingUserInputs, selectedThreadShell],
  );

  const onRespondToApproval = useCallback(
    async (requestId: RuntimeRequestId, decision: ProviderApprovalDecision, feedback?: string) => {
      if (
        !selectedThreadShell ||
        !readEnvironmentScope(selectedThreadShell.environmentId, AuthOrchestrationOperateScope)
      ) {
        return;
      }
      if (
        activePendingApprovals.find((approval) => approval.requestId === requestId)
          ?.responseCapability !== "live"
      ) {
        return;
      }

      setRespondingApprovalId(requestId);
      const result = await respondToApproval({
        environmentId: selectedThreadShell.environmentId,
        input: {
          threadId: selectedThreadShell.id,
          requestId,
          decision,
          ...(feedback === undefined ? {} : { feedback }),
        },
      });
      setRespondingApprovalId((current) => (current === requestId ? null : current));
      return result;
    },
    [activePendingApprovals, respondToApproval, selectedThreadShell],
  );

  const onSubmitUserInput = useCallback(async () => {
    if (
      !selectedThreadShell ||
      !activePendingUserInput ||
      activePendingUserInput.responseCapability === "not_resumable" ||
      !activePendingUserInputAnswers ||
      !readEnvironmentScope(selectedThreadShell.environmentId, AuthOrchestrationOperateScope)
    ) {
      return;
    }

    const questionKey = (questionId: string) =>
      questionAttachmentDraftKey(
        selectedThreadShell.environmentId,
        selectedThreadShell.id,
        activePendingUserInput.requestId,
        questionId,
      );
    const sideChat = sideChatAnswer({
      questions: activePendingUserInput.questions,
      customAnswer: (question) => activePendingUserInputAnswerDrafts[question.id]?.customAnswer,
      hasAttachmentsOrContext: (question) =>
        questionDraftHasContent(appAtomRegistry.get(composerDraftsAtom)[questionKey(question.id)]),
      sideChatAvailable: () => canStartSideChat(selectedThreadShell),
    });
    if (sideChat !== null) {
      // As in the composer: the question stays pending, and the command leaves the answer once
      // the side chat has started.
      await sideChatCommand({
        thread: selectedThreadShell,
        threadKey: questionKey(sideChat.question.id),
        text: `/side ${sideChat.prompt}`,
        hasAttachmentsOrContext: false,
        connected: selectedEnvironmentRuntime?.connectionState === "connected",
        onStarted: () =>
          setUserInputDraftCustomAnswer(
            userInputDraftKey(
              selectedThreadShell.environmentId,
              selectedThreadShell.id,
              activePendingUserInput.requestId,
            ),
            sideChat.question,
            "",
          ),
      });
      return;
    }

    const responseKey = questionAttachmentDraftKey(
      selectedThreadShell.environmentId,
      selectedThreadShell.id,
      activePendingUserInput.requestId,
      "",
    );
    if (userInputResponsesInFlight.current.has(responseKey)) return;
    const attachmentsByQuestionId = new Map<
      string,
      import("@goat2/contracts").UserInputAttachments[string]
    >();
    for (const question of activePendingUserInput.questions) {
      const key = questionAttachmentDraftKey(
        selectedThreadShell.environmentId,
        selectedThreadShell.id,
        activePendingUserInput.requestId,
        question.id,
      );
      if ((appAtomRegistry.get(questionAttachmentPreparationAtom)[key] ?? 0) > 0) return;
      const attachments = appAtomRegistry.get(composerDraftsAtom)[key]?.attachments ?? [];
      if (attachments.length === 0) continue;
      if (
        attachments.some(
          (attachment) =>
            !attachment.uploadedAttachmentId ||
            attachment.uploadEnvironmentId !== selectedThreadShell.environmentId,
        )
      ) {
        Dialog.alert(
          "Attachments are not ready",
          "Wait for uploads to finish, or retry failed uploads.",
        );
        return;
      }
      attachmentsByQuestionId.set(
        question.id,
        attachments.map((attachment) => ({
          type: attachment.type,
          id: attachment.uploadedAttachmentId!,
          name: attachment.name,
          mimeType: attachment.mimeType,
          sizeBytes: attachment.sizeBytes,
        })),
      );
    }
    userInputResponsesInFlight.current.add(responseKey);
    setRespondingUserInputId(activePendingUserInput.requestId);
    const result = await respondToUserInput({
      environmentId: selectedThreadShell.environmentId,
      input: {
        threadId: selectedThreadShell.id,
        requestId: activePendingUserInput.requestId,
        answers: activePendingUserInputAnswers,
        ...(attachmentsByQuestionId.size > 0
          ? { attachmentsByQuestionId: Object.fromEntries(attachmentsByQuestionId) }
          : {}),
      },
    });
    // An accepted answer keeps the question locked until the projection drops it. Unlocking on
    // the receipt let a second option pick send another answer that failed as already answered.
    if (result._tag === "Failure") {
      userInputResponsesInFlight.current.delete(responseKey);
      setRespondingUserInputId((current) =>
        current === activePendingUserInput.requestId ? null : current,
      );
      // The card discards the submit result, so show why the answer was not sent (for example,
      // a file attached to an answer that this host cannot carry).
      if (!isAtomCommandInterrupted(result)) {
        const error = squashAtomCommandFailure(result);
        Dialog.alert("Could not send answer", error instanceof Error ? error.message : "Try again.");
      }
    }
    return result;
  }, [
    activePendingUserInput,
    activePendingUserInputAnswers,
    activePendingUserInputAnswerDrafts,
    respondToUserInput,
    selectedThreadShell,
    selectedEnvironmentRuntime,
    sideChatCommand,
  ]);

  const onDismissUserInput = useCallback(async () => {
    if (
      !selectedThreadShell ||
      !activePendingUserInput ||
      !readEnvironmentScope(selectedThreadShell.environmentId, AuthOrchestrationOperateScope)
    ) {
      return;
    }

    setRespondingUserInputId(activePendingUserInput.requestId);
    const result = await dismissUserInput({
      environmentId: selectedThreadShell.environmentId,
      input: {
        threadId: selectedThreadShell.id,
        requestId: activePendingUserInput.requestId,
      },
    });
    setRespondingUserInputId((current) =>
      current === activePendingUserInput.requestId ? null : current,
    );
    if (result._tag === "Success") {
      collectAnsweredRequestDrafts(
        selectedThreadShell.environmentId,
        selectedThreadShell.id,
        activePendingUserInput.requestId,
      );
    }
    return result;
  }, [activePendingUserInput, dismissUserInput, selectedThreadShell]);

  return {
    activePendingApproval,
    activePendingApprovals,
    approvalIndex: approvalSelection.index,
    approvalCount: approvalSelection.count,
    onSelectPrevApproval,
    onSelectNextApproval,
    activePendingUserInput,
    activePendingUserInputs,
    userInputIndex: userInputSelection.index,
    userInputCount: userInputSelection.count,
    onSelectPrevUserInput,
    onSelectNextUserInput,
    activePendingUserInputDrafts,
    activePendingUserInputAnswers,
    respondingApprovalId,
    respondingUserInputId,
    onRespondToApproval,
    onSelectUserInputOption,
    onChangeUserInputCustomAnswer,
    onSubmitUserInput,
    onDismissUserInput,
  };
}
