import { RegistryContext, useAtomValue } from "@effect/atom-react";
import {
  type DecisionItem,
  type DecisionRequestTarget,
  durableDecisionAnswer,
  isDecisionItemRemoved,
  isDecisionItemWaiting,
  matchesDecisionRequest,
  orderDecisionQueue,
} from "@goat2/client-runtime/state/decision-inbox";
import {
  isApprovalRequestNoLongerOpen,
  seedUserInputDraftAnswers,
  type ThreadUserInputQuestion,
  userInputDraftKey,
} from "@goat2/client-runtime/state/thread-requests";
import {
  AuthOrchestrationOperateScope,
  type DecisionAnswerInput,
  type DecisionFeed,
  type ProviderApprovalDecision,
  type RuntimeRequestId,
  type ScopedThreadRef,
} from "@goat2/contracts";
import { Atom } from "effect/reactivity";
import { useCallback, useContext, useEffect, useMemo, useRef, useState } from "react";
import { useAtomValueHeldWhileHidden } from "../../state/use-visible-atom-value";
import { constrainApprovalWithFeed } from "./approvalFeedConstraints";
import { decisionResponseErrorMessage, formatDecisionCommandFailure } from "./inboxBadge";
import {
  buildPendingUserInputAnswers,
  setPendingUserInputCustomAnswer,
  togglePendingUserInputOptionSelection,
  type PendingUserInputDraftAnswer,
} from "../../lib/threadActivity";
import { readEnvironmentScope, useEnvironmentScope } from "../../state/session";
import { serverEnvironment } from "../../state/server";
import { decisionInbox, environmentThreads, threadEnvironment } from "../../state/threads";
import { useAtomCommand } from "../../state/use-atom-command";
import { sideChatAnswer } from "../../state/answer-side-chat";
import {
  clearUserInputDraftAnswers,
  setUserInputDraftCustomAnswer,
} from "../../state/user-input-drafts";

/** How the inbox opens a thread's side chat for "/side ..." typed as an answer. */
export interface DecisionInboxSideChat {
  readonly available: (ref: ScopedThreadRef) => boolean;
  readonly hasAttachmentsOrContext: (
    ref: ScopedThreadRef,
    requestId: RuntimeRequestId,
    questionId: string,
  ) => boolean;
  /** Resolves true once the side chat has started; false when it was refused. */
  readonly open: (ref: ScopedThreadRef, prompt: string) => Promise<boolean>;
}

const NO_DECISION_FEED_ATOM = Atom.make<DecisionFeed | null>(null);

const sameRef = (a: DecisionItem["ref"], b: DecisionItem["ref"]) =>
  a.environmentId === b.environmentId && a.threadId === b.threadId;
/** What an item asks; it changes identity when the asking side updates the request. */
const payloadOf = (item: DecisionItem | null) =>
  item === null
    ? null
    : item.kind === "decision"
      ? item.decision
      : item.kind === "handoff"
        ? item.handoff
        : item.kind === "secret"
          ? item.item
          : item.request;

function prune<A>(values: Record<string, A>, keep: (id: string) => boolean) {
  const entries = Object.entries(values);
  const kept = entries.filter(([id]) => keep(id));
  return kept.length === entries.length ? values : Object.fromEntries(kept);
}

export function useDecisionInboxSessionState(itemsAtom = decisionInbox.itemsAtom) {
  const [selected, setSelected] = useState<DecisionItem | null>(null);
  const [skippedIds, setSkippedIds] = useState<ReadonlyArray<string>>([]);
  const [draftsById, setDraftsById] = useState<
    Record<string, Record<string, PendingUserInputDraftAnswer>>
  >({});
  // Durable choices survive Skip like question drafts do, until the decision leaves the feed.
  const [decisionDraftsById, setDecisionDraftsById] = useState<
    Record<string, { readonly optionId: string | null }>
  >({});
  const [busyById, setBusyById] = useState<Record<string, boolean>>({});
  const [errorsById, setErrorsById] = useState<Record<string, string>>({});
  const inFlight = useRef(new Map<string, DecisionItem>());
  return {
    itemsAtom,
    selected,
    setSelected,
    skippedIds,
    setSkippedIds,
    draftsById,
    setDraftsById,
    decisionDraftsById,
    setDecisionDraftsById,
    busyById,
    setBusyById,
    errorsById,
    setErrorsById,
    inFlight,
  };
}

