import { useGT } from "gt-react";
import { useAtomValue } from "@effect/atom-react";
import {
  durableDecisionAnswer,
  isDecisionItemRemoved,
  matchesDecisionRequest,
  orderDecisionQueue,
  type DecisionItem,
  type DecisionRequestTarget,
} from "@goat/client-runtime/state/decision-inbox";
import {
  isAtomCommandInterrupted,
  squashAtomCommandFailure,
} from "@goat/client-runtime/state/runtime";
import type { PendingUserInputDraftAnswer } from "@goat/client-runtime/state/user-input-draft";
import { userInputDraftKey } from "@goat/client-runtime/state/thread-requests";
import {
  AuthOrchestrationOperateScope,
  type ProviderApprovalDecision,
  type ScopedThreadRef,
} from "@goat/contracts";
import { useEffect, useRef, useState } from "react";

import { appAtomRegistry } from "../../rpc/atomRegistry";
import { usePendingUserInputAnswers } from "../../pendingUserInputAnswers";
import { readEnvironmentScope } from "../../state/session";
import { decisionInbox } from "../../state/decisionInbox";
import { serverEnvironment } from "../../state/server";
import { threadEnvironment } from "../../state/threads";
import { useAtomCommand } from "../../state/use-atom-command";
import { useOrchestrationCommand } from "../../state/use-orchestration-command";
import type { DecisionAnswer, DecisionDraft } from "./DecisionDurableForm";

type QuestionDrafts = Record<string, PendingUserInputDraftAnswer>;
type InboxDrafts = Record<string, QuestionDrafts>;
type Submission =
  | { phase: "submitting" | "awaitingProjection" }
  | { phase: "failed"; message: string };

function prune<A>(values: Record<string, A>, keep: (id: string) => boolean) {
  const entries = Object.entries(values);
  const kept = entries.filter(([id]) => keep(id));
  return kept.length === entries.length ? values : Object.fromEntries(kept);
}

function answersKey(item: Extract<DecisionItem, { kind: "user_input" }>) {
  return userInputDraftKey(item.ref.environmentId, item.ref.threadId, item.request.requestId);
}

/** The form sends its seeded map; a suggested answer nobody touched is not the person's answer. */
function withoutUntouchedSuggestions(
  item: Extract<DecisionItem, { kind: "user_input" }>,
  answers: QuestionDrafts,
  shown: QuestionDrafts,
): QuestionDrafts {
  return Object.fromEntries(
    Object.entries(answers).filter(([questionId, answer]) => {
      if (Object.hasOwn(shown, questionId)) return true;
      const suggestion = item.request.questions.find(
        (question) => question.id === questionId,
      )?.initialAnswer;
      const keys = Object.keys(answer);
      return !(
        suggestion !== undefined &&
        keys.length === 1 &&
        keys[0] === "customAnswer" &&
        answer.customAnswer === suggestion
      );
    }),
  );
}

