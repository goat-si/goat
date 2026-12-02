import type {
  OrchestrationV2ProviderFailure,
  OrchestrationV2ProviderTurn,
  ProviderDriverKind,
  ProviderSessionId,
} from "@goat/contracts";
import { makeProviderFailure } from "@goat/provider-core/server/failure";
import * as Clock from "effect/Clock";
import * as Deferred from "effect/Deferred";
import * as Duration from "effect/Duration";
import * as Effect from "effect/Effect";
import * as Exit from "effect/Exit";
import * as Option from "effect/Option";
import * as Ref from "effect/Ref";
import type * as Scope from "effect/Scope";
import type * as Semaphore from "effect/Semaphore";
import type * as EffectAcpSchema from "effect-acp/compat";
import type * as EffectAcpErrors from "effect-acp/errors";
import type { AcpProcessGroupTerminationError } from "./AcpSessionRuntime.ts";
import { acpSubagentStatusBlocksTurnSettlement } from "./acpSubagentStatus.ts";
import type { AcpAdapterV2Flavor } from "./adapterFlavor.ts";
import type { ActiveAcpTurn, PendingRuntimeRequest } from "./activeTurn.ts";
import { ACP_PROMPT_ACTIVITY_UPDATES } from "./capabilities.ts";
import { acpTiming } from "./deferredBackground.ts";
import { toolStatus } from "./subagentToolProjection.ts";

export function withExecutedProviderTurnModel(
  settledTurn: OrchestrationV2ProviderTurn,
  executedModel: string | undefined,
): OrchestrationV2ProviderTurn {
  if (executedModel === undefined) return settledTurn;
  return {
    ...settledTurn,
    model: executedModel,
    ...(settledTurn.turnTokenUsage === undefined
      ? {}
      : { turnTokenUsage: { ...settledTurn.turnTokenUsage, models: [executedModel] } }),
  };
}

export type PromptOutcomeCheck = Effect.Success<
  ReturnType<NonNullable<AcpAdapterV2Flavor["watchPromptOutcome"]>>
>;

export function promptOutcomeFailure(outcome: Effect.Success<ReturnType<PromptOutcomeCheck>>) {
  if (outcome === "completed") return { failure: undefined, resumeWith: undefined };
  return outcome !== undefined && "resumeWith" in outcome
    ? outcome
    : { failure: outcome, resumeWith: undefined };
}

const readRetiredPromptOutcome = Effect.fn("AcpAdapterV2.readRetiredPromptOutcome")(function* (
  check: PromptOutcomeCheck | undefined,
  driver: ProviderDriverKind,
) {
  if (check === undefined) return undefined;
  return yield* check({ stopReason: "end_turn" }, { retired: true }).pipe(
    Effect.map((outcome) =>
      outcome === "completed" ? ("completed" as const) : promptOutcomeFailure(outcome).failure,
    ),
    Effect.timeout("5 seconds"),
    Effect.catchCause((cause) =>
      Effect.logError("Failed to check a silent ACP prompt's outcome", { driver, cause }).pipe(
        Effect.as(undefined),
      ),
    ),
  );
});

const readIdleReplyPromptOutcome = Effect.fn("AcpAdapterV2.readIdleReplyPromptOutcome")(function* (
  check: PromptOutcomeCheck | undefined,
  driver: ProviderDriverKind,
) {
  if (check === undefined) return undefined;
  return yield* check({ stopReason: "end_turn" }, { idleReply: true }).pipe(
    Effect.map((outcome) => (outcome === "completed" ? ("completed" as const) : undefined)),
    Effect.timeout("5 seconds"),
    Effect.catchCause((cause) =>
      Effect.logWarning("Failed to verify an idle ACP reply outcome", { driver, cause }).pipe(
        Effect.as(undefined),
      ),
    ),
  );
});

const HELD_PROMPT_IDLE_RETRY_DELAYS_MS = [3_000, 10_000, 30_000] as const;
const ESCALATING_STOP_SETTLE_GRACE_MS = 500;

