import { useEffect, useState } from "react";
import {
  ThreadId,
  type ProviderApprovalDecision,
  type ProviderApprovalOption,
} from "@goat2/contracts";
import { scopeThreadRef } from "@goat2/client/scoped-refs";
import { seedUserInputDraftAnswers } from "@goat2/client/user-input-draft";
import {
  buildPendingUserInputAnswers,
  setPendingUserInputCustomAnswer,
  togglePendingUserInputOptionSelection,
  type PendingUserInputDraftAnswer,
} from "@goat2/client/user-input-draft";
import type { MachineRef, SecretRequestAnswer } from "@goat2/contracts-rs";
import type { DecisionItem } from "../lib/decisionInboxAtoms";
import ChatMarkdown from "../components/ChatMarkdown";
import { Button } from "../components/ui/button";
import { CheckboxMark } from "../components/ui/checkbox";
import { Kbd } from "../components/ui/kbd";
import { ChevronLeftIcon, ChevronRightIcon, ShieldIcon } from "../components/solar";
import { derivePendingUserInputProgress } from "../pendingUserInput";
import { markdownProseDirection, textDirection } from "@goat2/client/text-direction";
import type { HostClient } from "../host/client.ts";
import { destinationOfThread } from "../composer/composerSecretScope.ts";
import { useTextSecretCheck } from "../composer/useTextSecretCheck.tsx";
import { useWebT } from "../i18n/index.ts";
import { ApprovalIncompleteNote } from "../requests/ApprovalIncompleteNote.tsx";
import { unlessChanged, useKeptText } from "../ui-state/keptText.ts";
import { CodeCellApprovalContext } from "../requests/CodeCellApprovalContext.tsx";
import { McpApprovalSummaryLine } from "../requests/McpApprovalSummaryLine.tsx";
import { isImeComposingEvent } from "../ui-state/ime.ts";
import { pressInboxSubmit, questionKey } from "../ui-state/questionKeys.ts";
import type { HandoffResolveAction } from "../components/chat/HandoffCard.tsx";
import { SecretRequestCard } from "../secrets/deferredSecretRequestCard.tsx";
import {
  ComputerUseApprovalDock,
  ComputerUsePermissionDock,
  ComputerUseResumeDock,
  type ComputerUseApprovalDecision,
} from "../cua/ComputerUseApprovalDock.tsx";
import { DockSigninDrawer, openDefaultComputerUseSettings } from "../dock/DockQueueChrome.tsx";
import { extractSafeHttpsUrl, toDockSecretItem, toSecretHostFacts } from "../dock/dockItems.ts";
import { DockHandoffCard } from "../dock/DockHandoffCard.tsx";
import {
  HANDOFF_QUESTION_ID,
  KNOWN_APPROVAL_DECISIONS,
  RESEND_QUESTION_ID,
  resolveBody,
  resendOutcome,
  SECRET_QUESTION_ID,
  SIGNIN_QUESTION_ID,
  SINGLE_CALL_APPROVAL_DECISIONS,
  type Goat2DockRequests,
} from "../dock/requests.ts";
import { GOAT2_ENVIRONMENT_ID } from "../environment";
import { inboxAnswerPlace } from "./answerPlace.ts";
import { OptionRadio } from "./InboxDecisionCard";
import { InboxInlineCardSkeleton, humanizeInboxReason } from "./InboxStates";
import { decisionAge, type WebTranslate } from "./inboxModel";

function approvalKindTitle(kind: string, t: WebTranslate): string {
  switch (kind) {
    case "command":
      return t("inbox.approval.command");
    case "file-read":
      return t("inbox.approval.fileRead");
    case "file-change":
      return t("inbox.approval.fileChange");
    case "mcp-elicitation":
      return t("inbox.approval.mcpElicitation");
    default:
      return t("inbox.approval.permission");
  }
}

function defaultInboxApprovalOptions(
  singleCallOnly: boolean,
  t: WebTranslate,
): ReadonlyArray<ProviderApprovalOption> {
  if (singleCallOnly) {
    return [
      { decision: "decline", label: t("inbox.approval.deny") },
      { decision: "accept", label: t("dock.approval.option.accept") },
    ];
  }
  return [
    { decision: "decline", label: t("inbox.approval.deny") },
    { decision: "acceptForSession", label: t("inbox.approval.alwaysAllow") },
    { decision: "accept", label: t("dock.approval.option.accept") },
  ];
}