export function useDecisionInbox(
  session: ReturnType<typeof useDecisionInboxSessionState>,
  isFocused: () => boolean,
  sideChat?: DecisionInboxSideChat,
  target?: DecisionRequestTarget,
  handoff?: DecisionItem,
) {
  const registry = useContext(RegistryContext);
  const { itemsAtom } = session;
  // A retained Inbox tab keeps its decision session while hidden but renders none of its updates.
  const state = useAtomValueHeldWhileHidden(itemsAtom);
  const {
    selected,
    setSelected,
    skippedIds,
    setSkippedIds,
    draftsById,
    setDraftsById,
    decisionDraftsById,
    setDecisionDraftsById,
    busyById,
    setBusyById,
    errorsById,
    setErrorsById,
    inFlight,
  } = session;
  const queue = useMemo(
    () =>
      orderDecisionQueue(
        target === undefined
          ? state.items
          : target.requestKind === "handoff"
            ? handoff === undefined
              ? []
              : [handoff]
            : state.items.filter((item) => matchesDecisionRequest(item, target)),
        skippedIds,
      ),
    [state.items, skippedIds, target, handoff],
  );
  const unresolved = useCallback(
    (item: DecisionItem) => target?.requestKind !== "handoff" && isDecisionItemWaiting(state, item),
    [state, target?.requestKind],
  );
  const liveSelected =
    selected === null ? undefined : queue.find((item) => item.id === selected.id);
  const rawCurrent =
    target?.requestKind === "handoff"
      ? (handoff ?? null)
      : (liveSelected ??
        (selected !== null &&
        (target === undefined || matchesDecisionRequest(selected, target)) &&
        unresolved(selected)
          ? selected
          : state.isLoading && selected === null
            ? null
            : (queue[0] ?? null)));
  const currentDecisionFeed = useAtomValueHeldWhileHidden(
    rawCurrent?.kind === "approval" && typeof serverEnvironment.decisionFeed === "function"
      ? serverEnvironment.decisionFeed(rawCurrent.ref.environmentId)
      : NO_DECISION_FEED_ATOM,
  );
  const current: DecisionItem | null = useMemo(() => {
    if (rawCurrent?.kind !== "approval") return rawCurrent;
    const constrained = constrainApprovalWithFeed(
      rawCurrent.request,
      rawCurrent.ref.threadId,
      currentDecisionFeed,
    );
    return constrained === rawCurrent.request
      ? rawCurrent
      : { ...rawCurrent, request: constrained };
  }, [rawCurrent, currentDecisionFeed]);
  const paused = current !== null && unresolved(current);
  const currentId = current?.id ?? null;
  const position = current === null ? 0 : queue.findIndex((item) => item.id === current.id) + 1;
  const canOperateThread =
    useEnvironmentScope(current?.ref.environmentId ?? null, AuthOrchestrationOperateScope) &&
    !paused;
  const isItemPaused = useCallback(
    (item: DecisionItem) => (item.id === currentId ? paused : unresolved(item)),
    [currentId, paused, unresolved],
  );
  const canOperateItem = useCallback(
    (item: DecisionItem) =>
      item.id === currentId
        ? canOperateThread
        : readEnvironmentScope(item.ref.environmentId, AuthOrchestrationOperateScope) &&
          !unresolved(item),
    [currentId, canOperateThread, unresolved],
  );
  const drafts =
    current?.kind === "user_input"
      ? seedUserInputDraftAnswers(current.request.questions, draftsById[current.id] ?? {})
      : {};
  const answers =
    current?.kind === "user_input"
      ? buildPendingUserInputAnswers(current.request.questions, drafts)
      : null;
  const responding = currentId !== null && busyById[currentId] === true;
  const respondToApproval = useAtomCommand(
    threadEnvironment.respondToApproval,
    "decision approval response",
  );
  const respondToUserInput = useAtomCommand(
    threadEnvironment.respondToUserInput,
    "decision question response",
  );
  const answerDecision = useAtomCommand(serverEnvironment.answerDecision, "decision answer");

  useEffect(() => {
    if (!isFocused()) return;
    const selectedId = selected?.id;
    const nextId = current?.id;
    if (selectedId !== nextId || payloadOf(selected) !== payloadOf(current))
      setSelected(current);
  }, [current, selected, setSelected, isFocused]);

  useEffect(() => {
    if (!isFocused()) return;
    const keep = (id: string) => !isDecisionItemRemoved(state, id);
    for (const id of inFlight.current.keys()) {
      if (!keep(id)) inFlight.current.delete(id);
    }
    setBusyById((previous) => prune(previous, (id) => inFlight.current.has(id)));
    setDraftsById((previous) => prune(previous, keep));
    setDecisionDraftsById((previous) => prune(previous, keep));
    setErrorsById((previous) => prune(previous, keep));
    setSkippedIds((previous) => {
      const next = previous.filter(keep);
      return next.length === previous.length ? previous : next;
    });
  }, [
    state,
    isFocused,
    inFlight,
    setBusyById,
    setDraftsById,
    setDecisionDraftsById,
    setErrorsById,
    setSkippedIds,
  ]);

  function readActionItem(
    id: string,
    options?: { readonly allowUnfocused?: boolean },
  ): DecisionItem | undefined {
    if (!options?.allowUnfocused && !isFocused()) return undefined;
    const latest = registry.get(itemsAtom);
    const item = latest.items.find((entry) => entry.id === id);
    if (
      !item ||
      // A handoff or secret card answers its own request; this hook never submits one.
      item.kind === "handoff" ||
      item.kind === "secret" ||
      (item.kind === "decision"
        ? !latest.feedEnvironments.includes(item.ref.environmentId)
        : latest.loadingRefs.some((ref) => sameRef(ref, item.ref)) ||
          latest.errors.some(({ ref }) => sameRef(ref, item.ref))) ||
      !readEnvironmentScope(item.ref.environmentId, AuthOrchestrationOperateScope) ||
      (item.kind === "approval"
        ? item.request.responseCapability !== "live"
        : item.kind === "user_input" && item.request.responseCapability === "not_resumable")
    ) {
      setErrorsById((previous) => ({
        ...previous,
        [id]: "This decision is no longer available to answer. Open its thread to continue.",
      }));
      return undefined;
    }
    return item;
  }

  async function runResponse(
    item: DecisionItem,
    execute: () =>
      | ReturnType<typeof respondToApproval>
      | ReturnType<typeof respondToUserInput>
      | ReturnType<typeof answerDecision>,
  ) {
    if (inFlight.current.has(item.id)) return;
    inFlight.current.set(item.id, item);
    setBusyById((previous) => ({ ...previous, [item.id]: true }));
    setErrorsById((previous) => prune(previous, (id) => id !== item.id));
    function fail(message: string) {
      // Projection removal may already have released this exact submission.
      if (inFlight.current.get(item.id) !== item) return;
      inFlight.current.delete(item.id);
      setBusyById((previous) => prune(previous, (id) => id !== item.id));
      setErrorsById((previous) => ({ ...previous, [item.id]: message }));
    }
    function release() {
      if (inFlight.current.get(item.id) !== item) return;
      inFlight.current.delete(item.id);
      setBusyById((previous) => prune(previous, (id) => id !== item.id));
    }
    const closedElsewhere = (outcome: unknown) =>
      item.kind === "approval" && isApprovalRequestNoLongerOpen(outcome);
    try {
      const result = await execute();
      if (result._tag === "Failure") {
        // First reply wins: a request settled elsewhere releases this one without an error; the
        // card says it is closed until the projection drops it.
        if (closedElsewhere(result)) release();
        else fail(formatDecisionCommandFailure(result));
      }
      return result;
    } catch (error) {
      if (closedElsewhere(error)) release();
      else fail(decisionResponseErrorMessage(error));
      return error;
    }
  }

  async function onRespond(
    requestId: RuntimeRequestId,
    decision: ProviderApprovalDecision,
    options?: { readonly itemId?: string; readonly allowUnfocused?: boolean },
  ) {
    const targetId = options?.itemId ?? current?.id ?? null;
    if (targetId === null || inFlight.current.has(targetId)) return;
    const item = readActionItem(targetId, { allowUnfocused: options?.allowUnfocused });
    if (item?.kind !== "approval" || item.request.requestId !== requestId) return;
    const feed =
      typeof serverEnvironment.decisionFeed === "function"
        ? registry.get(serverEnvironment.decisionFeed(item.ref.environmentId))
        : null;
    const effectiveRequest = constrainApprovalWithFeed(
      item.request,
      item.ref.threadId,
      feed,
    );
    const choices: ReadonlyArray<ProviderApprovalDecision> = effectiveRequest.options?.map(
      (option) => option.decision,
    ) ?? ["accept", "acceptForSession", "decline"];
    if (!choices.includes(decision)) return;
    return runResponse(item, () =>
      respondToApproval({
        environmentId: item.ref.environmentId,
        input: { threadId: item.ref.threadId, requestId: item.request.requestId, decision },
      }),
    );
  }

  function editableItem(requestId: RuntimeRequestId) {
    if (!current || paused || responding || !canOperateThread || inFlight.current.has(current.id))
      return;
    const item = readActionItem(current.id);
    return item?.kind === "user_input" && item.request.requestId === requestId ? item : undefined;
  }

  function onChangeCustomAnswer(requestId: RuntimeRequestId, questionId: string, value: string) {
    const item = editableItem(requestId);
    const question = item?.request.questions.find((entry) => entry.id === questionId);
    if (!item || !question || question.allowCustomAnswer === false) return;
    setDraftsById((previous) => {
      const seeded = seedUserInputDraftAnswers(item.request.questions, previous[item.id] ?? {});
      return {
        ...previous,
        [item.id]: {
          ...seeded,
          [question.id]: setPendingUserInputCustomAnswer(question, seeded[question.id], value),
        },
      };
    });
    // Also where the thread's question card keeps answers, so Stop returns this one to the
    // thread's draft through the one resolution listener, as web's inbox does.
    setUserInputDraftCustomAnswer(
      userInputDraftKey(item.ref.environmentId, item.ref.threadId, requestId),
      question,
      value,
    );
  }

  async function onSubmit() {
    if (current === null || inFlight.current.has(current.id)) return;
    const item = readActionItem(current.id);
    if (item?.kind !== "user_input") return;
    const draft = seedUserInputDraftAnswers(item.request.questions, draftsById[item.id] ?? {});
    const command =
      sideChat === undefined
        ? null
        : sideChatAnswer({
            questions: item.request.questions,
            customAnswer: (question) => draft[question.id]?.customAnswer,
            hasAttachmentsOrContext: (question) =>
              sideChat.hasAttachmentsOrContext(item.ref, item.request.requestId, question.id),
            sideChatAvailable: () => sideChat.available(item.ref),
          });
    if (sideChat !== undefined && command !== null) {
      // As in the composer: the question stays pending, and the command leaves the answer once
      // the side chat has started.
      if (await sideChat.open(item.ref, command.prompt))
        onChangeCustomAnswer(item.request.requestId, command.question.id, "");
      return;
    }
    const submittedAnswers = buildPendingUserInputAnswers(item.request.questions, draft);
    if (submittedAnswers === null) return;
    return runResponse(item, async () => {
      const result = await respondToUserInput({
        environmentId: item.ref.environmentId,
        input: {
          threadId: item.ref.threadId,
          requestId: item.request.requestId,
          answers: submittedAnswers,
        },
      });
      if (result._tag === "Success")
        clearUserInputDraftAnswers(
          userInputDraftKey(item.ref.environmentId, item.ref.threadId, item.request.requestId),
        );
      return result;
    });
  }

  async function onAnswerDecision(answer: DecisionAnswerInput) {
    if (current === null || paused || inFlight.current.has(current.id)) return;
    const item = readActionItem(current.id);
    if (item?.kind !== "decision") return;
    if (answer.id !== item.decision.id || answer.optionId === undefined) return;
    const input = durableDecisionAnswer(item.decision, answer.optionId);
    if (input === null) return;
    return runResponse(item, () =>
      answerDecision({ environmentId: item.ref.environmentId, input }),
    );
  }

  function onChangeDecisionDraft(optionId: string) {
    if (current?.kind !== "decision" || inFlight.current.has(current.id)) return;
    const id = current.id;
    setDecisionDraftsById((previous) => ({ ...previous, [id]: { optionId } }));
  }

  function onSelectOption(
    requestId: RuntimeRequestId,
    question: ThreadUserInputQuestion,
    value: string,
  ) {
    const item = editableItem(requestId);
    const liveQuestion = item?.request.questions.find((entry) => entry.id === question.id);
    if (!item || !liveQuestion) return;
    if (
      !liveQuestion.options.some(
        (option) =>
          (option.value ?? option.label.trim()) === value || option.label.trim() === value,
      )
    )
      return;
    setDraftsById((previous) => {
      const seeded = seedUserInputDraftAnswers(item.request.questions, previous[item.id] ?? {});
      return {
        ...previous,
        [item.id]: {
          ...seeded,
          [liveQuestion.id]: togglePendingUserInputOptionSelection(
            liveQuestion,
            seeded[liveQuestion.id],
            value,
          ),
        },
      };
    });
  }

  function skip() {
    // An away item can be skipped, so it never blocks answerable ones; its answer stays disabled.
    if (!isFocused() || !current || responding || inFlight.current.has(current.id)) return;
    const nextSkipped = [...skippedIds.filter((id) => id !== current.id), current.id];
    setSkippedIds(nextSkipped);
    setSelected(orderDecisionQueue(state.items, nextSkipped)[0] ?? null);
  }

  function retry() {
    if (!isFocused()) return;
    const seen = new Set<string>();
    for (const { ref } of state.errors) {
      const key = JSON.stringify([ref.environmentId, ref.threadId]);
      if (seen.has(key)) continue;
      seen.add(key);
      registry.refresh(environmentThreads.stateAtom(ref.environmentId, ref.threadId));
    }
  }

  return {
    state,
    queue,
    current,
    position,
    paused,
    responding,
    drafts,
    answers,
    canOperateThread,
    canOperateItem,
    isItemPaused,
    error: currentId === null ? null : (errorsById[currentId] ?? null),
    skip,
    retry,
    onRespond,
    onSubmit,
    onAnswerDecision,
    onChangeDecisionDraft,
    decisionDraft: currentId === null ? undefined : decisionDraftsById[currentId],
    onSelectOption,
    onChangeCustomAnswer,
  };
}
