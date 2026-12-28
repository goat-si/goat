// GOAT 2 seam (lane F, needs-you dock): the composer's top drawer for GOAT 2's open requests,
// with v1's own panels and answer helpers. The drawer markup is v1 ChatComposer.tsx's top drawer @916b5cc
// (ComposerBanner.Attachment / Root / Row, spacious for an approval, whose sign and label carry the warning color, info for questions); the answer state is
// v1 usePendingThreadRequests.ts's (drafts per request, question index, responding ids), without v1's draft store:
// - one request at a time, approvals first, then questions oldest first (v1 pendingApprovals[0] / pendingUserInputs);
// - while a question is active the composer input is that question's free-text answer (v1
//   setPendingUserInputCustomAnswer, written from the input's change, onInput); the person's unsent message is kept
//   aside and comes back when no question is active (v1 keeps the prompt apart from the pending answer); a
//   choice-only question disables the input; placeholders are v1 composerPlaceholder; initialAnswer seeds the draft
//   (v1 seedUserInputDraftAnswers);
// - typed answers and the message set aside outlive the chat across a task switch (keptDocks.ts, GOAT 1 #3474);
// - while a sign-in request is active, a dedicated confirmation drawer lets the person continue (outcome: accept)
//   or cancel (outcome: cancel) with NO answers payload so credentials are never logged into the thread log;
// - the composer's primary button is v1 ComposerPrimaryActions (Previous / Next question / Submit answer(s));
// - sending while an approval is open declines it, then the typed text goes to the agent (v1's decline + redirect);
// - answers go back once (guarded) with resolve_request; a dismiss sends cancel; a request whose item is not loaded
//   is never answered (requests.ts unloaded).
import { useEffect, useRef, useState, useSyncExternalStore, type KeyboardEvent, type ReactNode } from "react";
import { raise } from "../lib/raise.ts";
import { useRenderPhase } from "../lib/renderPhase.ts";
import { useLatestRef } from "../lib/useLatest.ts";
import "./dock.css";
import { decodeMsg } from "gt-react";
import {
  ThreadId,
  type ProviderApprovalDecision,
  type RuntimeRequestId,
} from "@goat2/contracts";
import type { MachineRef, SecretRequestAnswer } from "@goat2/contracts-rs";
import {
  buildPendingUserInputAnswers,
  setPendingUserInputCustomAnswer,
  togglePendingUserInputOptionSelection,
  type PendingUserInputDraftAnswer,
} from "@goat2/client/user-input-draft";
import { seedUserInputDraftAnswers } from "@goat2/client/user-input-draft";
import { useOptionalHostClient } from "../host/HostProvider.tsx";
import { threadKey, threadKeyParts } from "../host/threadIdentity.ts";
import { useWebT, webT } from "../i18n/index.ts";
import { dockPlaceholder } from "./dockPlaceholder.ts";
import { checkPermissionsAgain, sendSecretAnswer } from "./requestDockRequests.ts";
import { useNavigate } from "../npm-shims/tanstack-react-router";
import { derivePendingUserInputProgress } from "../pendingUserInput.ts";
import { composerPlaceholder } from "../composerPlaceholder.ts";
import { keepDock, keptDock, keptDocks, useDockLoading, type DockDrafts } from "./keptDocks.ts";
import { DockArrivalRegion, DockNewMark, DockPendingList } from "./DockPendingList.tsx";
import { NO_ARRIVALS, nextArrivals } from "./pendingArrivals.ts";
import { ComposerBanner } from "../components/chat/ComposerBanner.tsx";
import {
  ComposerPendingApprovalActions,
  ComposerPendingApprovalPanel,
  ComposerPendingUserInputPanel,
  ComputerUseApprovalDock,
  ComputerUsePermissionDock,
  ComputerUseResumeDock,
  HandoffCard,
} from "./deferredDockPanels.tsx";
import { ComposerPrimaryActions } from "../components/chat/ComposerPrimaryActions.tsx";
import { ShieldIcon } from "../components/solar/index.tsx";
import {
  buildUnifiedDockQueue,
  DOCK_QUEUE_TYPE_LABEL_KEYS,
  DockDeferredCap,
  DockExpandedStack,
  DockQueueHeader,
  DockSigninDrawer,
  dockQueueSummary,
  openDefaultComputerUseSettings,
  type DockQueueEntry,
} from "./DockQueueChrome.tsx";
import { scopeThreadRef } from "@goat2/client/scoped-refs";
import type { HandoffResolveAction } from "../components/chat/HandoffCard.tsx";
import { SecretRequestCard } from "../secrets/deferredSecretRequestCard.tsx";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";
import type { CodeCellApprovalMeta } from "@goat2/contracts-rs";
import type { ComputerUseApprovalDecision } from "../cua/ComputerUseApprovalDock.tsx";
import type { ThreadComputerUseDockState } from "../cua/ThreadComputerUseStrip.tsx";
import type { CuaLocale } from "../cua/cuaCopy.ts";
import {
  dockRequests,
  KNOWN_APPROVAL_DECISIONS,
  resolveBody,
  SINGLE_CALL_APPROVAL_DECISIONS,
  type Goat2OpenRequest,
  type Goat2Resolve,
} from "./requests.ts";
import type { TurnItem } from "../host/wire.ts";
import { extractSafeHttpsUrl, toDockSecretItem, toSecretHostFacts } from "./dockItems.ts";
import { DockHandoffCard } from "./DockHandoffCard.tsx";
import { useImeSafeFormProps } from "../ui-state/imeForm.ts";