export function useDecisionInbox(target?: DecisionRequestTarget, handoff?: DecisionItem) {
  const gt = useGT();
  const snapshot = useAtomValue(decisionInbox.itemsAtom);
  const [skippedIds, setSkippedIds] = useState<string[]>([]);
  const [activeId, setActiveId] = useState<string | null>(null);
  const [localDrafts, setLocalDrafts] = useState<InboxDrafts>({});
  // Durable choices survive Skip like question drafts do, until the decision leaves the feed.
  const [decisionDrafts, setDecisionDrafts] = useState<Record<string, DecisionDraft>>({});
  const [submissions, setSubmissions] = useState<Record<string, Submission>>({});
  const inFlight = useRef(new Set<string>());
  const approval = useOrchestrationCommand(threadEnvironment.respondToApproval, {
    reportFailure: false,
  });
  const userInput = useOrchestrationCommand(threadEnvironment.respondToUserInput, {
    reportFailure: false,
  });
  const answerDecision = useAtomCommand(serverEnvironment.answerDecision, {
    reportFailure: false,
  });
  const items =
    target === undefined
      ? snapshot.items
      : target.requestKind === "handoff"
        ? handoff === undefined
          ? []
          : [handoff]
        : snapshot.items.filter((item) => matchesDecisionRequest(item, target));
  const ordered = orderDecisionQueue(items, skippedIds);
  const current = ordered.find((item) => item.id === activeId) ?? ordered[0] ?? null;
  // The thread composer keeps its answers in the same store, so either surface shows the other's.
  const sharedAnswers = usePendingUserInputAnswers();
  const drafts: InboxDrafts = { ...localDrafts };
  for (const item of snapshot.items) {
    if (item.kind !== "user_input") continue;
    const shared = sharedAnswers[answersKey(item)];
    if (shared) drafts[item.id] = { ...localDrafts[item.id], ...shared };
  }
  // Initial partial results stay unpinned until loading finishes or the user acts.
  if ((!snapshot.isLoading || activeId !== null) && (current?.id ?? null) !== activeId)
    setActiveId(current?.id ?? null);

  function skip() {
    if (!current || ordered.length < 2) return;
    const nextSkipped = [...skippedIds.filter((id) => id !== current.id), current.id];
    const next = orderDecisionQueue(snapshot.items, nextSkipped);
    setSkippedIds(nextSkipped);
    setActiveId(next.find((item) => item.id !== current.id)?.id ?? current.id);
  }

  function setAnswers(id: string, answers: QuestionDrafts) {
    if (current?.id === id) setActiveId(id);
    const item = snapshot.items.find((candidate) => candidate.id === id);
    const edited =
      item?.kind === "user_input"
        ? withoutUntouchedSuggestions(item, answers, drafts[id] ?? {})
        : answers;
    setLocalDrafts((previous) => ({ ...previous, [id]: edited }));
    // Per question, so the composer's answers to the other questions stay; Stop returns them all
    // to the thread's draft through the one shared rule.
    if (item?.kind !== "user_input") return;
    const key = answersKey(item);
    usePendingUserInputAnswers.setState((previous) => ({
      ...previous,
      [key]: { ...previous[key], ...edited },
    }));
  }

  function setDecisionDraft(id: string, draft: DecisionDraft) {
    if (current?.id === id) setActiveId(id);
    setDecisionDrafts((previous) => ({ ...previous, [id]: draft }));
  }

  function fail(id: string, message: string) {
    setSubmissions((previous) => ({ ...previous, [id]: { phase: "failed", message } }));
  }

  async function submit(
    id: string,
    response: ProviderApprovalDecision | Record<string, string | string[]> | DecisionAnswer,
  ) {
    const latest = appAtomRegistry.get(decisionInbox.itemsAtom);
    const live = latest.items.find((item) => item.id === id);
    if (
      !live ||
      (target !== undefined && !matchesDecisionRequest(live, target)) ||
      inFlight.current.has(id)
    )
      return;
    // An approval handoff's card answers it through the handoff RPCs.
    if (live.kind === "handoff") return;
    if (live.kind === "decision") {
      if (typeof response === "string" || typeof response.optionId !== "string") return;
      return submitDecision(live, { optionId: response.optionId });
    }
    const sameRef = (ref: ScopedThreadRef) =>
      ref.environmentId === live.ref.environmentId && ref.threadId === live.ref.threadId;
    if (latest.loadingRefs.some(sameRef) || latest.errors.some(({ ref }) => sameRef(ref))) {
      fail(id, gt("Wait for this thread to reconnect before answering."));
      return;
    }
    if (live.request.responseCapability === "not_resumable") return;
    if (!readEnvironmentScope(live.ref.environmentId, AuthOrchestrationOperateScope)) {
      fail(id, gt("This connection cannot answer decisions."));
      return;
    }
    if ((live.kind === "approval") !== (typeof response === "string")) return;
    setActiveId(id);
    inFlight.current.add(id);
    setSubmissions((previous) => ({ ...previous, [id]: { phase: "submitting" } }));
    try {
      const input = { threadId: live.ref.threadId, requestId: live.request.requestId };
      const result =
        live.kind === "approval" && typeof response === "string"
          ? await approval({
              environmentId: live.ref.environmentId,
              input: { ...input, decision: response },
            })
          : typeof response !== "string"
            ? await userInput({
                environmentId: live.ref.environmentId,
                input: { ...input, answers: response },
              })
            : null;
      if (!result) return;
      if (result._tag === "Failure") {
        const error = squashAtomCommandFailure(result);
        fail(
          id,
          isAtomCommandInterrupted(result)
            ? gt("Answer interrupted. Try again.")
            : error instanceof Error
              ? error.message
              : gt("Could not send answer."),
        );
        inFlight.current.delete(id);
      } else {
        setSubmissions((previous) => ({ ...previous, [id]: { phase: "awaitingProjection" } }));
        // A receipt is not removal: hold the lock until projection drops this ID.
      }
    } catch (error) {
      fail(id, error instanceof Error ? error.message : gt("Could not send answer."));
      inFlight.current.delete(id);
    }
  }

  async function submitDecision(
    live: Extract<DecisionItem, { kind: "decision" }>,
    answer: DecisionAnswer,
  ) {
    const input = durableDecisionAnswer(live.decision, answer.optionId);
    if (input === null) return;
    // Durable decisions come from the environment's feed, not the thread's detail.
    if (
      !appAtomRegistry
        .get(decisionInbox.itemsAtom)
        .feedEnvironments.includes(live.ref.environmentId)
    ) {
      fail(live.id, "Wait for decisions to load before answering.");
      return;
    }
    if (!readEnvironmentScope(live.ref.environmentId, AuthOrchestrationOperateScope)) {
      fail(live.id, gt("This connection cannot answer decisions."));
      return;
    }
    setActiveId(live.id);
    inFlight.current.add(live.id);
    setSubmissions((previous) => ({ ...previous, [live.id]: { phase: "submitting" } }));
    const result = await answerDecision({
      environmentId: live.ref.environmentId,
      input,
    });
    if (result._tag === "Failure") {
      const error = squashAtomCommandFailure(result);
      fail(live.id, error instanceof Error ? error.message : gt("Could not send answer."));
      inFlight.current.delete(live.id);
    } else {
      // Held until the feed drops the decision, as projection does for thread requests.
      setSubmissions((previous) => ({ ...previous, [live.id]: { phase: "awaitingProjection" } }));
    }
  }

  // Forget removed items during render. Submissions count too: a receipt or failure can
  // land after projection already dropped its item.
  const [prunedFor, setPrunedFor] = useState({ snapshot, submissions });
  if (prunedFor.snapshot !== snapshot || prunedFor.submissions !== submissions) {
    const keep = (id: string) => !isDecisionItemRemoved(snapshot, id);
    const keptSubmissions = prune(submissions, keep);
    setPrunedFor({ snapshot, submissions: keptSubmissions });
    setSkippedIds((previous) => {
      const next = previous.filter(keep);
      return next.length === previous.length ? previous : next;
    });
    setLocalDrafts((previous) => prune(previous, keep));
    setDecisionDrafts((previous) => prune(previous, keep));
    if (keptSubmissions !== submissions) setSubmissions(keptSubmissions);
  }
  useEffect(() => {
    for (const id of inFlight.current) {
      if (isDecisionItemRemoved(snapshot, id)) inFlight.current.delete(id);
    }
  }, [snapshot]);

  return {
    snapshot,
    ordered,
    current,
    drafts,
    decisionDrafts,
    setDecisionDraft,
    submissions,
    skip,
    setAnswers,
    submit,
    position: current ? ordered.findIndex((item) => item.id === current.id) + 1 : 0,
  };
}
