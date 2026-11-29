import { assert, it } from "@effect/vitest";
import { isReaderAdmissionOverload } from "@goat/shared/nodeSqliteClient";
import * as Deferred from "effect/Deferred";
import * as Effect from "effect/Effect";
import * as Fiber from "effect/Fiber";
import * as TestClock from "effect/testing/TestClock";
import { makeFilteredScanAdmission } from "./filteredScanAdmission.ts";

const setup = Effect.gen(function* () {
  const admit = makeFilteredScanAdmission();
  const release = yield* Deferred.make<void>();
  let entered = 0;
  const active = () =>
    admit(
      Effect.sync(() => {
        entered++;
      }).pipe(Effect.andThen(Deferred.await(release))),
    );
  const holders = yield* Effect.forEach([1, 2], () =>
    Effect.forkChild(Effect.result(active()), { startImmediately: true }),
  );
  assert.equal(entered, 2);
  const waiters = yield* Effect.forEach(Array.from({ length: 8 }), () =>
    Effect.forkChild(Effect.result(active()), { startImmediately: true }),
  );
  return { admit, release, holders, waiters, active };
});

it.effect("rejects the eleventh scan while two run and eight wait", () =>
  Effect.gen(function* () {
    const { active } = yield* setup;
    const overflow = yield* Effect.forkChild(Effect.result(active()), { startImmediately: true });
    assert.isDefined(overflow.pollUnsafe());
    const result = yield* Fiber.join(overflow);
    assert.equal(result._tag, "Failure");
    if (result._tag === "Failure") assert.isTrue(isReaderAdmissionOverload(result.failure));
  }),
);

it.effect("a scan waiting for admission expires after ten seconds", () =>
  Effect.gen(function* () {
    const { waiters } = yield* setup;
    yield* TestClock.adjust("9999 millis");
    assert.isUndefined(waiters[0]?.pollUnsafe());
    yield* TestClock.adjust("1 millis");
    assert.isDefined(waiters[0]?.pollUnsafe());
    const result = yield* Fiber.join(waiters[0]!);
    assert.isTrue(result._tag === "Failure" && isReaderAdmissionOverload(result.failure));
  }),
);

it.effect("cancelling a waiting scan frees its admission slot", () =>
  Effect.gen(function* () {
    const { active, waiters, release, holders } = yield* setup;
    yield* Fiber.interrupt(waiters[0]!);
    const replacement = yield* Effect.forkChild(active(), { startImmediately: true });
    assert.isUndefined(replacement.pollUnsafe());
    const overflow = yield* Effect.result(active());
    assert.isTrue(overflow._tag === "Failure" && isReaderAdmissionOverload(overflow.failure));
    yield* Deferred.succeed(release, undefined);
    yield* Effect.forEach([...holders, ...waiters.slice(1)], Fiber.join);
    yield* Fiber.join(replacement);
  }),
);
