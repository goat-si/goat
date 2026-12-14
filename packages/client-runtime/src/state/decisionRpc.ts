import {
  type DecisionFeed,
  type DecisionGetInput,
  type DecisionListInput,
  type EnvironmentId,
  ORCHESTRATION_V2_WS_METHODS,
  WS_METHODS,
} from "@goat2/contracts";
import * as Effect from "effect/Effect";
import { AsyncResult, Atom, AtomRegistry } from "effect/reactivity";

import type { EnvironmentRegistry } from "../connection/registry.ts";
import {
  createEnvironmentQueryAtomFamily,
  createEnvironmentRpcCommand,
  createEnvironmentRpcQueryAtomFamily,
  createEnvironmentRpcSubscriptionAtomFamily,
} from "./runtime.ts";

export function createDecisionEnvironmentAtoms<R, E>(
  runtime: Atom.AtomRuntime<EnvironmentRegistry | R, E>,
) {
  const revision = Atom.family((_environmentId: EnvironmentId) => Atom.make(0));
  const listDecisions = createEnvironmentRpcCommand(runtime, {
    label: "environment-data:decision:list",
    tag: WS_METHODS.decisionList,
  });
  const refreshTrigger = Atom.family((environmentId: EnvironmentId) =>
    Atom.make((get) => ({
      allowed: get(listDecisions.permissionAtom(environmentId)),
      revision: get(revision(environmentId)),
    })),
  );
  const queryDecisions = Effect.fn("DecisionInbox.list")(function* (target: {
    environmentId: EnvironmentId;
    input: DecisionListInput;
  }) {
    const registry = yield* AtomRegistry.AtomRegistry;
    const result = yield* Effect.promise(() => listDecisions.run(registry, target));
    return result._tag === "Success" ? result.value : yield* Effect.failCause(result.cause);
  });
  const decisionItems = createEnvironmentQueryAtomFamily(runtime, {
    label: "environment-data:decision:list:query",
    idleTtlMs: 0,
    execute: (target: { environmentId: EnvironmentId; input: DecisionListInput }) =>
      queryDecisions(target),
    refreshTrigger: (target) => refreshTrigger(target.environmentId),
  });
  const feedSubscription = createEnvironmentRpcSubscriptionAtomFamily(runtime, {
    label: "environment-data:decision:feed",
    tag: WS_METHODS.decisionSubscribe,
  });
  // Older servers and connections without orchestration:read fail the subscription: no feed.
  const decisionFeed = Atom.family((environmentId: EnvironmentId) =>
    Atom.make((get): DecisionFeed | null => {
      const result = get(feedSubscription({ environmentId, input: {} }));
      return AsyncResult.isSuccess(result) ? result.value : null;
    }).pipe(Atom.withLabel(`environment-data:decision:feed-value:${environmentId}`)),
  );
  const handoffRevision = Atom.family((id: EnvironmentId) =>
    Atom.make((get) => {
      const feed = get(decisionFeed(id));
      return feed?.handoffRevision ?? feed;
    }),
  );

  const decisionGet = createEnvironmentRpcQueryAtomFamily(runtime, {
    label: "environment-data:decision:item",
    tag: WS_METHODS.decisionGet,
    staleTimeMs: 0,
    idleTtlMs: 0,
  });
  return {
    decisionItem: (target: { environmentId: EnvironmentId; input: DecisionGetInput }) =>
      decisionGet(target),
    decisionItems: (target: { environmentId: EnvironmentId; input: DecisionListInput }) =>
      decisionItems({ environmentId: target.environmentId, input: target }),
    // A failed subscription (older or unauthorized host) has settled too.
    decisionFeedPending: Atom.family((environmentId: EnvironmentId) =>
      Atom.map(feedSubscription({ environmentId, input: {} }), AsyncResult.isInitial),
    ),
    decisionFeed,
    targetedHandoff: createEnvironmentRpcQueryAtomFamily(runtime, {
      label: "environment-data:decision:targeted-handoff",
      tag: ORCHESTRATION_V2_WS_METHODS.getTurnItem,
      staleTimeMs: 0,
      idleTtlMs: 0,
      refreshTrigger: ({ environmentId }) => handoffRevision(environmentId),
    }),
    getDecision: createEnvironmentRpcCommand(runtime, {
      label: "environment-data:decision:get",
      tag: WS_METHODS.decisionGet,
    }),
    answerDecision: createEnvironmentRpcCommand(runtime, {
      label: "environment-data:decision:answer",
      tag: WS_METHODS.decisionAnswer,
      onSuccess: (target, registry) =>
        Effect.sync(() => registry.update(revision(target.environmentId), (value) => value + 1)),
    }),
  };
}