export function ApprovalCardBody({
  item,
  requestId: reqId,
  threadId,
  liveDock,
  createdAt,
  nowMs,
  disabled,
  submitting,
  onRespond,
  onSkip,
  onOpenComputerUseSettings,
}: {
  readonly item: Extract<DecisionItem, { readonly kind: "approval" }>;
  /** The thread's own request id once it is known (liveRequestForItem), else the item's. */
  readonly requestId: string;
  readonly threadId: string;
  readonly liveDock: Goat2DockRequests | null;
  readonly createdAt: string;
  readonly nowMs: number;
  readonly disabled: boolean;
  readonly submitting: boolean;
  readonly onRespond: (decision: ProviderApprovalDecision) => Promise<void>;
  readonly onSkip: () => void;
  readonly onOpenComputerUseSettings?: (() => void) | undefined;
}) {
  const t = useWebT();
  const loadedApproval = liveDock?.approvals.find((a) => a.requestId === reqId);
  const liveApproval = loadedApproval ?? item.request;
  const cuaPermission = liveDock?.computerUsePermissions.find((p) => p.requestId === reqId) ?? null;
  const cuaResume = liveDock?.computerUseResumes.find((r) => r.requestId === reqId) ?? null;
  const cuaApprovalMeta = liveDock?.computerUseApprovals.get(reqId) ?? null;
  const codeCellMeta = liveDock?.codeCellApprovals.get(reqId) ?? null;

  if (cuaPermission) {
    return (
      <section data-inbox-approval-card={reqId} className="goat2-inbox-card">
        <ComputerUsePermissionDock
          request={{
            requestId: cuaPermission.requestId,
            missingPermissions: cuaPermission.missingPermissions,
            helperUnreachable: cuaPermission.helperUnreachable,
            detail: cuaPermission.detail,
          }}
          disabled={disabled}
          responding={submitting}
          onOpenSettings={() => {
            if (onOpenComputerUseSettings) onOpenComputerUseSettings();
            else openDefaultComputerUseSettings(cuaPermission.missingPermissions);
          }}
          onCheckAgain={() => void onRespond("accept")}
          onNotNow={() => void onRespond("cancel")}
        />
      </section>
    );
  }

  if (cuaResume) {
    return (
      <section data-inbox-approval-card={reqId} className="goat2-inbox-card">
        <ComputerUseResumeDock
          request={{
            requestId: cuaResume.requestId,
            summary: cuaResume.summary,
            detail: cuaResume.detail,
          }}
          disabled={disabled}
          responding={submitting}
          onResume={() => void onRespond("accept")}
          onKeepPaused={() => void onRespond("decline")}
        />
      </section>
    );
  }

  if (cuaApprovalMeta) {
    return (
      <section data-inbox-approval-card={reqId} className="goat2-inbox-card">
        <ComputerUseApprovalDock
          request={{
            requestId: cuaApprovalMeta.requestId,
            category: cuaApprovalMeta.category,
            botName: "GOAT",
            target: cuaApprovalMeta.target,
            actionLabel: cuaApprovalMeta.actionLabel,
            detail: cuaApprovalMeta.detail,
            allowAlways: cuaApprovalMeta.allowAlways,
            ...(cuaApprovalMeta.inputMode !== undefined ? { inputMode: cuaApprovalMeta.inputMode } : {}),
            pendingCount: 1,
          }}
          disabled={disabled}
          responding={submitting}
          onDecision={(_id, decision: ComputerUseApprovalDecision) => {
            const outcome: ProviderApprovalDecision =
              decision === "allow_once"
                ? "accept"
                : decision === "always_allow"
                  ? cuaApprovalMeta.acceptAlwaysDecision
                  : "decline";
            void onRespond(outcome);
          }}
        />
      </section>
    );
  }

  const singleCallOnly = codeCellMeta !== null;
  const allowedDecisions = singleCallOnly ? SINGLE_CALL_APPROVAL_DECISIONS : KNOWN_APPROVAL_DECISIONS;
  const rawOptions =
    liveApproval.options && liveApproval.options.length > 0
      ? liveApproval.options.filter((o) => allowedDecisions.has(o.decision))
      : defaultInboxApprovalOptions(singleCallOnly, t);
  const canRespond = liveApproval.responseCapability !== "not_resumable";
  // Another machine's summary waits for its thread; only a loaded request can say its provider process is gone.
  const detailsPending = !canRespond && loadedApproval === undefined;
  const kindTitle = liveApproval.incomplete ? t("dock.approval.header") : approvalKindTitle(liveApproval.requestKind, t);

  const orderedOptions = [...rawOptions].sort((a, b) => {
    const rank = (d: string) =>
      d === "cancel" ? 0 : d === "decline" ? 1 : d === "acceptForSession" || d === "acceptAlways" ? 2 : 3;
    return rank(a.decision) - rank(b.decision);
  });

  return (
    <section data-inbox-approval-card={reqId} className="goat2-inbox-card">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex items-center gap-2">
          <span className="inline-flex size-6 shrink-0 items-center justify-center rounded-md border border-border bg-muted/40 text-foreground/80">
            <ShieldIcon className="size-3.5" aria-hidden />
          </span>
          <span className="text-sm font-semibold text-foreground">{kindTitle}</span>
          {liveApproval.appName ? (
            <span className="rounded-md border border-border/80 bg-background px-1.5 py-px text-xs text-muted-foreground">
              {liveApproval.appName}
            </span>
          ) : null}
        </div>
        <time dateTime={createdAt} className="text-xs text-muted-foreground tabular-nums">
          {decisionAge(createdAt, t, nowMs)}
        </time>
      </div>

      <McpApprovalSummaryLine kind={liveApproval.requestKind} detail={liveApproval.detail} reason={liveApproval.reason} appName={liveApproval.appName} />
      {!canRespond && !detailsPending ? <p className="m-0 text-xs text-muted-foreground">{t("inbox.approval.notResumable")}</p> : null}
      <pre data-inbox-approval-detail="" tabIndex={0} aria-label={kindTitle} className="goat2-inbox-code-well scroll-edge-fade">
        {liveApproval.detail || kindTitle}
      </pre>
      <ApprovalIncompleteNote approval={liveApproval} />

      {detailsPending ? (
        <p data-inbox-details-pending="" data-goat-skeleton-delay="" className="m-0 text-xs text-muted-foreground">
          {t("inbox.unwatchedNotice")}
        </p>
      ) : null}

      {liveApproval.reason ? (
        <p className="m-0 text-xs leading-relaxed text-muted-foreground">{liveApproval.requestKind === "permission" || liveApproval.requestKind === "mcp-elicitation" ? liveApproval.reason : humanizeInboxReason(liveApproval.reason)}</p>
      ) : null}

      {codeCellMeta ? (
        <div data-code-cell-approval-drawer="">
          <CodeCellApprovalContext threadId={threadId} meta={codeCellMeta} />
        </div>
      ) : null}

      <div
        data-inbox-approval-actions=""
        className="flex flex-wrap items-center justify-between gap-2 border-t border-border/60 pt-3"
      >
        <Button
          type="button"
          size="sm"
          variant="ghost"
          data-inbox-not-now=""
          disabled={submitting}
          onClick={onSkip}
        >
          {t("inbox.notNow")}
        </Button>
        <div className="flex flex-wrap items-center gap-2">
          {orderedOptions.map((option) => (
            <Button
              key={option.decision}
              type="button"
              size="sm"
              variant={option.decision === "accept" ? "default" : "outline"}
              data-inbox-approval-action={option.decision}
              disabled={disabled || submitting || !canRespond}
              onClick={() => void onRespond(option.decision)}
            >
              {option.label}
            </Button>
          ))}
        </div>
      </div>
    </section>
  );
}