const noop = () => {};

export type Goat2ResolveRequest = { readonly requestId: string } & (
  | Goat2Resolve
  | { readonly outcome: ProviderApprovalDecision }
  | { readonly outcome: "cancel" }
);

export interface V1RequestDockInput {
  readonly threadId: string | null;
  /** Target machine for remote thread commands (answer_secret_request, handoff_take_over, stop_thread). */
  readonly machine?: MachineRef;
  /** Where typed answers are kept across a remount; the thread id when absent (a remote thread adds its machine). */
  readonly draftScope?: string | null;
  /** The draft store key that keeps them beyond this page as well (keptDocks.ts); absent: this page only. */
  readonly keptDraftKey?: string | null; readonly messageDraftKey?: string | null; // keptDocks.ts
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
  /** The host takes a typed answer to a durable decision (host_status decisionFreeText): a decision then takes the
   * person's own words in the composer as well as an option. */
  readonly decisionFreeText?: boolean;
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
  /** List every open request (bot chat) in place of the pager; an arrival is marked and never takes the composer. */
  readonly pendingList?: boolean;
  /** Optional Code Mode (`goat_run`) approval context panel rendered beneath the active approval row. */
  readonly renderCodeCellApproval?: (meta: CodeCellApprovalMeta) => ReactNode;
}

