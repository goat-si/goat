import { expect, it } from "@effect/vitest";
import * as Deferred from "effect/Deferred";
import * as Effect from "effect/Effect";
import * as Fiber from "effect/Fiber";
import * as TestClock from "effect/testing/TestClock";

import { makeHostFanOutFlights, withHostFanOutDeadline } from "./hostFanOutDeadline.ts";

it.effect("polls of a stalled host on one key share one read, each failing host_unavailable", () =>
  Effect.gen(function* () {
    const flights = makeHostFanOutFlights();
    const started = yield* Deferred.make<void>();
    const release = yield* Deferred.make<string>();
    let reads = 0;
    const read = Effect.sync(() => {
      reads += 1;
    }).pipe(
      Effect.andThen(Deferred.succeed(started, undefined)),
      Effect.andThen(Deferred.await(release)),
    );
    const poll = read.pipe(withHostFanOutDeadline("box", { flights, key: "caller\u0000box" }));

    for (let attempt = 0; attempt < 5; attempt++) {
      const call = yield* poll.pipe(Effect.flip, Effect.forkChild({ startImmediately: true }));
      yield* Deferred.await(started);
      yield* TestClock.adjust(15_000);
      expect(yield* Fiber.join(call)).toMatchObject({ code: "host_unavailable" });
    }
    expect(reads).toBe(1);

    // A poll joining the late read gets its answer; the finished read leaves the map.
    const joined = yield* poll.pipe(Effect.forkChild({ startImmediately: true }));
    yield* Deferred.succeed(release, "late answer");
    expect(yield* Fiber.join(joined)).toBe("late answer");
    expect(reads).toBe(1);
    expect(yield* poll).toBe("late answer");
    expect(reads).toBe(2);
  }),
);

it.effect("reads on different keys, or without a flight, never share", () =>
  Effect.gen(function* () {
    const flights = makeHostFanOutFlights();
    let reads = 0;
    const read = Effect.sync(() => ++reads);
    expect(yield* read.pipe(withHostFanOutDeadline("box", { flights, key: "a" }))).toBe(1);
    expect(yield* read.pipe(withHostFanOutDeadline("box", { flights, key: "b" }))).toBe(2);
    expect(yield* read.pipe(withHostFanOutDeadline("box"))).toBe(3);
    expect(flights.size).toBe(0);
  }),
);
