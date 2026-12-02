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
import { useEffect, useRef, useState, type KeyboardEvent, type ReactNode } from "react";
import "./dock.css";
import * as DateTime from "effect/DateTime";
import { decodeMsg } from "gt-react";
import {
  ProviderInstanceId,
  RunId,
  ThreadId,
  TurnItemId,
  type Handoff,
  type ProviderApprovalDecision,
  type RuntimeRequestId,
} from "@goat/contracts";
import type { SecretRequestAnswer } from "@goat2/contracts-rs";
import {
  buildPendingUserInputAnswers,
  setPendingUserInputCustomAnswer,
  togglePendingUserInputOptionSelection,
  type PendingUserInputDraftAnswer,
} from "@goat/client-runtime/state/user-input-draft";
import {
  seedUserInputDraftAnswers,
  type ThreadPendingApproval,
  type ThreadPendingUserInput,
} from "@goat/client-runtime/state/thread-requests";
import { readComputerUsePermissions } from "../../../../host/computerUsePermissions.ts";
import { isHelperUnreachable } from "../../../../host/computerUseViewModel.ts";
import { useOptionalHostClient } from "../../../../host/HostProvider.tsx";
import { useWebT, webT, type WebTranslationKey } from "../../../../i18n/index.ts";
import { derivePendingUserInputProgress } from "../../../pendingUserInput.ts";
import { composerPlaceholder } from "../../../composerPlaceholder.ts";
import { ComposerBanner } from "../../../components/chat/ComposerBanner.tsx";
import { ComposerPendingApprovalPanel } from "../../../components/chat/ComposerPendingApprovalPanel.tsx";
import { ComposerPendingApprovalActions } from "../../../components/chat/ComposerPendingApprovalActions.tsx";
import { ComposerPendingUserInputPanel } from "../../../components/chat/ComposerPendingUserInputPanel.tsx";
import { ComposerPrimaryActions } from "../../../components/chat/ComposerPrimaryActions.tsx";
import {
  ChevronLeftIcon,
  ChevronRightIcon,
  ExternalLinkIcon,
  LockIcon,
  ShieldIcon,
} from "../../../components/solar/index.tsx";
import { scopeThreadRef } from "@goat/client-runtime/environment";
import { HandoffCard, type HandoffResolveAction } from "../../components/chat/HandoffCard.tsx";
import { SecretRequestCard, type SecretRequestTurnItem } from "../../components/chat/SecretRequestCard.tsx";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";
import type { CodeCellApprovalMeta } from "@goat2/contracts-rs";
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
  type ComputerUsePermissionDockItem,
  type ComputerUseResumeDockItem,
  type Goat2DockHandoffEntry,
  type Goat2DockRequests,
  type Goat2DockSecretEntry,
  SINGLE_CALL_APPROVAL_DECISIONS,
  type Goat2OpenRequest,
  type Goat2Resolve,
} from "./requests.ts";
import type { TurnItem } from "../../../../host/wire.ts";

const noop = () => {};

function safeDateTime(value: string | null | undefined): DateTime.Utc {
  if (typeof value === "string" && value.trim().length > 0) {
    try {
      return DateTime.makeUnsafe(value);
    } catch {
      // Fall through to epoch sentinel for unparseable timestamps.
    }
  }
  return DateTime.makeUnsafe("1970-01-01T00:00:00.000Z");
}

function toDockSecretItem(
  threadId: string,
  entry: Goat2DockSecretEntry,
  fallbackLabel: string,
): SecretRequestTurnItem {
  const { request, secret } = entry;
  const at = safeDateTime(request.at);
  const requestKind =
    secret.kind === "login" ? "login" : secret.kind === "card" ? "card" : undefined;
  return {
    id: TurnItemId.make(request.requestId),
    threadId: ThreadId.make(threadId),
    runId: request.runId ? RunId.make(request.runId) : null,
    nodeId: null,
    providerThreadId: null,
    providerTurnId: null,
    nativeItemRef: null,
    parentItemId: null,
    ordinal: 0,
    status: "pending",
    title: null,
    startedAt: at,
    completedAt: null,
    updatedAt: at,
    type: "secret_request",
    label: secret.label.trim() || request.summary.trim() || fallbackLabel,
    reason: secret.reason,
    secretStatus: "pending",
    ...(secret.placeholder !== undefined ? { placeholder: secret.placeholder } : {}),
    ...(secret.delivery === "file" ? { delivery: "file" as const } : {}),
    ...(secret.siteOrigin !== undefined ? { siteOrigin: secret.siteOrigin } : {}),
    ...(requestKind !== undefined ? { requestKind } : {}),
  };
}

