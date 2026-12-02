import type { ProviderDriverKind } from "@goat/contracts";
import * as ProviderAdapter from "@goat/provider-core/server/ProviderAdapter";
import * as Deferred from "effect/Deferred";
import * as Effect from "effect/Effect";
import * as Fiber from "effect/Fiber";
import * as Option from "effect/Option";
import * as Ref from "effect/Ref";
import type * as Scope from "effect/Scope";
import type * as Semaphore from "effect/Semaphore";
import type * as EffectAcpErrors from "effect-acp/errors";
import type * as EffectAcpSchema from "effect-acp/compat";
import type { ActiveAcpTurn } from "./activeTurn.ts";
import { sendPromptWhenIdle } from "./promptWhenIdle.ts";
import type { PromptOutcomeCheck } from "./retiredPromptOutcome.ts";

/** Numbers the turn's next prompt; the check turns true once a later prompt follows it. */
export function followNextPrompt(context: ActiveAcpTurn): () => boolean {
  const sequence = ++context.promptSequence;
  return () => context.promptSequence !== sequence;
}

export interface AcpPromptSettle {
  readonly generation: number;
  readonly checkPromptOutcome: PromptOutcomeCheck | undefined;
}

export interface AcpPromptSteerDeps {
  readonly driver: ProviderDriverKind;
  readonly activeTurn: Ref.Ref<ActiveAcpTurn | null>;
  readonly transitionPermit: Semaphore.Semaphore;
  readonly currentGeneration: Effect.Effect<number>;
  readonly atGeneration: <A>(
    generation: number,
    effect: Effect.Effect<A>,
  ) => Effect.Effect<Option.Option<A>>;
  readonly sessionScope: Scope.Scope;
  readonly promptContent: (
    message: ProviderAdapter.ProviderAdapterV2SteerInput["message"],
  ) => Effect.Effect<
    ReadonlyArray<EffectAcpSchema.ContentBlock>,
    ProviderAdapter.ProviderAdapterProtocolError
  >;
  /** MCP app context the session has not seen; committed once the steered turn completes. */
  readonly appContext: (
    sessionId: string,
    turnInput: ProviderAdapter.ProviderAdapterV2SteerInput,
  ) => Effect.Effect<
    {
      readonly blocks: ReadonlyArray<EffectAcpSchema.ContentBlock>;
      readonly commit: () => boolean;
    },
    ProviderAdapter.ProviderAdapterProtocolError
  >;
  readonly watchOutcome: (
    sessionId: string,
    turnStart?: PromptOutcomeCheck,
  ) => Effect.Effect<PromptOutcomeCheck | undefined>;
  readonly startInactivityWatchdog: (
    context: ActiveAcpTurn,
    settle: AcpPromptSettle,
    options?: { readonly forceRestart?: boolean },
  ) => Effect.Effect<void>;
  readonly prompt: (
    prompt: ReadonlyArray<EffectAcpSchema.ContentBlock>,
    options: {
      readonly dispatched: Deferred.Deferred<void>;
      readonly released: Deferred.Deferred<void>;
    },
  ) => Effect.Effect<EffectAcpSchema.PromptResponse, EffectAcpErrors.AcpError>;
  readonly followPrompt: (
    context: ActiveAcpTurn,
    prompt: (
      superseded: () => boolean,
    ) => Effect.Effect<EffectAcpSchema.PromptResponse, EffectAcpErrors.AcpError>,
    settle: AcpPromptSettle,
  ) => Effect.Effect<void>;
}

/** Reopens the turn for a steer prompt and returns the earlier prompt's runtime release. */
const reopenTurnForSteer = Effect.fnUntraced(function* (context: ActiveAcpTurn) {
  const released = context.foregroundIdle;
  context.foregroundIdle = yield* Deferred.make<void>();
  const previousPromptSettled = yield* Deferred.isDone(context.promptWireSettled);
  if (previousPromptSettled) {
    context.promptWireSettled = yield* Deferred.make<void, never>();
    context.promptDispatched = yield* Deferred.make<void, never>();
  }
  context.promptSettled = false;
  context.promptSettledStatus = null;
  context.backgroundFinalizeGeneration += 1;
  context.heldPromptIdleGeneration += 1;
  return { released, previousPromptSettled };
});

