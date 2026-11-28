// GOAT 2 seam (lane F, needs-you dock, structure/70_needs_you_dock.md): the composer's top drawer for GOAT 2's open
// requests, with v1's own panels and answer helpers. The drawer markup is v1 ChatComposer.tsx's top drawer @916b5cc
// (ComposerBanner.Attachment / Root / Row, warning + spacious for an approval, info for questions); the answer state is
// v1 usePendingThreadRequests.ts's (drafts per request, question index, responding ids), without v1's draft store:
// - one request at a time, approvals first, then questions oldest first (v1 pendingApprovals[0] / pendingUserInputs);
// - the composer input is the active question's free-text answer (v1 setPendingUserInputCustomAnswer); a choice-only
//   question disables it; placeholders are v1 composerPlaceholder;
// - the composer's primary button is v1 ComposerPrimaryActions (Previous / Next question / Submit answer(s));
// - sending while an approval is open declines it, then the typed text goes to the agent (v1's decline + redirect);
// - answers go back once (guarded) with resolve_request; a dismiss sends cancel.
import { useEffect, useRef, useState, type ReactNode } from "react";
import "./dock.css";
import { decodeMsg } from "gt-react";
import type { ProviderApprovalDecision, RuntimeRequestId } from "@goat/contracts";
import {
  buildPendingUserInputAnswers,
  setPendingUserInputCustomAnswer,
  togglePendingUserInputOptionSelection,
  type PendingUserInputDraftAnswer,
} from "@goat/client-runtime/state/user-input-draft";
import { derivePendingUserInputProgress } from "../../../pendingUserInput.ts";
import { composerPlaceholder } from "../../../composerPlaceholder.ts";
import { ComposerBanner } from "../../../components/chat/ComposerBanner.tsx";
import { ComposerPendingApprovalPanel } from "../../../components/chat/ComposerPendingApprovalPanel.tsx";
import { ComposerPendingApprovalActions } from "../../../components/chat/ComposerPendingApprovalActions.tsx";
import { ComposerPendingUserInputPanel } from "../../../components/chat/ComposerPendingUserInputPanel.tsx";
import { ComposerPrimaryActions } from "../../../components/chat/ComposerPrimaryActions.tsx";
import { ShieldIcon } from "../../../components/solar/index.tsx";
import { scopeThreadRef } from "@goat/client-runtime/environment";
import { ThreadId } from "@goat/contracts";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";
import { dockRequests, resolveBody, type Goat2OpenRequest, type Goat2Resolve } from "./requests.ts";
import type { TurnItem } from "../../../../host/wire.ts";

export type Goat2ResolveRequest = { readonly requestId: string } & (
  | Goat2Resolve
  | { readonly outcome: ProviderApprovalDecision }
  | { readonly outcome: "cancel" }
);

export interface V1RequestDockInput {
  readonly threadId: string | null;
  readonly openRequests: ReadonlyArray<Goat2OpenRequest>;
  readonly requestItems: Readonly<Record<string, TurnItem>>;
  /** Sends resolve_request; resolves to an error message, or null when the host accepted it. */
  readonly resolve: (body: Goat2ResolveRequest) => Promise<string | null>;
  /** The composer's text and its setter: while a question is open it is that question's free-text answer. */
  readonly draft: string;
  readonly setDraft: (text: string) => void;
  readonly disabled?: boolean;
}

export interface V1RequestDock {
  /** What the dock holds now. */
  readonly active: "approval" | "question" | null;
  /** The top drawer (render it inside the composer frame, above the input), or null. */
  readonly drawer: ReactNode;
  /** The composer placeholder while a request is open (v1 composerPlaceholder), else null. */
  readonly placeholder: string | null;
  /** A choice-only question disables the composer input. */
  readonly inputDisabled: boolean;
  /** v1's primary actions (Previous / Next question / Submit) replacing Send while a question is open, else null. */
  readonly primary: ReactNode;
  /** The person sends. Resolves true when GOAT 2 should still send the draft as a message (an approval was declined). */
  readonly submit: () => Promise<boolean>;
  readonly error: string | null;
}

