// GOAT 2 seam (lane F, needs-you dock): the composer's top drawer for GOAT 2's open requests,
// with v1's own panels and answer helpers. The drawer markup is v1 ChatComposer.tsx's top drawer @916b5cc
// (ComposerBanner.Attachment / Root / Row, warning + spacious for an approval, info for questions); the answer state is
// v1 usePendingThreadRequests.ts's (drafts per request, question index, responding ids), without v1's draft store:
// - one request at a time, approvals first, then questions oldest first (v1 pendingApprovals[0] / pendingUserInputs);
// - while a question is active the composer input is that question's free-text answer (v1
//   setPendingUserInputCustomAnswer, written from the input's change, onInput); the person's unsent message is kept
//   aside and comes back when no question is active (v1 keeps the prompt apart from the pending answer); a
//   choice-only question disables the input; placeholders are v1 composerPlaceholder; initialAnswer seeds the draft
//   (v1 seedUserInputDraftAnswers);
// - while a sign-in request is active, a dedicated confirmation drawer lets the person continue (outcome: accept)
//   or cancel (outcome: cancel) with NO answers payload so credentials are never logged into the thread log;
// - the composer's primary button is v1 ComposerPrimaryActions (Previous / Next question / Submit answer(s));
// - sending while an approval is open declines it, then the typed text goes to the agent (v1's decline + redirect);
// - answers go back once (guarded) with resolve_request; a dismiss sends cancel; a request whose item is not loaded
//   is never answered (requests.ts unloaded).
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
import { seedUserInputDraftAnswers } from "@goat/client-runtime/state/thread-requests";
import { useOptionalHostClient } from "../../../../host/HostProvider.tsx";
import { derivePendingUserInputProgress } from "../../../pendingUserInput.ts";
import { composerPlaceholder } from "../../../composerPlaceholder.ts";
import { ComposerBanner } from "../../../components/chat/ComposerBanner.tsx";
import { ComposerPendingApprovalPanel } from "../../../components/chat/ComposerPendingApprovalPanel.tsx";
import { ComposerPendingApprovalActions } from "../../../components/chat/ComposerPendingApprovalActions.tsx";
import { ComposerPendingUserInputPanel } from "../../../components/chat/ComposerPendingUserInputPanel.tsx";
import { ComposerPrimaryActions } from "../../../components/chat/ComposerPrimaryActions.tsx";
import { ExternalLinkIcon, LockIcon, ShieldIcon } from "../../../components/solar/index.tsx";
import { scopeThreadRef } from "@goat/client-runtime/environment";
import { ThreadId } from "@goat/contracts";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";
import {
  ComputerUseApprovalDock,
  ComputerUsePermissionDock,
  ComputerUseResumeDock,
  type ComputerUseApprovalDecision,
} from "../cua/ComputerUseApprovalDock.tsx";
import type { ThreadComputerUseDockState } from "../cua/ThreadComputerUseStrip.tsx";
import type { CuaLocale } from "../cua/cuaCopy.ts";
import {
  dockRequests,
  KNOWN_APPROVAL_DECISIONS,
  resolveBody,
  type Goat2OpenRequest,
  type Goat2Resolve,
} from "./requests.ts";
import type { TurnItem } from "../../../../host/wire.ts";

const noop = () => {};