export interface V1RequestDock {
  /** What the dock holds now. */
  readonly active: "approval" | "question" | null;
  /** The active request id driving live-region re-announcements when sequential requests arrive. */
  readonly activeRequestId: string | null;
  /** The top drawer (render it inside the composer frame, above the input), or null. */
  readonly drawer: ReactNode;
  /** The polite region that names an arrival (pendingList), rendered outside the drawer so it is always there. */
  readonly arrival: ReactNode;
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

type Drafts = DockDrafts;

const NO_HOST_SUBSCRIBE = () => () => {};

export function useV1RequestDock(input: V1RequestDockInput): V1RequestDock {
  const imeForm = useImeSafeFormProps();
  const { threadId, resolve, draft, setDraft } = input;
  const keepKey = input.draftScope ?? threadId;
  const loading = useDockLoading(input.keptDraftKey);
  // Its values only: a kept dock this chat held on to would keep the chat before it alive, and that one the chat before.
  const [kept] = useState(() => {
    const dock = keepKey === null || loading ? undefined : keptDock(keepKey, input.keptDraftKey);
    return dock && { drafts: dock.drafts, indexes: dock.indexes, message: dock.message, shownMode: dock.shownMode };
  });
  const loadedKey = useRef(loading ? undefined : keepKey);
  const hostClient = useOptionalHostClient();
  const navigate = useNavigate();
  const t = useWebT();
  const suspended = input.suspended === true || loading;
  const dock = dockRequests(input.openRequests, input.requestItems, { decisionFreeText: input.decisionFreeText === true });
  const queue = buildUnifiedDockQueue(dock);
  const [drafts, setDrafts] = useState<Drafts>(() => kept?.drafts ?? {});
  const draftsRef = useRef<Drafts>(drafts);
  const [indexes, setIndexes] = useState<Record<string, number>>(() => kept?.indexes ?? {});
  const shownMode = useRef<string | null>(kept?.shownMode ?? null);
  const message = useRef<string | null>(kept?.message ?? null);
  // The same mounted chat now shows another thread (a bot's new session): that thread's own kept answers, never the
  // previous one's (review P2 on 6899cd256). Who owns the composer text (shownMode, message) stays: the composer is the chat's.
  // The draft and loaded-key refs are written during render on purpose, as before this hook compiled.
  const keySwitch = useRenderPhase(() => {
    draftsRef.current = drafts;
    if (loading || loadedKey.current === keepKey) return null;
    const next = keepKey === null ? undefined : keptDock(keepKey, input.keptDraftKey);
    if (loadedKey.current === undefined) [message.current, shownMode.current] = [next?.message ?? null, next?.shownMode ?? null];
    loadedKey.current = keepKey;
    draftsRef.current = next?.drafts ?? {};
    return { drafts: draftsRef.current, indexes: next?.indexes ?? {} };
  });
  if (keySwitch !== null) {
    setDrafts(keySwitch.drafts);
    setIndexes(keySwitch.indexes);
  }
  const [selection, setSelection] = useState<{
    readonly threadId: string | null;
    readonly requestId: string | null;
  }>({ threadId, requestId: null });
  const [expandedAllState, setExpandedAllState] = useState<{
    readonly threadId: string | null;
    readonly expanded: boolean;
  }>({ threadId, expanded: false });
  const [deferState, setDeferState] = useState<{
    readonly threadId: string | null;
    readonly reason: "manual" | "typing" | null;
    readonly knownIds: ReadonlyArray<string>;
    /** The request that was open when the dock was folded. */
    readonly openId?: string | null;
  }>({ threadId, reason: null, knownIds: [] });
  const activeIndexRef = useRef(0);
  const prevPagerBtnRef = useRef<HTMLButtonElement | null>(null);
  const nextPagerBtnRef = useRef<HTMLButtonElement | null>(null);
  const [responding, setResponding] = useState<ReadonlyArray<string>>([]);
  const [checkingPermissions, setCheckingPermissions] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const inFlight = useRef(new Set<string>());
  const checkSeqRef = useRef(0);

  const queueIds = queue.map((entry) => entry.requestId);
  // A listing dock stays folded and marks the arrival on its cap: unfolding would hand a question the message being typed.
  const listing = input.pendingList === true;
  const hasNewSinceDefer =
    !listing &&
    deferState.reason !== null &&
    queueIds.some((id) => !deferState.knownIds.includes(id));
  const typingDraftCleared =
    deferState.reason === "typing" && draft.trim().length === 0;
  if (
    deferState.reason !== null &&
    (deferState.threadId !== threadId ||
      (queue.length === 0 && !(listing && input.disabled === true)) || // a reconnect empties the list for a moment
      hasNewSinceDefer ||
      typingDraftCleared)
  ) {
    setDeferState({ threadId, reason: null, knownIds: [] });
  }
  const isDeferred =
    queue.length > 0 &&
    deferState.threadId === threadId &&
    deferState.reason !== null &&
    !hasNewSinceDefer &&
    !typingDraftCleared;
  const expandedAll =
    !listing &&
    queue.length > 1 &&
    expandedAllState.threadId === threadId &&
    expandedAllState.expanded;

  const [arrivalState, setArrivals] = useState(NO_ARRIVALS);
  const keptArrivals = listing && arrivalState.scope !== keepKey && keepKey !== null ? keptDocks.get(keepKey)?.arrivals : undefined;
  const arrivals = listing
    ? nextArrivals(keptArrivals ?? arrivalState, { scope: keepKey, ids: queueIds, paused: input.disabled === true, deferred: isDeferred })
    : arrivalState;
  if (arrivals !== arrivalState) setArrivals(arrivals);
  const scopedSelection = listing
    ? { threadId, requestId: arrivals.activeId }
    : selection.threadId === threadId ? selection : { threadId, requestId: null };
  // The last active index is read and written during render, as before this hook compiled.
  const activeIndex = useRenderPhase(() => {
    const index = (() => {
      if (queue.length === 0) return -1;
      if (scopedSelection.requestId !== null) {
        const found = queue.findIndex((entry) => entry.requestId === scopedSelection.requestId);
        if (found !== -1) return found;
        return Math.min(activeIndexRef.current, queue.length - 1);
      }
      return 0;
    })();
    activeIndexRef.current = index >= 0 ? index : 0;
    return index;
  });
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
  const activeRequestIdRef = useLatestRef<string | null>(activeRequestId);

  // Who owns the composer text: the person's message (null), the active question's answer (its key), or something else
  // for now (suspended, sign-in confirmation, masked secret form, or handoff drawer). Entering a question keeps the
  // message aside; leaving brings it back; secret and handoff drawers never touch the composer draft.
  const mode = suspended
    ? "suspended"
    : isDeferred
      ? null
      : isSpecialDrawer
        ? "suspended"
        : requestKey && activeQuestion
          ? `${keepKey ?? ""}|${requestKey}:${activeQuestion.id}` // another thread's question is another owner
          : null;
  // Declared before the effect that calls it (React Compiler refuses a use before the declaration).
  function swapComposerText() {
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
  }
  // ratchet-allow react-effect-hooks -- swaps composer draft buffer when entering/leaving an active pending question
  useEffect(() => {
    swapComposerText();
    // After every commit: what this dock holds now is what a remount finds (#3474).
    if (keepKey !== null && !loading) {
      const now = { drafts: draftsRef.current, indexes, message: message.current, shownMode: shownMode.current, arrivals: listing ? arrivals : keptDocks.get(keepKey)?.arrivals, own: message.current ?? draft, messageDraftKey: input.messageDraftKey, ...(message.current !== null && !input.messageDraftKey ? { restore: setDraft } : {}) };
      keepDock(keepKey, now, input.keptDraftKey, input.disabled === true ? null : input.openRequests);
    }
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
    if (isDeferred) {
      setDraft(text);
      if (
        !suspended &&
        !userInput &&
        text.trim().length === 0 &&
        deferState.threadId === threadId &&
        deferState.reason === "typing"
      ) {
        setDeferState({ threadId, reason: null, knownIds: [] });
      }
      return;
    }
    if (isSpecialDrawer) return;
    setDraft(text);
    // Composer typing deferral: when a non-question drawer is open and the user starts typing in the composer,
    // fold the drawer into a quiet 1-line cap without stealing focus; clearing text unfolds a typing-deferred dock.
    if (!suspended && !userInput && queue.length > 0 && text.trim().length > 0) {
      setDeferState({ threadId, reason: "typing", knownIds: queueIds, openId: activeRequestId });
    }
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
    const meta = dock.computerUseApprovals.get(requestId);
    if (!meta) return;
    const outcome: ProviderApprovalDecision =
      decision === "allow_once"
        ? "accept"
        : decision === "always_allow"
          ? meta.acceptAlwaysDecision
          : "decline";
    const allowedDecisions = dock.codeCellApprovals.has(requestId)
      ? SINGLE_CALL_APPROVAL_DECISIONS
      : KNOWN_APPROVAL_DECISIONS;
    if (!allowedDecisions.has(outcome)) return;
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
      const body = built ? resolveBody(userInput.requestId, built, dock, latestAnswers) : null;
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
    await checkPermissionsAgain(requestId, seq, { input, hostClient, checkSeqRef, activeRequestIdRef, send, setError, setCheckingPermissions });
  };

  const disabled = input.disabled === true;
  const isResponding = userInput ? responding.includes(userInput.requestId) : false;

  const acceptSignin = async () => {
    if (!userInput || !isSignin || disabled || isResponding) return;
    // Sign-in confirmation uses outcome "accept" with no answers payload so no secrets ever enter the thread log.
    await send({ requestId: userInput.requestId, outcome: "accept" });
  };

  // The thread's machine comes from the host snapshot: subscribe to it.
  const snapshotMachine = useSyncExternalStore(
    hostClient && typeof hostClient.subscribe === "function" ? hostClient.subscribe : NO_HOST_SUBSCRIBE,
    () => threadId && hostClient && typeof hostClient.getSnapshot === "function"
      ? hostClient.getSnapshot().state.cards[threadId]?.machine
      : undefined,
    () => undefined,
  );
  const resolvedMachine = input.machine ?? snapshotMachine;
  const machinePatch = resolvedMachine ? { machine: resolvedMachine } : {};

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
    await sendSecretAnswer(
      () =>
        typeof hostClient.answerSecretRequest === "function"
          ? hostClient.answerSecretRequest({
              threadId,
              requestId: targetRequestId,
              answer,
              ...machinePatch,
            })
          : hostClient.command({
              type: "answer_secret_request",
              threadId,
              requestId: targetRequestId,
              answer,
              ...machinePatch,
            }),
      failureMessage,
      () => {
        inFlight.current.delete(targetRequestId);
        setResponding((r) => r.filter((id) => id !== targetRequestId));
      },
    );
  };

  const declineSecretRequest = async () => {
    // Secret requests are declined exclusively via answer_secret_request { type: "decline" };
    // the host rejects all resolve_request outcomes for RequestKind::Secret.
    await submitSecretAnswer({ type: "decline" });
  };

  const takeOverHandoff = async () => {
    const fallback = t("dock.error.handoffTakeOverFailed");
    if (!userInput || !handoffEntry || disabled || !threadId || !hostClient) {
      setError(fallback);
      throw new Error(fallback);
    }
    setError(null);
    const payload = { threadId, requestId: userInput.requestId, ...machinePatch };
    try {
      const result =
        typeof hostClient.handoffTakeOver === "function"
          ? await hostClient.handoffTakeOver(payload)
          : await hostClient.command({ type: "handoff_take_over", ...payload });
      if (!result.ok) {
        const msg = result.error?.message?.trim() || fallback;
        setError(msg);
        raise(new Error(msg));
      }
    } catch (err: unknown) {
      const msg = err instanceof Error && err.message.trim() ? err.message : fallback;
      setError(msg);
      throw err instanceof Error ? err : new Error(msg);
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

  const cardKey =
    threadId === null ? null : threadKeyParts(threadId) ? threadId : threadKey(threadId, resolvedMachine);
  const hostRunning =
    cardKey !== null &&
    hostClient !== null &&
    typeof hostClient.getSnapshot === "function" &&
    Boolean(hostClient.getSnapshot().state.cards[cardKey]?.activeRunId);
  const effectiveRunning = input.isRunning ?? hostRunning;
  const effectiveInterrupt =
    input.onInterrupt ??
    (threadId !== null && hostClient !== null && typeof hostClient.command === "function"
      ? () => {
          void hostClient.command({ type: "stop_thread", threadId, ...machinePatch });
        }
      : undefined);
  const effectiveImplementPlanInNewThread = input.onImplementPlanInNewThread;

  const threadRef = threadId ? scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make(threadId)) : null;
  const signinPrompt = activeQuestion?.question ?? t("dock.signin.defaultPrompt");
  const signinUrl = isSignin ? extractSafeHttpsUrl(signinPrompt) : null;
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
    if (listing) setArrivals({ ...arrivals, activeId: target.requestId });
    else setSelection({ threadId, requestId: target.requestId });
    if (focusEdge === "next" && clamped === queue.length - 1) {
      queueMicrotask(() => prevPagerBtnRef.current?.focus());
    } else if (focusEdge === "prev" && clamped === 0) {
      queueMicrotask(() => nextPagerBtnRef.current?.focus());
    }
  };
  const canPagePrev = activeIndex > 0;
  const canPageNext = activeIndex >= 0 && activeIndex < queue.length - 1;
  const handlePagerKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
    const key = event.key;
    if (key === "ArrowLeft" && canPagePrev) { event.preventDefault(); selectQueueIndex(activeIndex - 1, "prev"); }
    else if (key === "ArrowRight" && canPageNext) { event.preventDefault(); selectQueueIndex(activeIndex + 1, "next"); }
    else if (key === "Home") { event.preventDefault(); selectQueueIndex(0, "prev"); }
    else if (key === "End") { event.preventDefault(); selectQueueIndex(queue.length - 1, "next"); }
  };
  const activeTypeLabel = activeEntry ? t(DOCK_QUEUE_TYPE_LABEL_KEYS[activeEntry.kind]) : "";
  const deferCurrent = () => setDeferState({ threadId, reason: "manual", knownIds: queueIds, openId: activeRequestId });
  const unfoldDeferred = () => setDeferState({ threadId, reason: null, knownIds: [] });
  const toggleExpandAll = () =>
    setExpandedAllState((prev) => ({
      threadId,
      expanded: prev.threadId === threadId ? !prev.expanded : true,
    }));
  const pagerHeader =
    activeEntry === null ? null : listing && queue.length > 1 ? (
      <DockPendingList queue={queue} activeIndex={activeIndex} fresh={arrivals.fresh} onSelect={selectQueueIndex} onDefer={deferCurrent} />
    ) : (
      <DockQueueHeader
        activeKind={activeEntry.kind}
        activeIndex={activeIndex}
        total={queue.length}
        activeTypeLabel={activeTypeLabel}
        expandedAll={expandedAll}
        showDeferButton={queue.length > 1 || permissionRequest === null}
        canPagePrev={canPagePrev}
        canPageNext={canPageNext}
        prevBtnRef={prevPagerBtnRef}
        nextBtnRef={nextPagerBtnRef}
        onKeyDown={handlePagerKeyDown}
        onPrev={() => selectQueueIndex(activeIndex - 1, "prev")}
        onNext={() => selectQueueIndex(activeIndex + 1, "next")}
        onToggleExpandAll={toggleExpandAll}
        onDefer={deferCurrent}
        t={t}
      />
    );

