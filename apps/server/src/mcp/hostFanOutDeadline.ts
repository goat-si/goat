import { OrchestratorMcpFailure } from "@goat/contracts";
import * as Deferred from "effect/Deferred";
import * as Effect from "effect/Effect";

const HOST_FAN_OUT_DEADLINE_MS = 15_000;

/** Host reads that may outlive their caller, by flight key; makeHostFanOutFlights per service. */
export type HostFanOutFlights = Map<string, Deferred.Deferred<unknown, unknown>>;

export const makeHostFanOutFlights = (): HostFanOutFlights => new Map();

/** One key per caller, operation, host and arguments, so only identical reads share. */
export const hostFanOutFlightKey = (
  caller: string,
  operation: string,
  host: string,
  args: unknown,
) => [caller, operation, host, JSON.stringify(args)].join("\u0000");

export interface HostFanOutFlight {
  readonly flights: HostFanOutFlights;
  /** Everything the answer depends on: caller, operation, host and arguments. */
  readonly key: string;
}

/**
 * Starts the read, or joins the one already running for the same key, so a poll repeated while a
 * host is stalled does not add another detached read. Claimed in one synchronous step.
 */
const startOrJoin = <A, E, R>(effect: Effect.Effect<A, E, R>, flight?: HostFanOutFlight) =>
  Effect.suspend(() => {
    const running = flight?.flights.get(flight.key);
    if (running !== undefined) return Effect.succeed(running as Deferred.Deferred<A, E>);
    const answer = Deferred.makeUnsafe<A, E>();
    flight?.flights.set(flight.key, answer as Deferred.Deferred<unknown, unknown>);
    // Launch can change the remote before the tunnel manager records its entry.
    // Let it finish after the caller leaves; the answer leaves the map first.
    return effect.pipe(
      Effect.onExit((exit) =>
        Effect.sync(() => {
          if (flight !== undefined && flight.flights.get(flight.key) === answer) {
            flight.flights.delete(flight.key);
          }
        }).pipe(Effect.andThen(Deferred.done(answer, exit))),
      ),
      Effect.forkDetach,
      Effect.as(answer),
    );
  });

/** Bound discovery without interrupting an SSH runtime launch or replacement. */
export const withHostFanOutDeadline = (host: string, flight?: HostFanOutFlight) =>
  Effect.fnUntraced(function* <A, E, R>(effect: Effect.Effect<A, E, R>) {
    const answer = yield* startOrJoin(effect, flight);
    return yield* Deferred.await(answer).pipe(
      Effect.timeoutOrElse({
        duration: HOST_FAN_OUT_DEADLINE_MS,
        orElse: () =>
          Effect.fail(
            new OrchestratorMcpFailure({
              code: "host_unavailable",
              message: `${host} exceeded the ${HOST_FAN_OUT_DEADLINE_MS / 1000}s fan-out deadline. Query it directly with host:${host}, which waits longer.`,
            }),
          ),
      }),
    );
  });