function extractSafeHttpsUrl(text: string): string | null {
  const match = /https:\/\/[^\s<>()]+/u.exec(text);
  if (!match) return null;
  const candidate = match[0].replace(/[.,;:!?]+$/u, "");
  try {
    const parsed = new URL(candidate);
    return parsed.protocol === "https:" ? parsed.toString() : null;
  } catch {
    return null;
  }
}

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
  /** The composer's text and its setter. The dock sets it when a question becomes active or leaves. */
  readonly draft: string;
  readonly setDraft: (text: string) => void;
  /** No answers can go out (the host is not connected). */
  readonly disabled?: boolean;
  /** The composer holds something else for now (a queued message being edited): the dock leaves the text alone. */
  readonly suspended?: boolean;
  /** Whether the thread currently has an active run that can be interrupted. */
  readonly isRunning?: boolean;
  /** Interrupts the active run (typically sends stop_thread). */
  readonly onInterrupt?: () => void;
  /** Optional handler to implement a proposed plan in a new thread. */
  readonly onImplementPlanInNewThread?: () => void;
  /** Active bot display name shown in Computer Use approval headlines and "Requested by" metadata. */
  readonly botName?: string | null;
  /** Opens Computer Use permissions settings / macOS guide when a Permission needed dock card is clicked. */
  readonly onOpenComputerUseSettings?: () => void;
  /** Optional locale override for Computer Use dock copy. */
  readonly locale?: CuaLocale;
}

export interface V1RequestDock {
  /** What the dock holds now. */
  readonly active: "approval" | "question" | null;
  /** The top drawer (render it inside the composer frame, above the input), or null. */
  readonly drawer: ReactNode;
  /** The composer placeholder while a request is open, else null. */
  readonly placeholder: string | null;
  /** A choice-only question or masked sign-in prompt disables the normal composer input. */
  readonly inputDisabled: boolean;
  /** Primary actions (Previous / Next question / Submit) replacing Send while a question is open, else null. */
  readonly primary: ReactNode;
  /** The composer input changed: while a question is active this is its typed answer. */
  readonly onInput: (text: string) => void;
  /**
   * The person sends. Resolves true when GOAT 2 should still send the draft as a message (an approval was declined).
   * text: the message going out when it is not this composer's draft.
   */
  readonly submit: (text?: string) => Promise<boolean>;
  /** Some open request's item is not loaded (it is in an older page). */
  readonly missingItems: boolean;
  readonly error: string | null;
  /** Active Computer Use dock status derived from open permission / pause / approval requests. */
  readonly cuaState: ThreadComputerUseDockState;
  /** Resolves an active "Paused, you used the screen" prompt with accept (when one is open). */
  readonly resumeComputerUsePause?: () => void;
}

type Drafts = Record<string, Record<string, PendingUserInputDraftAnswer>>;

function openDefaultComputerUseSettings(): void {
  const desktop = typeof window !== "undefined" ? window.goat2Desktop : undefined;
  if (typeof desktop?.openPermissionGuide === "function") {
    void desktop.openPermissionGuide("accessibility");
    return;
  }
  if (typeof desktop?.openSystemSettings === "function") {
    void desktop.openSystemSettings("accessibility");
  }
}