export function makeAcpStopEscalation(input: {
  readonly runtimeCallbackPermit: Semaphore.Semaphore;
  readonly runtimeCallbackGeneration: Ref.Ref<number>;
  readonly getOpenAgentRequests: () => AcpOpenAgentRequests;
  readonly quarantineNativeTransportAtGeneration: (generation: number) => Effect.Effect<void>;
  readonly advanceRuntimeCallbackGeneration: Effect.Effect<number>;
  readonly finalizeTurn: (context: ActiveAcpTurn, status: "interrupted") => Effect.Effect<void>;
  readonly getTerminateProcessGroup: () =>
    | Effect.Effect<void, AcpProcessGroupTerminationError>
    | undefined;
  readonly closeRuntimeScope: Effect.Effect<void>;
  readonly markRestartRequired: Effect.Effect<void>;
}) {
  const escalateTeardown = Effect.fn("AcpAdapterV2.escalateStopTeardown")(function* (
    context: ActiveAcpTurn | null,
  ) {
    yield* input.runtimeCallbackPermit.withPermit(
      Effect.gen(function* () {
        const open = input.getOpenAgentRequests();
        open.ids.clear();
        open.overflow = 0;
        const stoppedGeneration = yield* Ref.get(input.runtimeCallbackGeneration);
        yield* input.quarantineNativeTransportAtGeneration(stoppedGeneration);
        yield* input.advanceRuntimeCallbackGeneration;
        if (context !== null && !context.finalized) {
          yield* input.finalizeTurn(context, "interrupted");
        }
      }),
    );
    const terminateProcessGroup = input.getTerminateProcessGroup();
    if (terminateProcessGroup !== undefined) {
      yield* terminateProcessGroup.pipe(Effect.ignore);
    }
    yield* input.closeRuntimeScope;
    yield* input.markRestartRequired;
  });

  return {
    runEscalatingStop: Effect.fn("AcpAdapterV2.runEscalatingStop")(function* (stop: {
      readonly context: ActiveAcpTurn;
      readonly cancel: Effect.Effect<void, EffectAcpErrors.AcpError>;
      readonly restartRuntimeAfterInterrupt: boolean;
      readonly onRootStopResolved: Effect.Effect<void>;
    }) {
      const cancelExit = yield* stop.cancel.pipe(Effect.exit);
      if (Exit.isSuccess(cancelExit) && !stop.context.finalized) {
        yield* Deferred.await(stop.context.completed).pipe(
          Effect.timeoutOption(Duration.millis(ESCALATING_STOP_SETTLE_GRACE_MS)),
        );
      }
      if (Exit.isFailure(cancelExit) || !stop.context.finalized) {
        yield* escalateTeardown(stop.context);
      } else if (stop.restartRuntimeAfterInterrupt) {
        yield* input.markRestartRequired;
      }
      yield* stop.onRootStopResolved;
    }),
    runOrphanEscalatingStop: Effect.fn("AcpAdapterV2.runOrphanEscalatingStop")(function* (stop: {
      readonly quarantineStoppedRun: Effect.Effect<void>;
      readonly cancelPendingRuntimeRequests: Effect.Effect<void>;
      readonly terminalizeCarryoverSubagents: Effect.Effect<void>;
      readonly cancel: Effect.Effect<void, EffectAcpErrors.AcpError>;
      readonly onRootStopResolved: Effect.Effect<void>;
    }) {
      yield* stop.quarantineStoppedRun;
      yield* stop.cancelPendingRuntimeRequests;
      yield* stop.terminalizeCarryoverSubagents;
      yield* stop.cancel.pipe(Effect.ignore);
      yield* escalateTeardown(null);
      yield* stop.onRootStopResolved;
    }),
  };
}

export interface AcpOpenAgentRequests {
  readonly ids: Set<string>;
  overflow: number;
}

export const makeAcpOpenAgentRequests = (): AcpOpenAgentRequests => ({
  ids: new Set<string>(),
  overflow: 0,
});