export function HandoffCardBody({
  requestId,
  threadId,
  machine,
  liveDock,
  hostClient,
  disabled,
  submitting,
  onResolve,
  onOpenThread,
}: {
  readonly requestId: string;
  readonly threadId: string;
  readonly machine: MachineRef | undefined;
  readonly liveDock: Goat2DockRequests | null;
  readonly hostClient: HostClient | null;
  readonly disabled: boolean;
  readonly submitting: boolean;
  readonly onResolve: (outcome: HandoffResolveAction) => Promise<void>;
  readonly onOpenThread: () => void;
}) {
  const t = useWebT();
  const handoffEntry = liveDock?.handoffRequests.get(requestId) ?? null;
  if (handoffEntry) {
    const machinePatch = machine ? { machine } : {};
    return (
      <section data-inbox-question-card={requestId} className="goat2-inbox-card">
        <DockHandoffCard
          key={requestId}
          threadId={threadId}
          entry={handoffEntry}
          machine={machine}
          disabled={disabled || submitting}
          {...(hostClient
            ? {
                onTakeOver: async () => {
                  const payload = { threadId, requestId, ...machinePatch };
                  const result =
                    typeof hostClient.handoffTakeOver === "function"
                      ? await hostClient.handoffTakeOver(payload)
                      : await hostClient.command({ type: "handoff_take_over", ...payload });
                  if (!result.ok) {
                    throw new Error(result.error?.message || t("dock.error.handoffTakeOverFailed"));
                  }
                },
              }
            : {})}
          onResolve={onResolve}
        />
      </section>
    );
  }
  return (
    <InboxInlineCardSkeleton
      requestId={requestId}
      message={t("inbox.handoff.loading")}
      onOpenThread={onOpenThread}
    />
  );
}