/**
 * Sends a steer as the turn's next `session/prompt` while the earlier one still runs, with no
 * `session/cancel`, so the agent's tools and subagents keep running. The earlier prompt's return
 * no longer settles the turn; the latest prompt's stop reason does.
 */
export function makeAcpPromptSteer(deps: AcpPromptSteerDeps) {
  const notSteerable = (providerTurnId: string, reason: string) =>
    new ProviderAdapter.ProviderAdapterProtocolError({
      driver: deps.driver,
      detail: `Provider turn ${providerTurnId} ${reason}.`,
    });
  return Effect.fn("AcpAdapterV2.steerWithPrompt")(function* (
    turnInput: ProviderAdapter.ProviderAdapterV2SteerInput,
  ) {
    const blocks = yield* deps.promptContent(turnInput.message);
    const dispatch = yield* deps.transitionPermit.withPermit(
      Effect.gen(function* () {
        const context = yield* Ref.get(deps.activeTurn);
        if (
          context === null ||
          context.finalized ||
          context.interrupted ||
          context.providerTurnId !== turnInput.providerTurnId
        ) {
          return yield* notSteerable(
            turnInput.providerTurnId,
            "is not active and cannot be steered",
          );
        }
        const app = yield* deps.appContext(context.nativeThreadId, turnInput);
        const prompt = [...app.blocks, ...blocks];
        const generation = yield* deps.currentGeneration;
        const checkPromptOutcome = yield* deps.watchOutcome(
          context.nativeThreadId,
          context.turnOutcomeCheck,
        );
        const settle = { generation, checkPromptOutcome };
        const dispatched = yield* Deferred.make<void>();
        const steered = yield* deps.atGeneration(
          generation,
          Effect.gen(function* () {
            if (context.finalized || context.interrupted) return false;
            context.turnOutcomeCheck ??= checkPromptOutcome;
            const { released, previousPromptSettled } = yield* reopenTurnForSteer(context);
            const earlierCommit = context.appContextCommit;
            context.appContextCommit = () => {
              const earlier = earlierCommit?.() ?? false;
              return app.commit() || earlier;
            };
            // Replacing an unsettled prompt does not record provider progress.
            yield* deps.startInactivityWatchdog(context, settle, {
              forceRestart: previousPromptSettled,
            });
            const steerReleased = context.foregroundIdle;
            yield* deps
              .followPrompt(
                context,
                (superseded) =>
                  sendPromptWhenIdle(
                    context,
                    () => deps.prompt(prompt, { dispatched, released: steerReleased }),
                    superseded,
                  ),
                settle,
              )
              .pipe(Effect.forkIn(deps.sessionScope));
            yield* Deferred.succeed(released, undefined);
            return true;
          }),
        );
        if (!Option.contains(steered, true)) return undefined;
        const promptDispatched = context.promptDispatched;
        // The provider prompt lives on if its caller stops waiting for dispatch.
        return yield* Effect.raceFirst(
          Deferred.await(dispatched).pipe(Effect.as(true)),
          Deferred.await(context.completed).pipe(Effect.andThen(Deferred.isDone(dispatched))),
        ).pipe(
          Effect.tap((accepted) =>
            accepted ? Deferred.succeed(promptDispatched, undefined) : Effect.void,
          ),
          Effect.forkIn(deps.sessionScope),
        );
      }),
    );
    if (dispatch === undefined || !(yield* Fiber.join(dispatch))) {
      return yield* notSteerable(turnInput.providerTurnId, "ended before it could be steered");
    }
  });
}
