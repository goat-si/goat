import { expect, it } from "@effect/vitest";
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";
import * as Queue from "effect/Queue";
import { awaitThreadState, synchronized, titleUpdated } from "./threadsSyncFixtures.ts";
import { BASE_PROJECTION, CACHED_SNAPSHOT_SEQUENCE, makeHarness } from "./threadsSync.testkit.ts";

it.effect("ignores live overlay markers without changing the durable cursor", () =>
  Effect.gen(function* () {
    const harness = yield* makeHarness({ cached: BASE_PROJECTION });
    yield* Queue.offerAll(harness.inputs, [
      { kind: "live-overlay-sync", epoch: "epoch-1" },
      { kind: "live-overlay-reset" },
      synchronized(),
    ]);
    const live = yield* awaitThreadState(harness.observed, (value) => value.status === "live");
    expect(live.sequence).toBe(CACHED_SNAPSHOT_SEQUENCE);
    yield* Queue.offer(harness.inputs, titleUpdated("After", CACHED_SNAPSHOT_SEQUENCE + 1));
    const next = yield* awaitThreadState(
      harness.observed,
      (value) => Option.getOrNull(value.data)?.thread.title === "After",
    );
    expect(next.sequence).toBe(CACHED_SNAPSHOT_SEQUENCE + 1);
  }),
);