  const renderInlineEntry = (entry: DockQueueEntry): ReactNode | null => {
    if (entry.kind === "permission") {
      return (
        <ComputerUsePermissionDock
          request={{
            requestId: entry.item.requestId,
            missingPermissions: entry.item.missingPermissions,
            helperUnreachable: entry.item.helperUnreachable,
            detail: entry.item.detail,
          }}
          disabled={disabled}
          responding={responding.includes(entry.item.requestId) || checkingPermissions}
          onOpenSettings={() => {
            if (input.onOpenComputerUseSettings) input.onOpenComputerUseSettings();
            else openDefaultComputerUseSettings(entry.item.missingPermissions, () => void navigate({ to: "/settings/computer-use" }));
          }}
          onCheckAgain={() => void handleCheckAgain(entry.item.requestId)}
          onNotNow={() => onDismiss(entry.item.requestId)}
          {...(input.locale ? { locale: input.locale } : {})}
        />
      );
    }
    if (entry.kind === "resume") {
      return (
        <ComputerUseResumeDock
          request={{
            requestId: entry.item.requestId,
            summary: entry.item.summary,
            detail: entry.item.detail,
          }}
          disabled={disabled}
          responding={responding.includes(entry.item.requestId)}
          onResume={(id) => void send({ requestId: id, outcome: "accept" })}
          onKeepPaused={(id) => void send({ requestId: id, outcome: "decline" })}
          {...(input.locale ? { locale: input.locale } : {})}
        />
      );
    }
    if (entry.kind === "approval") {
      const meta = dock.computerUseApprovals.get(entry.item.requestId) ?? null;
      if (meta) {
        return (
          <ComputerUseApprovalDock
            request={{
              requestId: meta.requestId,
              category: meta.category,
              botName: resolvedBotName,
              target: meta.target,
              actionLabel: meta.actionLabel,
              detail: meta.detail,
              allowAlways: meta.allowAlways,
              ...(meta.inputMode !== undefined ? { inputMode: meta.inputMode } : {}),
              pendingCount: 1,
            }}
            disabled={disabled}
            responding={responding.includes(entry.item.requestId)}
            onDecision={onRespondToCuaApproval}
            {...(input.locale ? { locale: input.locale } : {})}
          />
        );
      }
      const codeCellMeta = dock.codeCellApprovals.get(entry.item.requestId) ?? null;
      return (
        <>
          <ComposerBanner.Row layout="approval" data-chat-composer-collapsed-controls="true">
            <ComposerBanner.Icon><ShieldIcon /></ComposerBanner.Icon>
            <ComposerBanner.Content>
              <ComposerPendingApprovalPanel approval={entry.item} pendingCount={1} />
            </ComposerBanner.Content>
            <ComposerBanner.Actions>
              <ComposerPendingApprovalActions
                requestId={entry.item.requestId}
                disabled={disabled}
                isResponding={responding.includes(entry.item.requestId)}
                {...(entry.item.options && entry.item.options.length > 0 ? { options: entry.item.options } : {})}
                canRespond={entry.item.responseCapability === "live"}
                onRespondToApproval={onRespondToApproval}
              />
            </ComposerBanner.Actions>
          </ComposerBanner.Row>
          {codeCellMeta && input.renderCodeCellApproval ? (
            <div data-code-cell-approval-drawer="" style={{ paddingInline: 12, paddingBottom: 10 }}>
              {input.renderCodeCellApproval(codeCellMeta)}
            </div>
          ) : null}
        </>
      );
    }
    return null;
  };