export const trackIncomingAcpAgentRequest = (
  requests: AcpOpenAgentRequests,
  activeTurn: Ref.Ref<ActiveAcpTurn | null>,
  requestId: string,
) =>
  Ref.get(activeTurn).pipe(
    Effect.tap((context) =>
      Effect.sync(() => {
        if (requests.ids.size < 1024) requests.ids.add(requestId);
        else requests.overflow++;
        if (context !== null) context.heldPromptIdleGeneration += 1;
      }),
    ),
    Effect.asVoid,
  );

export const closeAcpAgentRequest = (
  requests: AcpOpenAgentRequests,
  isCurrent: () => boolean,
  noteProgress: () => Effect.Effect<void>,
  requestId: string,
) =>
  Effect.suspend(() => {
    const tracked = requests.ids.delete(requestId);
    const overflowed = !tracked && requests.overflow > 0;
    if (overflowed) requests.overflow--;
    return (tracked || overflowed) && isCurrent() ? noteProgress() : Effect.void;
  });

export function makeAcpNotePromptProgress(input: {
  readonly enabled: boolean;
  readonly activeTurn: Ref.Ref<ActiveAcpTurn | null>;
}) {
  /* Provider events include streaming deltas; avoid a span for each update. */
  return Effect.fnUntraced(function* (notification?: EffectAcpSchema.SessionNotification) {
    if (!input.enabled) return;
    if (
      notification !== undefined &&
      !ACP_PROMPT_ACTIVITY_UPDATES.has(notification.update.sessionUpdate)
    ) {
      return;
    }
    const context = yield* Ref.get(input.activeTurn);
    if (
      context === null ||
      (notification !== undefined &&
        notification.sessionId !== context.nativeThreadId &&
        !context.subagentsBySessionId.has(notification.sessionId))
    ) {
      return;
    }
    context.lastProgressAt = yield* Clock.currentTimeMillis;
  });
}

export function makePromptInactivityPaused(input: {
  readonly flavor: Pick<AcpAdapterV2Flavor, "isDetachedBackgroundTool">;
  readonly getOpenAgentRequests: () => {
    readonly ids: ReadonlySet<string>;
    readonly overflow: number;
  };
  readonly pendingRuntimeRequests: Ref.Ref<Map<string, PendingRuntimeRequest>>;
  readonly hasDeferredBackgroundWork: (context: ActiveAcpTurn) => boolean;
}) {
  return Effect.fn("AcpAdapterV2.promptInactivityPaused")(function* (context: ActiveAcpTurn) {
    const open = input.getOpenAgentRequests();
    if (open.ids.size > 0 || open.overflow > 0 || input.hasDeferredBackgroundWork(context))
      return true;
    if ((yield* Ref.get(input.pendingRuntimeRequests)).size > 0) return true;
    for (const tool of context.tools.values()) {
      if (input.flavor.isDetachedBackgroundTool?.(tool) === true) continue;
      const status = toolStatus(tool.status);
      if (status === "pending" || status === "running" || status === "waiting") return true;
    }
    for (const subagent of context.subagents.values()) {
      if (acpSubagentStatusBlocksTurnSettlement(subagent.task.status)) return true;
    }
    return false;
  });
}

/**
 * When a provider finishes its reply (`usage_update`) yet holds `session/prompt` open (for
 * example `agy` while a native timer or lingering background task is alive), verify after a
 * quiet window that no blocking work or pending inbox wake remains and the session log proves a
 * terminal reply, then release `foregroundIdle` and finalize the turn without killing the agent.
 */