type Drafts = Record<string, Record<string, PendingUserInputDraftAnswer>>;

export function useV1RequestDock(input: V1RequestDockInput): V1RequestDock {
  const { threadId, resolve, draft, setDraft } = input;
  const dock = dockRequests(input.openRequests, input.requestItems);
  const [drafts, setDrafts] = useState<Drafts>({});
  const [indexes, setIndexes] = useState<Record<string, number>>({});
  const [responding, setResponding] = useState<ReadonlyArray<string>>([]);
  const [error, setError] = useState<string | null>(null);
  const inFlight = useRef(new Set<string>());

  const approval = dock.approvals[0] ?? null;
  const userInput = approval ? null : (dock.userInputs[0] ?? null);
  const requestKey = userInput?.requestId ?? null;
  const answers = requestKey ? (drafts[requestKey] ?? {}) : {};
  const progress = userInput ? derivePendingUserInputProgress(userInput.questions, answers, indexes[requestKey!] ?? 0) : null;
  const activeQuestion = progress?.activeQuestion ?? null;

  // The composer text is the active question's free-text answer; switching question shows that question's own text.
  const shownQuestion = useRef<string | null>(null);
  useEffect(() => {
    const key = requestKey && activeQuestion ? `${requestKey}:${activeQuestion.id}` : null;
    if (key === shownQuestion.current) return;
    shownQuestion.current = key;
    if (key) setDraft(answers[activeQuestion!.id]?.customAnswer ?? "");
  });
  useEffect(() => {
    if (!requestKey || !activeQuestion) return;
    if ((answers[activeQuestion.id]?.customAnswer ?? "") === draft) return;
    setDrafts((d) => ({ ...d, [requestKey]: { ...d[requestKey], [activeQuestion.id]: setPendingUserInputCustomAnswer(d[requestKey]?.[activeQuestion.id], draft, activeQuestion) } }));
  }, [draft, requestKey, activeQuestion?.id]);

  const send = async (body: Goat2ResolveRequest) => {
    if (inFlight.current.has(body.requestId)) return false;
    inFlight.current.add(body.requestId);
    setResponding((r) => [...r, body.requestId]);
    setError(null);
    const failure = await resolve(body);
    if (failure !== null) {
      // An accepted answer keeps the request locked until the host closes it (v1: no second answer).
      inFlight.current.delete(body.requestId);
      setResponding((r) => r.filter((id) => id !== body.requestId));
      setError(failure);
      return false;
    }
    return true;
  };

  const onRespondToApproval = async (requestId: RuntimeRequestId, decision: ProviderApprovalDecision) => {
    await send({ requestId, outcome: decision });
  };
  const onToggleOption = (questionId: string, optionValue: string) => {
    if (!userInput) return;
    const question = userInput.questions.find((q) => q.id === questionId);
    if (!question) return;
    setDrafts((d) => ({
      ...d,
      [userInput.requestId]: { ...d[userInput.requestId], [questionId]: togglePendingUserInputOptionSelection(question, d[userInput.requestId]?.[questionId], optionValue) },
    }));
    setDraft("");
  };
  const onAdvance = () => {
    if (!userInput || !progress) return;
    if (progress.isLastQuestion) {
      const built = buildPendingUserInputAnswers(userInput.questions, answers);
      const body = built ? resolveBody(userInput.requestId, built, dock) : null;
      if (body) void send({ requestId: userInput.requestId, ...body }).then((ok) => { if (ok) setDraft(""); });
      return;
    }
    if (!progress.canAdvance) return;
    setIndexes((i) => ({ ...i, [userInput.requestId]: progress.questionIndex + 1 }));
  };
  const onPrevious = () => {
    if (!userInput || !progress) return;
    setIndexes((i) => ({ ...i, [userInput.requestId]: Math.max(progress.questionIndex - 1, 0) }));
  };
  const onDismiss = (requestId: RuntimeRequestId) => {
    void send({ requestId, outcome: "cancel" }).then((ok) => { if (ok) setDraft(""); });
  };

  const disabled = input.disabled === true;
  const threadRef = threadId ? scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make(threadId)) : null;
  const drawer = approval ? (
    <ComposerBanner.Attachment>
      <ComposerBanner.Root data-chat-composer-top-drawer="true" variant="warning" density="spacious">
        <ComposerBanner.Row layout="approval" data-chat-composer-collapsed-controls="true">
          <ComposerBanner.Icon>
            <ShieldIcon />
          </ComposerBanner.Icon>
          <ComposerBanner.Content>
            <ComposerPendingApprovalPanel approval={approval} pendingCount={dock.approvals.length} />
          </ComposerBanner.Content>
          <ComposerBanner.Actions>
            <ComposerPendingApprovalActions
              requestId={approval.requestId}
              disabled={disabled}
              isResponding={responding.includes(approval.requestId)}
              {...(approval.options ? { options: approval.options } : {})}
              canRespond={approval.responseCapability === "live"}
              onRespondToApproval={onRespondToApproval}
            />
          </ComposerBanner.Actions>
        </ComposerBanner.Row>
      </ComposerBanner.Root>
    </ComposerBanner.Attachment>
  ) : userInput && threadRef ? (
    <ComposerBanner.Attachment>
      <ComposerBanner.Root data-chat-composer-top-drawer="true" variant="info" density="default">
        <ComposerPendingUserInputPanel
          pendingUserInputs={[...dock.userInputs]}
          cwd={undefined}
          threadRef={threadRef}
          disabled={disabled}
          respondingRequestIds={responding as RuntimeRequestId[]}
          answers={answers}
          questionIndex={progress?.questionIndex ?? 0}
          onToggleOption={onToggleOption}
          onAdvance={onAdvance}
          onDismiss={onDismiss}
        />
      </ComposerBanner.Root>
    </ComposerBanner.Attachment>
  ) : null;

  const placeholder = approval || activeQuestion
    ? decodeMsg(composerPlaceholder({
        approval: approval ? { supportsFeedback: approval.supportsFeedback ?? false } : null,
        question: activeQuestion,
        planFollowUp: false,
        projectSelectionRequired: false,
        showProviderUnavailable: false,
      }))
    : null;
  const isResponding = userInput ? responding.includes(userInput.requestId) : false;
  // v1's primary button is type="submit": v1 ChatComposer's <form onSubmit> runs onSubmitMessage. GOAT 2's composer has no
  // form, so the dock brings one (display: contents, no box) around the actions.
  const primary = userInput && progress ? (
    <form style={{ display: "contents" }} onSubmit={(event) => { event.preventDefault(); onAdvance(); }}>
    <ComposerPrimaryActions
      compact={false}
      canOperateThread={!disabled}
      pendingAction={{
        questionIndex: progress.questionIndex,
        isLastQuestion: progress.isLastQuestion,
        canAdvance: progress.canAdvance,
        isResponding,
        isComplete: buildPendingUserInputAnswers(userInput.questions, answers) !== null,
      }}
      isRunning={false}
      canInterrupt={false}
      showPlanFollowUpPrompt={false}
      promptHasText={draft.trim().length > 0}
      isSendBusy={isResponding}
      sendDisabledReason={null}
      isConnecting={false}
      isEnvironmentUnavailable={false}
      isPreparingWorktree={false}
      hasSendableContent={draft.trim().length > 0}
      onSubmitMessage={(event) => { event.preventDefault(); onAdvance(); }}
      onPreviousPendingQuestion={onPrevious}
      onInterrupt={() => {}}
      onImplementPlanInNewThread={() => {}}
    />
    </form>
  ) : null;

  const submit = async () => {
    if (approval) {
      // v1: typing while an approval is open declines it and redirects the agent with the typed text.
      if (draft.trim().length === 0) return false;
      return send({ requestId: approval.requestId, outcome: "decline" });
    }
    if (userInput) {
      onAdvance();
      return false;
    }
    return true;
  };

  return {
    active: approval ? "approval" : userInput ? "question" : null,
    drawer,
    placeholder,
    inputDisabled: activeQuestion !== null && activeQuestion.allowCustomAnswer === false,
    primary,
    submit,
    error,
  };
}

