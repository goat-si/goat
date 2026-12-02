import { assert, it } from "@effect/vitest";
import {
  CommandId,
  ProviderSessionId,
  ProviderThreadId,
  ProviderTurnId,
  RunAttemptId,
  RunId,
  ThreadId,
} from "@goat/contracts";
import * as DateTime from "effect/DateTime";
import * as Effect from "effect/Effect";
import { makeRestartEffect } from "./RestartEffect.ts";

it.effect(
  "requests a runtime restart on detach and replace session transitions, not in-place restarts",
  () =>
    Effect.gen(function* () {
      const now = yield* DateTime.now;
      const threadId = ThreadId.make("thread:handoff-restart-flag");
      const oldSessionId = ProviderSessionId.make("session:old");
      const replacementSessionId = ProviderSessionId.make("session:replacement");
      const providerThreadId = ProviderThreadId.make("provider-thread:handoff-restart-flag");
      const providerTurnId = ProviderTurnId.make("provider-turn:handoff-restart-flag");
      const interruptedAttemptId = RunAttemptId.make("attempt:handoff-restart-flag");
      const runId = RunId.make("run:handoff-restart-flag");

      const capturedRestartFlags: Array<boolean | undefined> = [];
      const runRestart = makeRestartEffect({
        provider: {
          getStartingRunIdentity: () => Effect.void,
          failStartingRun: () => Effect.void,
          start: () => Effect.void,
        },
        control: {
          applyThreadTitle: () => Effect.void,
          interrupt: () => Effect.void,
          steer: () => Effect.void,
          interruptAndAwaitTerminal: (request) =>
            Effect.sync(() => {
              capturedRestartFlags.push(request.requestRuntimeRestart);
            }),
        },
        sessions: {
          shutdown: Effect.void,
          open: () => Effect.die("unused"),
          get: () => Effect.succeedNone,
          isLive: () => Effect.succeed(false),
          close: () => Effect.void,
          closeInstance: () => Effect.void,
          release: () => Effect.void,
          detach: () => Effect.void,
          otherWorkingThreads: () => Effect.succeed([]),
          settleTurnStart: () => Effect.void,
          releaseUnlessBusy: () => Effect.succeed(true),
        },
      });
      const nowIso = DateTime.formatIso(now);
      const baseEffect = {
        id: "effect:handoff-restart-flag",
        commandId: CommandId.make("command:handoff-restart-flag"),
        threadId,
        status: "pending" as const,
        attemptCount: 0,
        availableAt: nowIso,
        leaseOwner: null,
        leaseExpiresAt: null,
        lastError: null,
        createdAt: nowIso,
        updatedAt: nowIso,
        completedAt: null,
      };
      const baseRequest = {
        type: "provider-turn.restart" as const,
        runId,
        providerSessionId: oldSessionId,
        providerThreadId,
        providerTurnId,
        interruptedAttemptId,
      };

      yield* runRestart(
        {
          ...baseEffect,
          request: { ...baseRequest, sessionTransition: { type: "detach" } },
        },
        false,
      );
      yield* runRestart(
        {
          ...baseEffect,
          request: {
            ...baseRequest,
            sessionTransition: {
              type: "replace",
              replacementProviderSessionId: replacementSessionId,
            },
          },
        },
        false,
      );
      yield* runRestart({ ...baseEffect, request: baseRequest }, false);

      assert.deepEqual(capturedRestartFlags, [true, true, undefined]);
    }),
);