  const wrapDrawer = (
    body: ReactNode,
    opts: {
      readonly variant: "default" | "info";
      readonly density?: "default" | "spacious";
      readonly attrs?: Readonly<Record<string, string>>;
    },
  ) => (
    <ComposerBanner.Attachment>
      <ComposerBanner.Root
        data-chat-composer-top-drawer="true"
        variant={isDeferred ? "default" : opts.variant}
        density={isDeferred ? "default" : (opts.density ?? "spacious")}
        {...opts.attrs}
      >
        {isDeferred ? (
          <DockDeferredCap
            count={queue.length}
            activeTypeLabel={activeTypeLabel}
            onReview={unfoldDeferred}
            {...(arrivals.fresh.length > 0 ? { mark: <DockNewMark /> } : {})}
            {...(approval?.incomplete && !(listing && deferState.openId !== approval.requestId) ? { note: t("dock.placeholder.declineRedirect") } : {})}
            t={t}
          />
        ) : (
          <>
            {pagerHeader}
            {expandedAll ? (
              <DockExpandedStack
                items={queue.map((entry, idx) => ({
                  requestId: entry.requestId,
                  kind: entry.kind,
                  index: idx,
                  typeLabel: t(DOCK_QUEUE_TYPE_LABEL_KEYS[entry.kind]),
                  summary: dockQueueSummary(entry),
                  active: idx === activeIndex,
                  content: idx === activeIndex ? body : renderInlineEntry(entry),
                }))}
                onSelect={(idx) => {
                  selectQueueIndex(idx);
                  setExpandedAllState({ threadId, expanded: false });
                }}
                t={t}
              />
            ) : (
              body
            )}
          </>
        )}
      </ComposerBanner.Root>
    </ComposerBanner.Attachment>
  );