function toDockHandoff(
  threadId: string,
  entry: Goat2DockHandoffEntry,
  fallbackTitle: string,
): Handoff {
  const { request, handoff } = entry;
  const isDesktop = handoff.target.kind === "desktop";
  const path = isDesktop ? "computer_use.grant" : "handoff.browser";
  const title = handoff.title.trim() || request.summary.trim() || fallbackTitle;
  const summary = request.summary.trim();
  const reason = request.context?.trim() || (summary && summary !== title ? summary : "");
  let expiresAt: DateTime.Utc | null = null;
  if (request.expiresAt) {
    try {
      expiresAt = DateTime.makeUnsafe(request.expiresAt);
    } catch {
      expiresAt = null;
    }
  }
  return {
    handoffId: TurnItemId.make(request.requestId),
    kind: isDesktop ? "approval" : "oauth",
    title,
    reason,
    requestedBy: {
      threadId: ThreadId.make(threadId),
      providerInstanceId: ProviderInstanceId.make("goat"),
      path,
    },
    target: {
      environmentId: GOAT2_ENVIRONMENT_ID,
      path,
    },
    dedupeKey: request.requestId,
    state: "pending",
    expiresAt,
    createdAt: safeDateTime(request.at),
    actor: { type: "server" },
  };
}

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
  /** Re-checks Computer Use helper / permission readiness when "Helper did not answer" Check again is clicked. */
  readonly onCheckComputerUsePermissions?: () => void | Promise<unknown>;
  /** Optional locale override for Computer Use dock copy. */
  readonly locale?: CuaLocale;
  /** Optional Code Mode (`goat_run`) approval context panel rendered beneath the active approval row. */
  readonly renderCodeCellApproval?: (meta: CodeCellApprovalMeta) => ReactNode;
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
type UserInputQueueKind = "secret" | "handoff" | "signin" | "decision" | "resend" | "question" | "request";
type DockQueueKind = "permission" | "resume" | "approval" | UserInputQueueKind;
type DockQueueEntry =
  | { readonly kind: "permission"; readonly requestId: RuntimeRequestId; readonly item: ComputerUsePermissionDockItem }
  | { readonly kind: "resume"; readonly requestId: RuntimeRequestId; readonly item: ComputerUseResumeDockItem }
  | { readonly kind: "approval"; readonly requestId: RuntimeRequestId; readonly item: ThreadPendingApproval }
  | { readonly kind: UserInputQueueKind; readonly requestId: RuntimeRequestId; readonly item: ThreadPendingUserInput };

const DOCK_QUEUE_TYPE_LABEL_KEYS: Readonly<Record<DockQueueKind, WebTranslationKey>> = {
  permission: "dock.pager.type.permission", resume: "dock.pager.type.resume",
  approval: "dock.approval.header", secret: "dock.secret.header",
  handoff: "dock.handoff.header", signin: "dock.pager.type.signin",
  decision: "dock.decision.header", resend: "dock.pager.type.resend",
  question: "dock.question.header", request: "dock.request.header",
};
const USER_INPUT_PRIORITY: Readonly<Record<UserInputQueueKind, number>> = {
  secret: 3, handoff: 4, signin: 5, decision: 6, resend: 7, question: 8, request: 9,
};

function classifyUserInputKind(requestId: string, dock: Goat2DockRequests): UserInputQueueKind {
  if (dock.secretRequests.has(requestId)) return "secret";
  if (dock.handoffRequests.has(requestId)) return "handoff";
  if (dock.signinRequests.has(requestId)) return "signin";
  if (dock.decisionOptionIds.has(requestId)) return "decision";
  if (dock.resendRequests.has(requestId)) return "resend";
  return dock.unloaded.has(requestId) ? "request" : "question";
}