const NO_ANSWERS: Record<string, PendingUserInputDraftAnswer> = {};

type DraftAnswers = Record<string, PendingUserInputDraftAnswer>;

function withCustomAnswer(questions: Parameters<typeof seedUserInputDraftAnswers>[0], answers: DraftAnswers, question: Parameters<typeof setPendingUserInputCustomAnswer>[2] | null | undefined, text: string): DraftAnswers {
  if (!question) return answers;
  const seeded = seedUserInputDraftAnswers(questions, answers) as DraftAnswers;
  return { ...seeded, [question.id]: setPendingUserInputCustomAnswer(seeded[question.id], text, question) };
}

export function QuestionCardBody({
  item,
  requestId: reqId,
  threadId,
  machine,
  cwd,
  liveDock,
  hostClient,
  createdAt,
  nowMs,
  disabled,
  submitting,
  onSubmitBody: sendBody,
  onResolved,
  onSkip,
  onOpenThread,
}: {
  readonly item: Extract<DecisionItem, { readonly kind: "user_input" }>;
  /** The thread's own request id once it is known (liveRequestForItem), else the item's. */
  readonly requestId: string;
  readonly threadId: string;
  readonly machine: MachineRef | undefined;
  readonly cwd: string | undefined;
  readonly liveDock: Goat2DockRequests | null;
  readonly hostClient: HostClient | null;
  readonly createdAt: string;
  readonly nowMs: number;
  readonly disabled: boolean;
  readonly submitting: boolean;
  readonly onSubmitBody: (
    body:
      | { readonly outcome: "answered"; readonly answers: Record<string, string | string[]>; readonly text?: string }
      | { readonly outcome: "resend" | "dropped" | "accept" | "cancel" },
  ) => Promise<boolean>;
  readonly onResolved?: () => void;
  readonly onSkip: () => void;
  readonly onOpenThread: () => void;
}) {
  const t = useWebT();
  const loadedInput = liveDock?.userInputs.find((u) => u.requestId === reqId);
  const liveInput = loadedInput ?? item.request;
  const firstQuestionId = liveInput.questions[0]?.id;
  const isSecret = firstQuestionId === SECRET_QUESTION_ID || Boolean(liveDock?.secretRequests.has(reqId));
  const isHandoff = firstQuestionId === HANDOFF_QUESTION_ID || Boolean(liveDock?.handoffRequests.has(reqId));
  const isSignin = firstQuestionId === SIGNIN_QUESTION_ID || Boolean(liveDock?.signinRequests.has(reqId));
  const isResend = firstQuestionId === RESEND_QUESTION_ID || Boolean(liveDock?.resendRequests.has(reqId));

  // An answer waits for its own request while another row, another page or a lost connection takes the card away.
  // (A secret is typed into SecretRequestCard, which keeps it to itself.)
  const [keptAnswers, keepAnswers] = useKeptText<Record<string, PendingUserInputDraftAnswer>>(inboxAnswerPlace(threadId, machine, reqId));
  const draftAnswers = keptAnswers ?? NO_ANSWERS;
  const setDraftAnswers = (change: (current: Record<string, PendingUserInputDraftAnswer>) => Record<string, PendingUserInputDraftAnswer>) =>
    keepAnswers((current) => change(current ?? NO_ANSWERS));
  // A sent answer leaves nothing behind; one that failed stays to be sent again.
  const onSubmitBody = async (body: Parameters<typeof sendBody>[0]) => {
    if (await sendBody(body)) keepAnswers(unlessChanged(keptAnswers));
  };
  const [questionIndex, setQuestionIndex] = useState(0);

  const answers = seedUserInputDraftAnswers(
    liveInput.questions,
    draftAnswers,
  ) as Record<string, PendingUserInputDraftAnswer>;
  const progress = derivePendingUserInputProgress(liveInput.questions, answers, questionIndex);
  const activeQuestion = progress.activeQuestion;
  const threadRef = scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make(threadId));
  const canRespond = liveInput.responseCapability !== "not_resumable";
  const isUnloaded = liveDock?.unloaded.has(reqId) === true;
  const detailsPending = canRespond || loadedInput ? null : (
    <p data-inbox-details-pending="" data-goat-skeleton-delay="" className="m-0 text-xs text-muted-foreground">
      {t("inbox.unwatchedNotice")}
    </p>
  );

  // ratchet-allow react-effect-hooks -- binds 1-9 option keyboard shortcuts while viewing a question in Inbox
  useEffect(() => {
    if (
      disabled ||
      submitting ||
      !canRespond ||
      isSecret ||
      isHandoff ||
      isSignin ||
      !activeQuestion ||
      activeQuestion.options.length === 0
    ) {
      return;
    }
    const onKeyDown = (event: KeyboardEvent) => {
      const key = questionKey(event, reqId, activeQuestion.multiSelect === true);
      if (key === null) return;
      if (key === "send") {
        event.preventDefault();
        pressInboxSubmit(reqId);
        return;
      }
      const option = activeQuestion.options[key];
      if (!option) return;
      event.preventDefault();
      setDraftAnswers((prev) => {
        const seeded = seedUserInputDraftAnswers(liveInput.questions, prev) as Record<
          string,
          PendingUserInputDraftAnswer
        >;
        return {
          ...seeded,
          [activeQuestion.id]: togglePendingUserInputOptionSelection(
            activeQuestion,
            seeded[activeQuestion.id],
            option.value ?? option.label,
          ),
        };
      });
    };
    document.addEventListener("keydown", onKeyDown);
    return () => document.removeEventListener("keydown", onKeyDown);
  }, [activeQuestion, canRespond, disabled, isHandoff, isSecret, isSignin, liveInput.questions, reqId, submitting]);

  const built = buildPendingUserInputAnswers(liveInput.questions, answers);
  const canAdvanceOrSubmit =
    !disabled &&
    !submitting &&
    canRespond &&
    !isUnloaded &&
    (progress.isLastQuestion ? built !== null : progress.canAdvance);

  const handlePrimary = () => {
    if (!canAdvanceOrSubmit) return;
    if (!progress.isLastQuestion) {
      setQuestionIndex((idx) => Math.min(idx + 1, liveInput.questions.length - 1));
      return;
    }
    if (!built) return;
    if (isResend) {
      const resend = resendOutcome(built[RESEND_QUESTION_ID]);
      if (resend) void onSubmitBody(resend);
      return;
    }
    if (liveDock?.summaryQuestions.has(reqId)) {
      const body = resolveBody(reqId, built, liveDock);
      if (body?.outcome === "answered" && "answers" in body) void onSubmitBody(body);
      return;
    }
    const cleanAnswers: Record<string, string | string[]> = {};
    for (const [k, v] of Object.entries(built)) {
      if (typeof v === "string" || (Array.isArray(v) && v.every((x) => typeof x === "string"))) {
        cleanAnswers[k] = v as string | string[];
      }
    }
    void onSubmitBody({ outcome: "answered", answers: cleanAnswers });
  };

  const customAnswerText = progress.customAnswer;
  const setCustomAnswer = (text: string) => setDraftAnswers((prev) => withCustomAnswer(liveInput.questions, prev, activeQuestion, text));
  const { bar, box, write, send } = useTextSecretCheck({ text: customAnswerText, setText: setCustomAnswer, canSend: () => canAdvanceOrSubmit, send: handlePrimary, destination: destinationOfThread(threadId, machine) });

  if (isSecret) {
    const secretEntry = liveDock?.secretRequests.get(reqId) ?? null;
    if (secretEntry && hostClient) {
      const machinePatch = machine ? { machine } : {};
      const submitSecret = async (answer: SecretRequestAnswer) => {
        const result =
          typeof hostClient.answerSecretRequest === "function"
            ? await hostClient.answerSecretRequest({ threadId, requestId: reqId, answer, ...machinePatch })
            : await hostClient.command({
                type: "answer_secret_request",
                threadId,
                requestId: reqId,
                answer,
                ...machinePatch,
              });
        if (!result.ok) {
          throw new Error(result.error?.message || t("dock.error.secretUnavailable"));
        }
        onResolved?.();
      };
      return (
        <section data-inbox-question-card={reqId} className="goat2-inbox-card">
          <SecretRequestCard
            key={reqId}
            environmentId={GOAT2_ENVIRONMENT_ID}
            item={toDockSecretItem(threadId, secretEntry, t("dock.secret.header"))}
            hostFacts={toSecretHostFacts(secretEntry, machine)}
            visibility="local"
            layout="dock"
            disabled={disabled || submitting}
            onSubmit={submitSecret}
            onDecline={() => submitSecret({ type: "decline" })}
          />
        </section>
      );
    }
    return (
      <InboxInlineCardSkeleton
        requestId={reqId}
        message={t("inbox.secret.loading")}
        onOpenThread={onOpenThread}
      />
    );
  }

  if (isHandoff) {
    return (
      <HandoffCardBody
        requestId={reqId}
        threadId={threadId}
        machine={machine}
        liveDock={liveDock}
        hostClient={hostClient}
        disabled={disabled}
        submitting={submitting}
        onResolve={async (outcome: HandoffResolveAction) => {
          await onSubmitBody({ outcome });
        }}
        onOpenThread={onOpenThread}
      />
    );
  }

  if (isSignin) {
    const signinPrompt = activeQuestion?.question ?? t("dock.signin.defaultPrompt");
    const signinUrl = extractSafeHttpsUrl(signinPrompt);
    return (
      <section data-inbox-question-card={reqId} className="goat2-inbox-card">
        <DockSigninDrawer
          prompt={signinPrompt}
          url={signinUrl}
          disabled={disabled || !canRespond}
          isResponding={submitting}
          onAccept={() => void onSubmitBody({ outcome: "accept" })}
          onCancel={() => void onSubmitBody({ outcome: "cancel" })}
          t={t}
        />
        {detailsPending}
      </section>
    );
  }

  if (!activeQuestion) return null;

  const customActive = customAnswerText.trim().length > 0;

  return (
    <section
      data-inbox-question-card={reqId}
      dir={markdownProseDirection(activeQuestion.question)}
      className="goat2-inbox-card"
    >
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex flex-wrap items-center gap-2">
          <span className="rounded-md border border-border bg-muted/40 px-2 py-0.5 text-xs font-medium text-muted-foreground">
            {activeQuestion.header || t("inbox.kind.question")}
          </span>
          {liveInput.questions.length > 1 ? (
            <span className="text-xs text-muted-foreground tabular-nums">
              {progress.questionIndex + 1}/{liveInput.questions.length}
            </span>
          ) : null}
        </div>
        <time dateTime={createdAt} className="text-xs text-muted-foreground tabular-nums">
          {decisionAge(createdAt, t, nowMs)}
        </time>
      </div>

      {liveInput.resumedAfterRestart && liveInput.responseMode === "message" ? (
        <p className="m-0 text-xs text-muted-foreground">{t("dock.question.restartNotice")}</p>
      ) : null}

      <ChatMarkdown
        text={activeQuestion.question}
        cwd={cwd}
        threadRef={threadRef}
        lineBreaks
        className="text-sm text-foreground"
      />

      {detailsPending}

      {activeQuestion.options.length > 0 ? (
        <div className="flex flex-col gap-2">
          {activeQuestion.options.map((option, index) => {
            const value = option.value ?? option.label;
            const isSelected = !customActive && progress.selectedOptionValues.includes(value);
            return (
              <div key={`${activeQuestion.id}:${value}`}>
                <button
                  type="button"
                  aria-pressed={isSelected}
                  data-inbox-option={value}
                  data-selected={isSelected ? "true" : "false"}
                  disabled={disabled || submitting || !canRespond}
                  onClick={() => {
                    setDraftAnswers((prev) => {
                      const seeded = seedUserInputDraftAnswers(liveInput.questions, prev) as Record<
                        string,
                        PendingUserInputDraftAnswer
                      >;
                      return {
                        ...seeded,
                        [activeQuestion.id]: togglePendingUserInputOptionSelection(
                          activeQuestion,
                          seeded[activeQuestion.id],
                          value,
                        ),
                      };
                    });
                  }}
                  className="goat2-inbox-option"
                >
                  <span className="mt-0.5 flex shrink-0 items-center">
                    {activeQuestion.multiSelect ? (
                      <CheckboxMark checked={isSelected} variant="contrast" />
                    ) : (
                      <OptionRadio checked={isSelected} />
                    )}
                  </span>
                  <span className="flex min-w-0 flex-1 flex-col gap-0.5">
                    <span className="text-sm font-medium text-foreground" dir={textDirection(option.label)}>
                      {option.label}
                    </span>
                    {option.description && option.description !== option.label ? (
                      <span
                        className="text-xs leading-relaxed text-muted-foreground"
                        dir={textDirection(option.description)}
                      >
                        {option.description}
                      </span>
                    ) : null}
                  </span>
                  {index < 9 ? (
                    <span className="mt-0.5 shrink-0">
                      <Kbd>{index + 1}</Kbd>
                    </span>
                  ) : null}
                </button>
                {option.preview ? (
                  <ChatMarkdown
                    text={option.preview}
                    cwd={cwd}
                    threadRef={threadRef}
                    lineBreaks
                    className="mt-1 pl-7 text-xs text-muted-foreground"
                  />
                ) : null}
              </div>
            );
          })}
        </div>
      ) : null}

      {activeQuestion.allowCustomAnswer !== false ? (
        <>
        {bar}
        <textarea
          ref={box}
          data-inbox-free-text=""
          value={customAnswerText}
          disabled={disabled || submitting || !canRespond}
          placeholder={
            activeQuestion.options.length > 0
              ? t("inbox.decision.freeTextPlaceholder")
              : t("inbox.question.freeTextPlaceholder")
          }
          onChange={(event) => write(event.target.value)}
          onKeyDown={(event) => {
            if (!event.metaKey && !event.ctrlKey && isImeComposingEvent(event)) return;
            if ((event.metaKey || event.ctrlKey) && event.key === "Enter" && canAdvanceOrSubmit) {
              event.preventDefault();
              send();
            }
          }}
          className="goat2-inbox-textarea"
        />
        </>
      ) : null}

      <div className="flex flex-wrap items-center justify-between gap-2 border-t border-border/60 pt-3">
        <div className="flex items-center gap-2">
          <Button
            type="button"
            size="sm"
            variant="ghost"
            data-inbox-not-now=""
            disabled={submitting}
            onClick={onSkip}
          >
            {t("inbox.notNow")}
          </Button>
          {liveInput.dismissible ? (
            <Button
              type="button"
              size="sm"
              variant="ghost"
              data-inbox-dismiss=""
              disabled={disabled || submitting}
              onClick={() => void onSubmitBody({ outcome: "cancel" })}
            >
              {t("inbox.dismiss")}
            </Button>
          ) : null}
        </div>
        <div className="flex items-center gap-2">
          {progress.questionIndex > 0 ? (
            <Button
              type="button"
              size="sm"
              variant="outline"
              disabled={submitting}
              onClick={() => setQuestionIndex((idx) => Math.max(0, idx - 1))}
            >
              <ChevronLeftIcon className="size-3.5" aria-hidden />
              {t("inbox.previous")}
            </Button>
          ) : null}
          <Button
            type="button"
            size="sm"
            variant="default"
            data-inbox-submit=""
            disabled={!canAdvanceOrSubmit}
            onClick={() => send()}
          >
            {submitting
              ? t("ux.decision.submitting")
              : !progress.isLastQuestion
                ? t("ux.decision.nextQuestion")
                : liveInput.questions.length > 1
                  ? t("ux.decision.submitAnswers")
                  : t("ux.decision.submitAnswer")}
          </Button>
        </div>
      </div>
    </section>
  );
}