  const activeEntryBody = activeEntry ? renderInlineEntry(activeEntry) : null;
  const drawer =
    permissionRequest && activeEntryBody
      ? wrapDrawer(activeEntryBody, { variant: "default", attrs: { "data-goat2-cua-dock": "permission" } })
      : resumeRequest && activeEntryBody
        ? wrapDrawer(activeEntryBody, { variant: "default", attrs: { "data-goat2-cua-dock": "resume" } })
        : approval && cuaApprovalMeta && activeEntryBody
          ? wrapDrawer(activeEntryBody, { variant: "default", attrs: { "data-goat2-cua-dock": "approval" } })
          : approval && activeEntryBody
            ? wrapDrawer(activeEntryBody, { variant: "default" })
            : userInput && secretEntry
            ? wrapDrawer(
                <SecretRequestCard
                  key={userInput.requestId}
                  environmentId={GOAT2_ENVIRONMENT_ID}
                  item={toDockSecretItem(threadId ?? "pending", secretEntry, t("dock.secret.header"))}
                  hostFacts={toSecretHostFacts(secretEntry, resolvedMachine)}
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
                  <DockHandoffCard
                    key={userInput.requestId}
                    threadId={threadId ?? "pending"}
                    entry={handoffEntry}
                    machine={resolvedMachine}
                    disabled={disabled}
                    onTakeOver={canTakeOverHandoff ? takeOverHandoff : undefined}
                    onResolve={resolveHandoff}
                  />,
                  { variant: "info", attrs: { "data-chat-composer-handoff-drawer": "true" } },
                )
              : userInput && isSignin
                ? wrapDrawer(
                    <DockSigninDrawer
                      prompt={signinPrompt}
                      url={signinUrl}
                      disabled={disabled}
                      isResponding={isResponding}
                      onAccept={() => void acceptSignin()}
                      onCancel={() => onDismiss(userInput.requestId)}
                      t={t}
                    />,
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

  const placeholder = isDeferred
    ? null
    : isSecret
      ? t("dock.secret.placeholder")
      : isHandoff
        ? t("dock.handoff.placeholder")
        : isSignin
          ? t("dock.signin.placeholder")
          : approval || activeQuestion
            ? dockPlaceholder(t, decodeMsg(
                composerPlaceholder({
                  approval: approval ? { supportsFeedback: approval.supportsFeedback ?? false } : null,
                  question: activeQuestion,
                  planFollowUp: false,
                  projectSelectionRequired: false,
                  showProviderUnavailable: false,
                }),
              ))
            : null;

  // v1's primary button is type="submit": v1 ChatComposer's <form onSubmit> runs onSubmitMessage. GOAT 2's composer has no
  // form, so the dock brings one (display: contents, no box) around the actions.
  const primary =
    !isDeferred && userInput && progress && !isSpecialDrawer ? (
      <form {...imeForm}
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
    const redirectTarget = permissionRequest
      ? { requestId: permissionRequest.requestId, outcome: "cancel" as const }
      : resumeRequest
        ? { requestId: resumeRequest.requestId, outcome: "decline" as const }
        : approval
          ? { requestId: approval.requestId, outcome: "decline" as const }
          : null;
    // Behind the fold of a listing dock another request may have become active: the message declines only the one that was open.
    if (redirectTarget && !(listing && isDeferred && deferState.openId !== redirectTarget.requestId)) {
      // Typing while an approval / pause / permission request is open resolves it and redirects with the typed text.
      if (text.trim().length === 0 || disabled) return false;
      const ok = await send(redirectTarget);
      if (ok && deferState.reason !== null) setDeferState({ threadId, reason: null, knownIds: [] });
      return ok;
    }
    if (isDeferred) return true;
    if (isSecret || isHandoff) return false;
    if (isSignin) { if (!disabled) await acceptSignin(); return false; }
    if (userInput) { if (!disabled && text.trim().length > 0) onAdvance(); return false; }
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
    active: permissionRequest || resumeRequest || approval ? "approval" : userInput && !isDeferred ? "question" : null,
    activeRequestId,
    drawer,
    arrival: listing ? <DockArrivalRegion latest={queue.find((entry) => entry.requestId === arrivals.latest) ?? null} /> : null,
    placeholder,
    inputDisabled: loading || (!isDeferred && (isSpecialDrawer || (activeQuestion !== null && activeQuestion.allowCustomAnswer === false))),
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