export function makeHeldPromptIdleReplyScheduler(input: {
  readonly driver: ProviderDriverKind;
  readonly flavor: Pick<AcpAdapterV2Flavor, "hasPendingReply">;
  readonly enabled: () => boolean;
  readonly activeTurn: Ref.Ref<ActiveAcpTurn | null>;
  readonly isHeldPromptIdleBlocked: (context: ActiveAcpTurn) => Effect.Effect<boolean>;
  readonly runAtGeneration: <A>(
    generation: number,
    effect: Effect.Effect<A>,
  ) => Effect.Effect<Option.Option<A>>;
  readonly currentGeneration: Effect.Effect<number>;
  readonly finalizeTurn: (context: ActiveAcpTurn, status: "completed") => Effect.Effect<void>;
  readonly sessionScope: Scope.Scope;
}) {
  return Effect.fn("AcpAdapterV2.scheduleHeldPromptIdleReply")(function* (context: ActiveAcpTurn) {
    if (
      !input.enabled() ||
      context.promptSettled ||
      context.finalized ||
      context.interrupted ||
      context.replyOpen ||
      context.inactivityOutcomeCheck === undefined
    )
      return;
    const runtimeGeneration = yield* input.currentGeneration;
    const idleGeneration = ++context.heldPromptIdleGeneration;
    const outcomeCheck = context.inactivityOutcomeCheck;
    const stillEligible = Effect.gen(function* () {
      if (
        context.finalized ||
        context.interrupted ||
        context.promptSettled ||
        context.replyOpen ||
        context.heldPromptIdleGeneration !== idleGeneration ||
        context.inactivityOutcomeCheck !== outcomeCheck
      )
        return false;
      if ((yield* Ref.get(input.activeTurn)) !== context) return false;
      if (!(yield* Deferred.isDone(context.promptDispatched))) return false;
      if (yield* Deferred.isDone(context.promptWireSettled)) return false;
      return !(yield* input.isHeldPromptIdleBlocked(context));
    });
    yield* Effect.gen(function* () {
      for (const delayMs of HELD_PROMPT_IDLE_RETRY_DELAYS_MS) {
        yield* Effect.sleep(Duration.millis(delayMs));
        const eligible = yield* input.runAtGeneration(runtimeGeneration, stillEligible);
        if (Option.isNone(eligible) || !eligible.value) return;
        // Run filesystem and SQLite checks outside runtimeCallbackPermit so streaming never stalls.
        if (
          input.flavor.hasPendingReply !== undefined &&
          (yield* input.flavor.hasPendingReply(context.nativeThreadId))
        )
          return;
        const outcome = yield* readIdleReplyPromptOutcome(outcomeCheck, input.driver);
        if (outcome !== "completed") continue;
        yield* input.runAtGeneration(
          runtimeGeneration,
          Effect.gen(function* () {
            if (!(yield* stillEligible)) return;
            context.promptSettled = true;
            context.promptSettledStatus = "completed";
            yield* Deferred.succeed(context.foregroundIdle, undefined);
            yield* input.finalizeTurn(context, "completed");
          }),
        );
        return;
      }
    }).pipe(Effect.forkIn(input.sessionScope), Effect.asVoid);
  });
}

