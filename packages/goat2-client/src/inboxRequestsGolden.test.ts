// Shared golden vectors with crates/goat2-client-core: every section of
// crates/goat2-client-core/tests/fixtures/inbox-requests.json runs here and in Rust through
// crates/goat2-client-core/tests/inbox_requests_golden.rs. The pairs are listed in scripts/client-parity-pairs.json.
import type { DecisionItem } from "@goat2/contracts-rs";
import { describe, expect, it } from "vitest";
import { inboxAnswerTarget, inboxFleetRows, type InboxComputer, type InboxFleet, type InboxRequestRef } from "./testing/inboxFleet.ts";
import { inboxRequestKind, isOwnerOnlyRequestId, matchOpenRequest, type InboxListedRequest, type InboxOpenRequest, type InboxRequestKind } from "./inboxRequests.ts";
import {
  INITIAL_INBOX_REQUEST_STATE,
  availableInboxActions,
  classifyInboxAnswerFailure,
  inboxActionCommand,
  inboxRequestTransition,
  type InboxAction,
  type InboxRequestEvent,
  type InboxRequestFacts,
  type InboxRequestPhase,
} from "./testing/inboxRequestState.ts";
import { replaySharedGolden } from "./testing/sharedGolden.test-utils.ts";

type FleetStep =
  | { readonly op: "computers"; readonly computers: readonly InboxComputer[] }
  | { readonly op: "list"; readonly environmentId: string; readonly items: readonly DecisionItem[] }
  | { readonly op: "remove"; readonly environmentId: string };

interface FleetInput {
  readonly steps: readonly FleetStep[];
  readonly refs: readonly { readonly ref: InboxRequestRef; readonly loaded: string | null }[];
}

function fleet(input: FleetInput) {
  const lists = new Map<string, readonly DecisionItem[]>();
  let computers: readonly InboxComputer[] = [];
  for (const step of input.steps) {
    if (step.op === "computers") computers = step.computers;
    else if (step.op === "list") lists.set(step.environmentId, step.items);
    else {
      lists.delete(step.environmentId);
      computers = computers.filter((computer) => computer.environmentId !== step.environmentId);
    }
  }
  const state: InboxFleet = { computers, lists };
  return { rows: inboxFleetRows(state), targets: input.refs.map(({ ref, loaded }) => inboxAnswerTarget(state, ref, loaded)) };
}

function transitions(input: { readonly events: readonly InboxRequestEvent[] }) {
  let state = INITIAL_INBOX_REQUEST_STATE;
  return input.events.map((event) => {
    const after = inboxRequestTransition(state, event);
    state = after.state;
    return after;
  });
}

const answers = await replaySharedGolden("tests/fixtures/inbox-requests.json", {
  fleet,
  requestKind: (input: { readonly kind: string }) => inboxRequestKind(input.kind),
  ownerOnlyRequest: (input: { readonly requestId: string }) => isOwnerOnlyRequestId(input.requestId),
  matchRequest: (input: {
    readonly listed: InboxListedRequest;
    readonly open: readonly InboxOpenRequest[];
    readonly keeping: string | null;
    readonly answered: readonly string[];
  }) => matchOpenRequest(input.listed, input.open, input.keeping, input.answered)?.requestId ?? null,
  availableActions: (input: { readonly facts: InboxRequestFacts; readonly phase: InboxRequestPhase; readonly canOperate: boolean }) =>
    availableInboxActions(input.facts, input.phase, input.canOperate),
  actionCommand: (input: { readonly kind: InboxRequestKind; readonly actions: readonly InboxAction[] }) =>
    Object.fromEntries(input.actions.map((action) => [action, inboxActionCommand(input.kind, action)])),
  answerFailure: (input: { readonly reason: string | null }) => classifyInboxAnswerFailure(input.reason),
  transitions,
});

describe("Inbox requests shared with the Rust core", () => {
  it.each(answers.map((answer) => [answer.section + ": " + answer.name, answer] as const))("%s", (_name, answer) => {
    expect(answer.actual).toEqual(answer.expected);
  });
});
