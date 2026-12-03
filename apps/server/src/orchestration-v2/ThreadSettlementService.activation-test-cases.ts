import { assert, it } from "@effect/vitest";
import * as Deferred from "effect/Deferred";
import * as Effect from "effect/Effect";
import * as Queue from "effect/Queue";
import { TestClock } from "effect/testing";
import * as ThreadSettlementService from "./ThreadSettlementService.ts";
import { appThread, settledEvent } from "./ThreadSettlementService.admission-test-cases.ts";
import type * as Fixture from "./ThreadSettlementService.test.ts";

export const settlementActivationTests = ({
  makeHarness,
  makeSnapshot,
  startHarness,
}: {
  makeHarness: typeof Fixture.makeHarness;
  makeSnapshot: typeof Fixture.makeSnapshot;
  startHarness: typeof Fixture.startHarness;
}) => {
  it.effect("keeps the terminals of a thread re-engaged before the event ran", () =>
    Effect.scoped(
      Effect.gen(function* () {
        const settled = appThread("reengaged-thread", "settled");
        const reengaged = appThread("reengaged-thread", "active");
        const marker = appThread("marker-thread", "settled");
        const fixture = yield* makeHarness({
          snapshot: makeSnapshot([]),
          currentThreads: [reengaged, marker],
        });
        yield* Effect.gen(function* () {
          const service = yield* ThreadSettlementService.ThreadSettlementServiceV2;
          yield* startHarness(service, fixture.activation, fixture.snapshotReads);
          yield* fixture.publishEvent(settledEvent(settled));
          yield* fixture.publishEvent(settledEvent(marker));
          assert.deepStrictEqual(yield* Queue.take(fixture.closedIdle), { threadId: marker.id });
        }).pipe(Effect.provide(fixture.layer));
      }),
    ),
  );
  it.effect("closes terminals for a settlement committed before activation", () =>
    Effect.scoped(
      Effect.gen(function* () {
        const settled = appThread("startup-settled", "settled");
        const fixture = yield* makeHarness({
          snapshot: makeSnapshot([]),
          currentThreads: [settled],
        });
        yield* Effect.gen(function* () {
          const service = yield* ThreadSettlementService.ThreadSettlementServiceV2;
          yield* service.start();
          yield* fixture.commitEvent(settledEvent(settled));
          yield* Deferred.succeed(fixture.activation, undefined);
          yield* TestClock.adjust(0);
          assert.equal(yield* Queue.size(fixture.closedIdle), 1);
          assert.deepStrictEqual(yield* Queue.take(fixture.closedIdle), { threadId: settled.id });
        }).pipe(Effect.provide(fixture.layer));
      }),
    ),
  );
};