export function useV1RequestDock(input: V1RequestDockInput): V1RequestDock {
  const { threadId, resolve, draft, setDraft } = input;
  const hostClient = useOptionalHostClient();
  const suspended = input.suspended === true;
  const dock = dockRequests(input.openRequests, input.requestItems);
  const [drafts, setDrafts] = useState<Drafts>({});
  const draftsRef = useRef<Drafts>(drafts);
  draftsRef.current = drafts;
  const [indexes, setIndexes] = useState<Record<string, number>>({});
  const [responding, setResponding] = useState<ReadonlyArray<string>>([]);
  const [error, setError] = useState<string | null>(null);
  const inFlight = useRef(new Set<string>());

  const permissionRequest = dock.computerUsePermissions[0] ?? null;
  const resumeRequest = permissionRequest ? null : (dock.computerUseResumes[0] ?? null);
  const approval = permissionRequest || resumeRequest ? null : (dock.approvals[0] ?? null);
  const cuaApprovalMeta = approval ? (dock.computerUseApprovals.get(approval.requestId) ?? null) : null;
  const userInput = permissionRequest || resumeRequest || approval ? null : (dock.userInputs[0] ?? null);
  const isSignin = userInput !== null && dock.signinRequests.has(userInput.requestId);
  const requestKey = userInput?.requestId ?? null;
  const answersOf = (d: Drafts, key: string, questions: NonNullable<typeof userInput>["questions"]) =>
    seedUserInputDraftAnswers(questions, d[key] ?? {}) as Record<string, PendingUserInputDraftAnswer>;
  const answers = userInput ? answersOf(drafts, userInput.requestId, userInput.questions) : {};
  const currentQuestionIndex = requestKey ? (indexes[requestKey] ?? 0) : 0;
  const progress = userInput ? derivePendingUserInputProgress(userInput.questions, answers, currentQuestionIndex) : null;
  const activeQuestion = progress?.activeQuestion ?? null;
  const activeRequestId = permissionRequest?.requestId ?? resumeRequest?.requestId ?? approval?.requestId ?? requestKey;

  // Who owns the composer text: the person's message (null), the active question's answer (its key), or something else
  // for now (suspended or sign-in confirmation). Entering a question keeps the message aside; leaving brings it back.
  const mode =
    suspended || isSignin
      ? "suspended"
      : requestKey && activeQuestion
        ? `${requestKey}:${activeQuestion.id}`
        : null;
  const shownMode = useRef<string | null>(null);
  const message = useRef<string | null>(null);
  // ratchet-allow react-effect-hooks -- swaps composer draft buffer when entering/leaving an active pending question
  useEffect(() => {
    const prev = shownMode.current;
    if (prev === mode) return;
    shownMode.current = mode;
    if (mode === "suspended") return;
    if (mode === null) {
      if (message.current !== null) setDraft(message.current);
      message.current = null;
      return;
    }
    if (message.current === null) message.current = prev === null ? draft : "";
    setDraft(activeQuestion ? (answers[activeQuestion.id]?.customAnswer ?? "") : "");
  });
  // ratchet-allow react-effect-hooks -- clears request-scoped submission error when the active request changes
  useEffect(() => {
    setError(null);
  }, [activeRequestId]);

  const send = async (body: Goat2ResolveRequest) => {
    if (inFlight.current.has(body.requestId)) return false;
    inFlight.current.add(body.requestId);
    setResponding((r) => [...r, body.requestId]);
    setError(null);
    const failure = await resolve(body);
    if (failure !== null) {
      // An accepted answer keeps the request locked until the host closes it.
      inFlight.current.delete(body.requestId);
      setResponding((r) => r.filter((id) => id !== body.requestId));
      setError(failure);
      return false;
    }
    return true;
  };

  const onInput = (text: string) => {
    if (isSignin) return;
    setDraft(text);
    if (suspended || !userInput || !activeQuestion) return;
    const key = userInput.requestId;
    const apply = (d: Drafts): Drafts => {
      const current = answersOf(d, key, userInput.questions);
      return {
        ...d,
        [key]: {
          ...current,
          [activeQuestion.id]: setPendingUserInputCustomAnswer(current[activeQuestion.id], text, activeQuestion),
        },
      };
    };
    draftsRef.current = apply(draftsRef.current);
    setDrafts(apply);
  };

  const onRespondToApproval = async (requestId: RuntimeRequestId, decision: ProviderApprovalDecision) => {
    if (!KNOWN_APPROVAL_DECISIONS.has(decision)) return;
    await send({ requestId, outcome: decision });
  };

  const onRespondToCuaApproval = (requestId: string, decision: ComputerUseApprovalDecision) => {
    if (!cuaApprovalMeta || cuaApprovalMeta.requestId !== requestId) return;
    const outcome: ProviderApprovalDecision =
      decision === "allow_once"
        ? "accept"
        : decision === "always_allow"
          ? cuaApprovalMeta.acceptAlwaysDecision
          : "decline";
    void send({ requestId, outcome });
  };

  const onToggleOption = (questionId: string, optionValue: string) => {
    if (!userInput) return;
    const question = userInput.questions.find((q) => q.id === questionId);
    if (!question) return;
    const key = userInput.requestId;
    const apply = (d: Drafts): Drafts => {
      const current = answersOf(d, key, userInput.questions);
      return {
        ...d,
        [key]: {
          ...current,
          [questionId]: togglePendingUserInputOptionSelection(question, current[questionId], optionValue),
        },
      };
    };
    draftsRef.current = apply(draftsRef.current);
    setDrafts(apply);
    if (!suspended && questionId === activeQuestion?.id) setDraft("");
  };

  const onAdvance = () => {
    if (!userInput || !progress) return;
    const latestAnswers = answersOf(draftsRef.current, userInput.requestId, userInput.questions);
    const latestProgress = derivePendingUserInputProgress(
      userInput.questions,
      latestAnswers,
      indexes[userInput.requestId] ?? 0,
    );
    if (latestProgress.isLastQuestion) {
      const built = buildPendingUserInputAnswers(userInput.questions, latestAnswers);
      const body = built ? resolveBody(userInput.requestId, built, dock) : null;
      if (body) void send({ requestId: userInput.requestId, ...body });
      return;
    }
    if (!latestProgress.canAdvance) return;
    setIndexes((i) => ({ ...i, [userInput.requestId]: latestProgress.questionIndex + 1 }));
  };

  const onPrevious = () => {
    if (!userInput || !progress) return;
    setIndexes((i) => ({ ...i, [userInput.requestId]: Math.max(progress.questionIndex - 1, 0) }));
  };

  const onDismiss = (requestId: RuntimeRequestId) => {
    void send({ requestId, outcome: "cancel" });
  };

  const disabled = input.disabled === true;
  const isResponding = userInput ? responding.includes(userInput.requestId) : false;

  const acceptSignin = async () => {
    if (!userInput || !isSignin || disabled || isResponding) return;
    // Sign-in confirmation uses outcome "accept" with no answers payload so no secrets ever enter the thread log.
    await send({ requestId: userInput.requestId, outcome: "accept" });
  };

  const hostRunning =
    threadId !== null &&
    hostClient !== null &&
    typeof hostClient.getSnapshot === "function" &&
    Boolean(hostClient.getSnapshot().state.cards[threadId]?.activeRunId);
  const effectiveRunning = input.isRunning ?? hostRunning;
  const effectiveInterrupt =
    input.onInterrupt ??
    (threadId !== null && hostClient !== null && typeof hostClient.command === "function"
      ? () => {
          void hostClient.command({ type: "stop_thread", threadId });
        }
      : undefined);

  const threadRef = threadId ? scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make(threadId)) : null;
  const signinPrompt = activeQuestion?.question ?? "Sign in to continue";
  const signinUrl = isSignin ? extractSafeHttpsUrl(signinPrompt) : null;
  const resolvedBotName = input.botName && input.botName.trim().length > 0 ? input.botName.trim() : "GOAT";

  const drawer = permissionRequest ? (
    <ComposerBanner.Attachment>
      <ComposerBanner.Root
        data-chat-composer-top-drawer="true"
        data-goat2-cua-dock="permission"
        variant="default"
        density="spacious"
      >
        <ComputerUsePermissionDock
          request={{
            requestId: permissionRequest.requestId,
            missingPermissions: permissionRequest.missingPermissions,
            helperUnreachable: permissionRequest.helperUnreachable,
            detail: permissionRequest.detail,
          }}
          disabled={disabled}
          responding={responding.includes(permissionRequest.requestId)}
          onOpenSettings={() => {
            if (input.onOpenComputerUseSettings) {
              input.onOpenComputerUseSettings();
            } else {
              openDefaultComputerUseSettings();
            }
          }}
          onNotNow={() => onDismiss(permissionRequest.requestId)}
          {...(input.locale ? { locale: input.locale } : {})}
        />
      </ComposerBanner.Root>
    </ComposerBanner.Attachment>
  ) : resumeRequest ? (
    <ComposerBanner.Attachment>
      <ComposerBanner.Root
        data-chat-composer-top-drawer="true"
        data-goat2-cua-dock="resume"
        variant="default"
        density="spacious"
      >
        <ComputerUseResumeDock
          request={{
            requestId: resumeRequest.requestId,
            summary: resumeRequest.summary,
            detail: resumeRequest.detail,
          }}
          disabled={disabled}
          responding={responding.includes(resumeRequest.requestId)}
          onResume={(requestId) => void send({ requestId, outcome: "accept" })}
          onKeepPaused={(requestId) => void send({ requestId, outcome: "decline" })}
          {...(input.locale ? { locale: input.locale } : {})}
        />
      </ComposerBanner.Root>
    </ComposerBanner.Attachment>
  ) : approval && cuaApprovalMeta ? (
    <ComposerBanner.Attachment>
      <ComposerBanner.Root
        data-chat-composer-top-drawer="true"
        data-goat2-cua-dock="approval"
        variant="default"
        density="spacious"
      >
        <ComputerUseApprovalDock
          request={{
            requestId: cuaApprovalMeta.requestId,
            category: cuaApprovalMeta.category,
            botName: resolvedBotName,
            target: cuaApprovalMeta.target,
            actionLabel: cuaApprovalMeta.actionLabel,
            detail: cuaApprovalMeta.detail,
            allowAlways: cuaApprovalMeta.allowAlways,
            pendingCount: dock.approvals.length,
          }}
          disabled={disabled}
          responding={responding.includes(approval.requestId)}
          onDecision={onRespondToCuaApproval}
          {...(input.locale ? { locale: input.locale } : {})}
        />
      </ComposerBanner.Root>
    </ComposerBanner.Attachment>
  ) : approval ? (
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
  ) : userInput && isSignin ? (
    <ComposerBanner.Attachment>
      <ComposerBanner.Root
        data-chat-composer-top-drawer="true"
        data-chat-composer-signin-drawer="true"
        variant="info"
        density="spacious"
      >
        <div className="flex w-full flex-col gap-2 px-3 py-2.5">
          <div className="flex items-start gap-2">
            <span className="mt-0.5 inline-flex size-4 shrink-0 items-center justify-center text-muted-foreground">
              <LockIcon className="size-4" aria-hidden />
            </span>
            <div className="min-w-0 flex-1">
              <p className="text-xs font-medium text-foreground">Sign-in needed</p>
              <p className="mt-0.5 whitespace-pre-wrap break-words text-xs text-muted-foreground">
                {signinPrompt}
              </p>
            </div>
          </div>
          <div className="flex flex-wrap items-center gap-2">
            {signinUrl ? (
              <a
                href={signinUrl}
                target="_blank"
                rel="noopener noreferrer"
                data-signin-open-url=""
                className="inline-flex h-8 shrink-0 items-center gap-1.5 rounded-lg border border-border bg-background px-2.5 text-xs font-medium text-foreground transition-colors hover:bg-accent focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
              >
                <ExternalLinkIcon className="size-3.5" aria-hidden />
                <span>Open sign-in page</span>
              </a>
            ) : null}
            <button
              type="button"
              data-signin-accept=""
              disabled={disabled || isResponding}
              onClick={() => void acceptSignin()}
              className="inline-flex h-8 shrink-0 cursor-pointer items-center rounded-lg border border-foreground bg-foreground px-3 text-xs font-medium text-background transition-opacity hover:opacity-90 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring disabled:cursor-not-allowed disabled:opacity-40"
            >
              {isResponding ? "Continuing..." : "Continue"}
            </button>
            <button
              type="button"
              data-signin-cancel=""
              disabled={disabled || isResponding}
              onClick={() => onDismiss(userInput.requestId)}
              className="inline-flex h-8 shrink-0 cursor-pointer items-center rounded-lg border border-border bg-background px-2.5 text-xs font-medium text-muted-foreground transition-colors hover:bg-accent hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring disabled:cursor-not-allowed disabled:opacity-50"
            >
              Cancel
            </button>
          </div>
        </div>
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

  const placeholder = isSignin
    ? "Confirm or cancel sign-in above to continue"
    : approval || activeQuestion
      ? decodeMsg(
          composerPlaceholder({
            approval: approval ? { supportsFeedback: approval.supportsFeedback ?? false } : null,
            question: activeQuestion,
            planFollowUp: false,
            projectSelectionRequired: false,
            showProviderUnavailable: false,
          }),
        )
      : null;

  // v1's primary button is type="submit": v1 ChatComposer's <form onSubmit> runs onSubmitMessage. GOAT 2's composer has no
  // form, so the dock brings one (display: contents, no box) around the actions.
  const primary =
    userInput && progress && !isSignin ? (
      <form
        style={{ display: "contents" }}
        onSubmit={(event) => {
          event.preventDefault();
          onAdvance();
        }}
      >
        <ComposerPrimaryActions
          compact={false}
          canOperateThread={!disabled && userInput.responseCapability === "live"}
          pendingAction={{
            questionIndex: progress.questionIndex,
            isLastQuestion: progress.isLastQuestion,
            canAdvance: progress.canAdvance,
            isResponding,
            isComplete:
              !dock.unloaded.has(userInput.requestId) &&
              buildPendingUserInputAnswers(userInput.questions, answers) !== null,
          }}
          isRunning={effectiveRunning}
          canInterrupt={Boolean(effectiveRunning && effectiveInterrupt)}
          showPlanFollowUpPrompt={false}
          promptHasText={draft.trim().length > 0}
          isSendBusy={isResponding}
          sendDisabledReason={null}
          isConnecting={false}
          isEnvironmentUnavailable={false}
          isPreparingWorktree={false}
          hasSendableContent={draft.trim().length > 0}
          onSubmitMessage={(event) => {
            event.preventDefault();
            onAdvance();
          }}
          onPreviousPendingQuestion={onPrevious}
          onInterrupt={effectiveInterrupt ?? noop}
          onImplementPlanInNewThread={input.onImplementPlanInNewThread ?? noop}
        />
      </form>
    ) : null;

  const submit = async (text: string = draft) => {
    if (permissionRequest) {
      if (text.trim().length === 0 || disabled) return false;
      return send({ requestId: permissionRequest.requestId, outcome: "cancel" });
    }
    if (resumeRequest) {
      if (text.trim().length === 0 || disabled) return false;
      return send({ requestId: resumeRequest.requestId, outcome: "decline" });
    }
    if (approval) {
      // Typing while an approval is open declines it and redirects the agent with the typed text.
      if (text.trim().length === 0 || disabled) return false;
      return send({ requestId: approval.requestId, outcome: "decline" });
    }
    if (isSignin) {
      if (!disabled) await acceptSignin();
      return false;
    }
    if (userInput) {
      if (!disabled) onAdvance();
      return false;
    }
    return true;
  };

  const cuaState: ThreadComputerUseDockState = permissionRequest
    ? "permission_needed"
    : resumeRequest
      ? "human_paused"
      : cuaApprovalMeta
        ? "approval"
        : "idle";

  return {
    active: permissionRequest || resumeRequest || approval ? "approval" : userInput ? "question" : null,
    drawer,
    placeholder,
    inputDisabled: isSignin || (activeQuestion !== null && activeQuestion.allowCustomAnswer === false),
    primary,
    onInput,
    submit,
    missingItems: dock.unloaded.size > 0,
    error,
    cuaState,
    ...(resumeRequest
      ? {
          resumeComputerUsePause: () => {
            void send({ requestId: resumeRequest.requestId, outcome: "accept" });
          },
        }
      : {}),
  };
}
