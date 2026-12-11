import * as Duration from "effect/Duration";
import * as Effect from "effect/Effect";
import * as Exit from "effect/Exit";
import * as Option from "effect/Option";
import * as Stream from "effect/Stream";
import * as SubscriptionRef from "effect/SubscriptionRef";

import type * as RpcSession from "../rpc/session.ts";
import type { SupervisorConnectionPhase, SupervisorConnectionState } from "./model.ts";
import type { EnvironmentSupervisor } from "./supervisor.ts";

/**
 * The result of one bounded connection check (a pull to refresh). Only live and
 * reconnected are success; the rest leave the existing connection notice as the truth.
 */
export type EnvironmentCheckOutcome =
  /** The session that was current when the check started answered a round trip. */
  | "live"
  /** A different session than the starting one connected and answered a round trip. */
  | "reconnected"
  /** Offline or blocked after the retry, or the budget ended in backoff. */
  | "failed"
  /** The machine is outside active demand; nothing was dialed. */
  | "skipped"
  /** The budget ended before any session answered. */
  | "timeout";

export const DEFAULT_CHECK_BUDGET: Duration.Input = "10 seconds";
export const DEFAULT_CHECK_PROBE_TIMEOUT: Duration.Input = "5 seconds";

export interface CheckSupervisorNowOptions {
  readonly budget?: Duration.Input;
  readonly probeTimeout?: Duration.Input;
}

type CheckedSupervisor = Pick<EnvironmentSupervisor["Service"], "state" | "session" | "retryNow">;

/**
 * Probes the current session; when it does not answer, asks the supervisor to retry and
 * follows its states within one budget. A probe left unanswered is an ordinary request, so
 * the lease's own unanswered-request watchdog may start a recovery the loop then follows.
 */
export const checkSupervisorNow = (
  supervisor: CheckedSupervisor,
  options: CheckSupervisorNowOptions = {},
): Effect.Effect<EnvironmentCheckOutcome> =>
  Effect.suspend(() => {
    const probeTimeout = options.probeTimeout ?? DEFAULT_CHECK_PROBE_TIMEOUT;
    let lastPhase: SupervisorConnectionPhase | null = null;

    const currentSession = SubscriptionRef.get(supervisor.session).pipe(
      Effect.map(Option.getOrUndefined),
    );
    const sessionLeaves = (from: RpcSession.RpcSession | undefined) =>
      SubscriptionRef.changes(supervisor.session).pipe(
        Stream.filter((next) => Option.getOrUndefined(next) !== from),
        Stream.runHead,
        Effect.asVoid,
      );
    const stateLeaves = (from: SupervisorConnectionState) =>
      SubscriptionRef.changes(supervisor.state).pipe(
        Stream.filter((next) => next !== from),
        Stream.runHead,
        Effect.asVoid,
      );
    const nextChange = (state: SupervisorConnectionState, session: RpcSession.RpcSession | undefined) =>
      Effect.raceFirst(stateLeaves(state), sessionLeaves(session));
    // A replaced session closes the old one, so its probe counts as failed at once.
    const answers = (session: RpcSession.RpcSession) =>
      Effect.raceFirst(
        session.probe.pipe(
          Effect.timeoutOption(probeTimeout),
          Effect.exit,
          Effect.map((exit) => Exit.isSuccess(exit) && Option.isSome(exit.value)),
        ),
        sessionLeaves(session).pipe(Effect.as(false)),
      );

    const run = Effect.gen(function* () {
      const startState = yield* SubscriptionRef.get(supervisor.state);
      const startSession = yield* currentSession;
      lastPhase = startState.phase;
      // The device reports no network: nothing can answer, and a retry would publish the same
      // offline state again (equal states are not republished), so say so at once.
      if (startState.network === "offline" && startState.phase !== "connected") {
        return "failed" as const;
      }
      if (
        startState.phase === "connected" &&
        startSession !== undefined &&
        (yield* answers(startSession))
      ) {
        return "live" as const;
      }

      const beforeRetry = yield* SubscriptionRef.get(supervisor.state);
      yield* supervisor.retryNow;
      for (;;) {
        const state = yield* SubscriptionRef.get(supervisor.state);
        const session = yield* currentSession;
        lastPhase = state.phase;
        if (state.phase === "connected" && session !== undefined) {
          if (yield* answers(session)) {
            return session === startSession ? ("live" as const) : ("reconnected" as const);
          }
        } else if (
          // A state published before the retry took effect is not its answer yet.
          state !== beforeRetry &&
          (state.phase === "offline" || state.phase === "blocked")
        ) {
          return "failed" as const;
        }
        yield* nextChange(state, session);
      }
    });

    return run.pipe(
      Effect.timeoutOption(options.budget ?? DEFAULT_CHECK_BUDGET),
      Effect.map(
        Option.getOrElse((): EnvironmentCheckOutcome =>
          lastPhase === "backoff" ? "failed" : "timeout",
        ),
      ),
    );
  });