function buildUnifiedDockQueue(dock: Goat2DockRequests): ReadonlyArray<DockQueueEntry> {
  const sortedInputs = dock.userInputs
    .map((item, order) => {
      const kind = classifyUserInputKind(item.requestId, dock);
      return { kind, requestId: item.requestId, item, priority: USER_INPUT_PRIORITY[kind], order };
    })
    .sort((a, b) => a.priority - b.priority || a.order - b.order);
  return [
    ...dock.computerUsePermissions.map((item) => ({ kind: "permission" as const, requestId: item.requestId, item })),
    ...dock.computerUseResumes.map((item) => ({ kind: "resume" as const, requestId: item.requestId, item })),
    ...dock.approvals.map((item) => ({ kind: "approval" as const, requestId: item.requestId, item })),
    ...sortedInputs.map(({ kind, requestId, item }) => ({ kind, requestId, item })),
  ];
}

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
  const t = useWebT();
  const suspended = input.suspended === true;
  const dock = dockRequests(input.openRequests, input.requestItems);
  const queue = buildUnifiedDockQueue(dock);
  const [drafts, setDrafts] = useState<Drafts>({});
  const draftsRef = useRef<Drafts>(drafts);
  draftsRef.current = drafts;
  const [indexes, setIndexes] = useState<Record<string, number>>({});
  const [selection, setSelection] = useState<{
    readonly threadId: string | null;
    readonly requestId: string | null;
  }>({ threadId, requestId: null });
  const activeIndexRef = useRef(0);
  const prevPagerBtnRef = useRef<HTMLButtonElement | null>(null);
  const nextPagerBtnRef = useRef<HTMLButtonElement | null>(null);
  const [responding, setResponding] = useState<ReadonlyArray<string>>([]);
  const [checkingPermissions, setCheckingPermissions] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const inFlight = useRef(new Set<string>());
  const checkSeqRef = useRef(0);

  const scopedSelection =
    selection.threadId === threadId ? selection : { threadId, requestId: null };
  const activeIndex = (() => {
    if (queue.length === 0) return -1;
    if (scopedSelection.requestId !== null) {
      const found = queue.findIndex((entry) => entry.requestId === scopedSelection.requestId);
      if (found !== -1) return found;
      return Math.min(activeIndexRef.current, queue.length - 1);
    }
    return 0;
  })();
  activeIndexRef.current = activeIndex >= 0 ? activeIndex : 0;
  const activeEntry = activeIndex >= 0 ? (queue[activeIndex] ?? null) : null;

  const permissionRequest = activeEntry?.kind === "permission" ? activeEntry.item : null;
  const resumeRequest = activeEntry?.kind === "resume" ? activeEntry.item : null;
  const approval = activeEntry?.kind === "approval" ? activeEntry.item : null;
  const cuaApprovalMeta = approval ? (dock.computerUseApprovals.get(approval.requestId) ?? null) : null;
  const userInput =
    activeEntry &&
    activeEntry.kind !== "permission" &&
    activeEntry.kind !== "resume" &&
    activeEntry.kind !== "approval"
      ? activeEntry.item
      : null;
  const isSignin = userInput !== null && dock.signinRequests.has(userInput.requestId);
  const secretEntry = userInput !== null ? (dock.secretRequests.get(userInput.requestId) ?? null) : null;
  const handoffEntry = userInput !== null ? (dock.handoffRequests.get(userInput.requestId) ?? null) : null;
  const isSecret = secretEntry !== null;
  const isHandoff = handoffEntry !== null;
  const isSpecialDrawer = isSignin || isSecret || isHandoff;
  const requestKey = userInput?.requestId ?? null;
  const answersOf = (d: Drafts, key: string, questions: NonNullable<typeof userInput>["questions"]) =>
    seedUserInputDraftAnswers(questions, d[key] ?? {}) as Record<string, PendingUserInputDraftAnswer>;
  const answers = userInput ? answersOf(drafts, userInput.requestId, userInput.questions) : {};
  const currentQuestionIndex = requestKey ? (indexes[requestKey] ?? 0) : 0;
  const progress = userInput ? derivePendingUserInputProgress(userInput.questions, answers, currentQuestionIndex) : null;
  const activeQuestion = progress?.activeQuestion ?? null;
  const activeRequestId = permissionRequest?.requestId ?? resumeRequest?.requestId ?? approval?.requestId ?? requestKey;
  const activeRequestIdRef = useRef<string | null>(activeRequestId);
  activeRequestIdRef.current = activeRequestId;

  // Who owns the composer text: the person's message (null), the active question's answer (its key), or something else
  // for now (suspended, sign-in confirmation, masked secret form, or handoff drawer). Entering a question keeps the
  // message aside; leaving brings it back; secret and handoff drawers never touch the composer draft.
  const mode =
    suspended || isSpecialDrawer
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
    checkSeqRef.current += 1;
    setCheckingPermissions(false);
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
    if (isSpecialDrawer) return;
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
    const allowedDecisions = dock.codeCellApprovals.has(requestId)
      ? SINGLE_CALL_APPROVAL_DECISIONS
      : KNOWN_APPROVAL_DECISIONS;
    if (!allowedDecisions.has(decision)) return; // never send a decision this client does not allow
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
    if (!userInput || !progress || isSpecialDrawer) return;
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

  const handleCheckAgain = async (requestId: RuntimeRequestId) => {
    if (input.disabled === true || checkingPermissions || inFlight.current.has(requestId)) return;
    const seq = checkSeqRef.current + 1;
    checkSeqRef.current = seq;
    setError(null);
    setCheckingPermissions(true);
    try {
      if (input.onCheckComputerUsePermissions) {
        await input.onCheckComputerUsePermissions();
        return;
      }
      if (hostClient !== null && typeof hostClient.command === "function") {
        const perms = await readComputerUsePermissions(true, (body) => hostClient.command(body));
        if (checkSeqRef.current !== seq || activeRequestIdRef.current !== requestId) return;
        if (perms === null) {
          setError(webT("cua.checkPermissions.failed", undefined, input.locale));
          return;
        }
        if (isHelperUnreachable(perms)) {
          setError(webT("cua.checkPermissions.helperUnreachable", undefined, input.locale));
          return;
        }
        if (perms.state === "ready") {
          await send({ requestId, outcome: "accept" });
          return;
        }
        setError(webT("cua.checkPermissions.stillNeeded", undefined, input.locale));
        return;
      }
      await send({ requestId, outcome: "accept" });
    } catch (err: unknown) {
      if (checkSeqRef.current !== seq || activeRequestIdRef.current !== requestId) return;
      setError(
        err instanceof Error
          ? err.message
          : webT("cua.checkPermissions.failed", undefined, input.locale),
      );
    } finally {
      if (checkSeqRef.current === seq) {
        setCheckingPermissions(false);
      }
    }
  };

  const disabled = input.disabled === true;
  const isResponding = userInput ? responding.includes(userInput.requestId) : false;

  const acceptSignin = async () => {
    if (!userInput || !isSignin || disabled || isResponding) return;
    // Sign-in confirmation uses outcome "accept" with no answers payload so no secrets ever enter the thread log.
    await send({ requestId: userInput.requestId, outcome: "accept" });
  };

  const submitSecretAnswer = async (answer: SecretRequestAnswer) => {
    const failureMessage =
      answer.type === "decline" ? t("secret.error.decline") : t("dock.error.secretUnavailable");
    if (!userInput || !secretEntry || disabled) {
      throw new Error(failureMessage);
    }
    if (!threadId || !hostClient) {
      throw new Error(failureMessage);
    }
    const targetRequestId = userInput.requestId;
    if (inFlight.current.has(targetRequestId)) return;
    inFlight.current.add(targetRequestId);
    setResponding((r) => [...r, targetRequestId]);
    setError(null);
    let accepted = false;
    try {
      const result =
        typeof hostClient.answerSecretRequest === "function"
          ? await hostClient.answerSecretRequest({
              threadId,
              requestId: targetRequestId,
              answer,
            })
          : await hostClient.command({
              type: "answer_secret_request",
              threadId,
              requestId: targetRequestId,
              answer,
            });
      if (!result.ok) {
        throw new Error(result.error?.message || failureMessage);
      }
      accepted = true;
    } finally {
      if (!accepted) {
        inFlight.current.delete(targetRequestId);
        setResponding((r) => r.filter((id) => id !== targetRequestId));
      }
    }
  };

  const declineSecretRequest = async () => {
    // Secret requests are declined exclusively via answer_secret_request { type: "decline" };
    // the host rejects all resolve_request outcomes for RequestKind::Secret.
    await submitSecretAnswer({ type: "decline" });
  };

  const takeOverHandoff = async () => {
    if (!userInput || !handoffEntry || disabled || !threadId || !hostClient) {
      throw new Error(t("dock.error.handoffTakeOverFailed"));
    }
    const result =
      typeof hostClient.handoffTakeOver === "function"
        ? await hostClient.handoffTakeOver({
            threadId,
            requestId: userInput.requestId,
          })
        : await hostClient.command({
            type: "handoff_take_over",
            threadId,
            requestId: userInput.requestId,
          });
    if (!result.ok) {
      throw new Error(result.error?.message || t("dock.error.handoffTakeOverFailed"));
    }
  };

  const resolveHandoff = async (outcome: HandoffResolveAction) => {
    if (!userInput || !handoffEntry || disabled) {
      throw new Error(t("handoff.error.update"));
    }
    const ok = await send({ requestId: userInput.requestId, outcome });
    if (!ok) {
      throw new Error(t("handoff.error.update"));
    }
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
  const effectiveImplementPlanInNewThread = input.onImplementPlanInNewThread;

  const threadRef = threadId ? scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make(threadId)) : null;
  const signinPrompt = activeQuestion?.question ?? t("dock.signin.defaultPrompt");
  const signinUrl = isSignin ? extractSafeHttpsUrl(signinPrompt) : null;
  const activeCodeCellMeta = approval ? (dock.codeCellApprovals.get(approval.requestId) ?? null) : null;
  const canTakeOverHandoff = Boolean(
    handoffEntry &&
      threadId !== null &&
      hostClient !== null &&
      (typeof hostClient.handoffTakeOver === "function" || typeof hostClient.command === "function"),
  );
  const resolvedBotName = input.botName && input.botName.trim().length > 0 ? input.botName.trim() : "GOAT";
  const selectQueueIndex = (nextIndex: number, focusEdge?: "prev" | "next") => {
    if (queue.length === 0) return;
    const clamped = Math.max(0, Math.min(nextIndex, queue.length - 1));
    const target = queue[clamped];
    if (!target) return;
    setSelection({ threadId, requestId: target.requestId });
    if (focusEdge === "next" && clamped === queue.length - 1) {
      queueMicrotask(() => prevPagerBtnRef.current?.focus());
    } else if (focusEdge === "prev" && clamped === 0) {
      queueMicrotask(() => nextPagerBtnRef.current?.focus());
    }
  };
  const canPagePrev = activeIndex > 0;
  const canPageNext = activeIndex >= 0 && activeIndex < queue.length - 1;
  const handlePagerKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
    if (event.key === "ArrowLeft") {
      event.preventDefault();
      if (canPagePrev) selectQueueIndex(activeIndex - 1, "prev");
    } else if (event.key === "ArrowRight") {
      event.preventDefault();
      if (canPageNext) selectQueueIndex(activeIndex + 1, "next");
    } else if (event.key === "Home") {
      event.preventDefault();
      selectQueueIndex(0, "prev");
    } else if (event.key === "End") {
      event.preventDefault();
      selectQueueIndex(queue.length - 1, "next");
    }
  };
  const pagerBtnClass =
    "inline-flex size-6 shrink-0 cursor-pointer items-center justify-center rounded-md text-muted-foreground transition-colors hover:bg-accent hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring disabled:cursor-not-allowed disabled:opacity-40";
  const pagerHeader =
    queue.length > 1 && activeEntry !== null ? (
      <div
        role="group"
        aria-label={t("dock.pager.aria")}
        data-dock-pager=""
        data-dock-pager-index={String(activeIndex + 1)}
        data-dock-pager-total={String(queue.length)}
        onKeyDown={handlePagerKeyDown}
        className="flex items-center justify-between gap-2 border-b border-border/60 px-3 py-1.5 text-xs text-muted-foreground"
      >
        <button
          ref={prevPagerBtnRef}
          type="button"
          data-dock-pager-prev=""
          aria-label={t("dock.pager.prevAria")}
          disabled={!canPagePrev}
          onClick={() => selectQueueIndex(activeIndex - 1, "prev")}
          className={pagerBtnClass}
        >
          <ChevronLeftIcon aria-hidden="true" className="size-3.5" />
        </button>
        <span
          data-dock-pager-label=""
          aria-live="polite"
          className="min-w-0 truncate font-medium tabular-nums text-foreground/90"
        >
          {t("dock.pager.label", {
            index: activeIndex + 1,
            total: queue.length,
            type: t(DOCK_QUEUE_TYPE_LABEL_KEYS[activeEntry.kind]),
          })}
        </span>
        <button
          ref={nextPagerBtnRef}
          type="button"
          data-dock-pager-next=""
          aria-label={t("dock.pager.nextAria")}
          disabled={!canPageNext}
          onClick={() => selectQueueIndex(activeIndex + 1, "next")}
          className={pagerBtnClass}
        >
          <ChevronRightIcon aria-hidden="true" className="size-3.5" />
        </button>
      </div>
    ) : null;

  const wrapDrawer = (
    body: ReactNode,
    opts: {
      readonly variant: "default" | "warning" | "info";
      readonly density?: "default" | "spacious";
      readonly attrs?: Readonly<Record<string, string>>;
    },
  ) => (
    <ComposerBanner.Attachment>
      <ComposerBanner.Root
        data-chat-composer-top-drawer="true"
        variant={opts.variant}
        density={opts.density ?? "spacious"}
        {...opts.attrs}
      >
        {pagerHeader}
        {body}
      </ComposerBanner.Root>
    </ComposerBanner.Attachment>
  );

  const drawer = permissionRequest
    ? wrapDrawer(
        <ComputerUsePermissionDock
          request={{
            requestId: permissionRequest.requestId,
            missingPermissions: permissionRequest.missingPermissions,
            helperUnreachable: permissionRequest.helperUnreachable,
            detail: permissionRequest.detail,
          }}
          disabled={disabled}
          responding={responding.includes(permissionRequest.requestId) || checkingPermissions}
          onOpenSettings={() => {
            if (input.onOpenComputerUseSettings) {
              input.onOpenComputerUseSettings();
            } else {
              openDefaultComputerUseSettings();
            }
          }}
          onCheckAgain={() => {
            void handleCheckAgain(permissionRequest.requestId);
          }}
          onNotNow={() => onDismiss(permissionRequest.requestId)}
          {...(input.locale ? { locale: input.locale } : {})}
        />,
        { variant: "default", attrs: { "data-goat2-cua-dock": "permission" } },
      )
    : resumeRequest
      ? wrapDrawer(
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
          />,
          { variant: "default", attrs: { "data-goat2-cua-dock": "resume" } },
        )
      : approval && cuaApprovalMeta
        ? wrapDrawer(
            <ComputerUseApprovalDock
              request={{
                requestId: cuaApprovalMeta.requestId,
                category: cuaApprovalMeta.category,
                botName: resolvedBotName,
                target: cuaApprovalMeta.target,
                actionLabel: cuaApprovalMeta.actionLabel,
                detail: cuaApprovalMeta.detail,
                allowAlways: cuaApprovalMeta.allowAlways,
                pendingCount: queue.length > 1 ? 1 : dock.approvals.length,
              }}
              disabled={disabled}
              responding={responding.includes(approval.requestId)}
              onDecision={onRespondToCuaApproval}
              {...(input.locale ? { locale: input.locale } : {})}
            />,
            { variant: "default", attrs: { "data-goat2-cua-dock": "approval" } },
          )
        : approval
          ? wrapDrawer(
              <>
              <ComposerBanner.Row layout="approval" data-chat-composer-collapsed-controls="true">
                <ComposerBanner.Icon>
                  <ShieldIcon />
                </ComposerBanner.Icon>
                <ComposerBanner.Content>
                  <ComposerPendingApprovalPanel
                    approval={approval}
                    pendingCount={queue.length > 1 ? 1 : dock.approvals.length}
                  />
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
              {activeCodeCellMeta && input.renderCodeCellApproval ? (
                <div data-code-cell-approval-drawer="" style={{ paddingInline: 12, paddingBottom: 10 }}>
                  {input.renderCodeCellApproval(activeCodeCellMeta)}
                </div>
              ) : null}
              </>,
              { variant: "warning" },
            )
          : userInput && secretEntry
            ? wrapDrawer(
                <SecretRequestCard
                  key={userInput.requestId}
                  environmentId={GOAT2_ENVIRONMENT_ID}
                  item={toDockSecretItem(threadId ?? "pending", secretEntry, t("dock.secret.header"))}
                  visibility="local"
                  layout="dock"
                  disabled={disabled}
                  onSubmit={submitSecretAnswer}
                  onDecline={declineSecretRequest}
                />,
                { variant: "info", attrs: { "data-chat-composer-secret-drawer": "true" } },
              )
            : userInput && handoffEntry
              ? wrapDrawer(
                  <HandoffCard
                    key={userInput.requestId}
                    environmentId={GOAT2_ENVIRONMENT_ID}
                    handoff={toDockHandoff(threadId ?? "pending", handoffEntry, t("dock.handoff.header"))}
                    inherited={false}
                    layout="dock"
                    offline={disabled}
                    location={handoffEntry.handoff.location}
                    {...(canTakeOverHandoff ? { onTakeOver: takeOverHandoff } : {})}
                    onResolve={resolveHandoff}
                  />,
                  { variant: "info", attrs: { "data-chat-composer-handoff-drawer": "true" } },
                )
              : userInput && isSignin
                ? wrapDrawer(
                    <div className="flex w-full flex-col gap-2 px-3 py-2.5">
                      <div className="flex items-start gap-2">
                        <span className="mt-0.5 inline-flex size-4 shrink-0 items-center justify-center text-muted-foreground">
                          <LockIcon className="size-4" aria-hidden />
                        </span>
                        <div className="min-w-0 flex-1">
                          <p className="text-xs font-medium text-foreground">{t("dock.signin.header")}</p>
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
                            <span>{t("dock.signin.openPage")}</span>
                          </a>
                        ) : null}
                        <button
                          type="button"
                          data-signin-accept=""
                          disabled={disabled || isResponding}
                          onClick={() => void acceptSignin()}
                          className="inline-flex h-8 shrink-0 cursor-pointer items-center rounded-lg border border-foreground bg-foreground px-3 text-xs font-medium text-background transition-opacity hover:opacity-90 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring disabled:cursor-not-allowed disabled:opacity-40"
                        >
                          {isResponding ? t("dock.signin.continuing") : t("dock.signin.continue")}
                        </button>
                        <button
                          type="button"
                          data-signin-cancel=""
                          disabled={disabled || isResponding}
                          onClick={() => onDismiss(userInput.requestId)}
                          className="inline-flex h-8 shrink-0 cursor-pointer items-center rounded-lg border border-border bg-background px-2.5 text-xs font-medium text-muted-foreground transition-colors hover:bg-accent hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring disabled:cursor-not-allowed disabled:opacity-50"
                        >
                          {t("dock.signin.cancel")}
                        </button>
                      </div>
                    </div>,
                    { variant: "info", attrs: { "data-chat-composer-signin-drawer": "true" } },
                  )
                : userInput && threadRef
                  ? wrapDrawer(
                      <ComposerPendingUserInputPanel
                        pendingUserInputs={[userInput]}
                        cwd={undefined}
                        threadRef={threadRef}
                        disabled={disabled}
                        respondingRequestIds={responding as RuntimeRequestId[]}
                        answers={answers}
                        questionIndex={progress?.questionIndex ?? 0}
                        onToggleOption={onToggleOption}
                        onAdvance={onAdvance}
                        onDismiss={onDismiss}
                      />,
                      { variant: "info", density: "default" },
                    )
                  : null;

  const placeholder = isSecret
    ? t("dock.secret.placeholder")
    : isHandoff
      ? t("dock.handoff.placeholder")
      : isSignin
        ? t("dock.signin.placeholder")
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
    userInput && progress && !isSpecialDrawer ? (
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
          onImplementPlanInNewThread={effectiveImplementPlanInNewThread ?? noop}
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
    if (isSecret || isHandoff) {
      return false;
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

  const cuaPermissionOpen = permissionRequest ?? dock.computerUsePermissions[0] ?? null;
  const cuaResumeOpen = resumeRequest ?? dock.computerUseResumes[0] ?? null;
  const cuaState: ThreadComputerUseDockState = cuaPermissionOpen
    ? "permission_needed"
    : cuaResumeOpen
      ? "human_paused"
      : cuaApprovalMeta || dock.computerUseApprovals.size > 0
        ? "approval"
        : "idle";

  return {
    active: permissionRequest || resumeRequest || approval ? "approval" : userInput ? "question" : null,
    drawer,
    placeholder,
    inputDisabled: isSpecialDrawer || (activeQuestion !== null && activeQuestion.allowCustomAnswer === false),
    primary,
    onInput,
    submit,
    missingItems: dock.unloaded.size > 0,
    error,
    cuaState,
    ...(cuaResumeOpen
      ? { resumeComputerUsePause: () => void send({ requestId: cuaResumeOpen.requestId, outcome: "accept" }) }
      : {}),
  };
}
