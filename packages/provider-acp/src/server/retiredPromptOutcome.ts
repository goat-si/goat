import type { OrchestrationV2ProviderTurn, ProviderDriverKind } from "@goat/contracts";
import * as Clock from "effect/Clock";
import * as Deferred from "effect/Deferred";
import * as Duration from "effect/Duration";
import * as Effect from "effect/Effect";
import type { AcpAdapterV2Flavor } from "./adapterFlavor.ts";
import type { ActiveAcpTurn } from "./activeTurn.ts";
import { acpTiming } from "./deferredBackground.ts";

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

export const readRetiredPromptOutcome = Effect.fn("AcpAdapterV2.readRetiredPromptOutcome")(
  function* (check: PromptOutcomeCheck | undefined, driver: ProviderDriverKind) {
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
  },
);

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