export function makeAcpRetireInactivePrompt(input: {
  readonly driver: ProviderDriverKind;
  readonly flavor: AcpAdapterV2Flavor;
  readonly providerSessionId: ProviderSessionId;
  readonly activeTurn: Ref.Ref<ActiveAcpTurn | null>;
  readonly getOpenAgentRequests: () => AcpOpenAgentRequests;
  readonly runAtGeneration: <A>(
    generation: number,
    effect: Effect.Effect<A>,
  ) => Effect.Effect<Option.Option<A>>;
  readonly promptInactivityPaused: (context: ActiveAcpTurn) => Effect.Effect<boolean>;
  readonly quarantineNativeTransportAtGeneration: (generation: number) => Effect.Effect<void>;
  readonly advanceRuntimeCallbackGeneration: Effect.Effect<number>;
  readonly markRestartRequired: Effect.Effect<void>;
  readonly cancelPendingRuntimeRequests: () => Effect.Effect<void>;
  readonly terminalizeOpenForegroundTools: (
    context: ActiveAcpTurn,
    status: "failed",
  ) => Effect.Effect<void>;
  readonly finalizeTurn: (
    context: ActiveAcpTurn,
    status: "completed" | "failed",
    failure?: OrchestrationV2ProviderFailure,
    options?: { readonly threadDisposition?: "broken" | "reusable" },
  ) => Effect.Effect<void>;
  readonly closeRuntimeScope: Effect.Effect<void>;
}) {
  return Effect.fn("AcpAdapterV2.retireInactivePrompt")(function* (
    context: ActiveAcpTurn,
    generation: number,
    timeoutMillis: number,
    dispatched: Deferred.Deferred<void, never>,
  ) {
    const retired = yield* input.runAtGeneration(
      generation,
      Effect.gen(function* () {
        if (context.finalized || context.interrupted || context.promptDispatched !== dispatched)
          return "done" as const;
        if ((yield* Ref.get(input.activeTurn)) !== context) return "done" as const;
        if (yield* Deferred.isDone(context.promptWireSettled)) return "done" as const;
        const now = yield* Clock.currentTimeMillis;
        if (context.lastProgressAt + timeoutMillis > now) return "rearm" as const;
        if (yield* input.promptInactivityPaused(context)) {
          context.lastProgressAt = now;
          return "rearm" as const;
        }
        context.inactivityWatchdog = undefined;
        const open = input.getOpenAgentRequests();
        open.ids.clear();
        open.overflow = 0;
        yield* input.quarantineNativeTransportAtGeneration(generation);
        yield* input.advanceRuntimeCallbackGeneration;
        yield* input.markRestartRequired;
        yield* input.cancelPendingRuntimeRequests();
        yield* input.terminalizeOpenForegroundTools(context, "failed");
        const recorded = yield* readRetiredPromptOutcome(
          context.inactivityOutcomeCheck,
          input.driver,
        );
        if (recorded === "completed") {
          yield* input.finalizeTurn(context, "completed");
          return "retired" as const;
        }
        const minutes = Math.max(1, Math.round(timeoutMillis / 60_000));
        yield* input.finalizeTurn(
          context,
          "failed",
          recorded ??
            makeProviderFailure({
              class: "provider_error",
              message: `${input.flavor.runtimeHarness ?? input.driver} sent nothing for ${minutes} ${minutes === 1 ? "minute" : "minutes"}, so GOAT stopped the turn and restarted the agent. Send a message to continue.`,
            }),
          {
            threadDisposition:
              recorded?.code === "INVALID_THINKING_SIGNATURE" ? "broken" : "reusable",
          },
        );
        return "retired" as const;
      }),
    );
    if (Option.isNone(retired) || retired.value !== "retired") {
      return Option.getOrElse(retired, () => "done" as const);
    }
    yield* Effect.logWarning("orchestration-v2.acp-prompt-inactive", {
      driver: input.driver,
      providerSessionId: input.providerSessionId,
      providerTurnId: context.providerTurnId,
      timeoutMillis,
    });
    yield* input.closeRuntimeScope;
    return "retired" as const;
  });
}

export const watchAcpPromptInactivity = Effect.fn("AcpAdapterV2.watchPromptInactivity")(function* (
  context: ActiveAcpTurn,
  timeoutMillis: number,
  dispatched: Deferred.Deferred<void, never>,
  retire: () => Effect.Effect<"done" | "rearm" | "retired">,
) {
  yield* Deferred.await(dispatched);
  const dispatchedAt = yield* Clock.currentTimeMillis;
  if (context.promptDispatched !== dispatched) return;
  context.lastProgressAt = dispatchedAt;
  while (context.promptDispatched === dispatched) {
    const sliceStartedAt = yield* Clock.currentTimeMillis;
    const remaining = context.lastProgressAt + timeoutMillis - sliceStartedAt;
    if (remaining > 0) {
      const slice = Math.min(remaining, acpTiming.ACP_PROMPT_INACTIVITY_SLICE_MILLIS);
      yield* Effect.sleep(Duration.millis(slice));
      // Host sleep is not agent silence. Timers either fire late on wake (macOS, Windows)
      // or pause while the wall clock jumps (Linux); both overrun a short slice.
      const now = yield* Clock.currentTimeMillis;
      if (
        context.promptDispatched === dispatched &&
        now - sliceStartedAt > slice + acpTiming.ACP_HOST_SLEEP_TOLERANCE_MILLIS
      ) {
        context.lastProgressAt = now;
      }
      continue;
    }
    if ((yield* retire()) !== "rearm") return;
  }
});
