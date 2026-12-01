import { assert, it } from "@effect/vitest";
import { GUEST_SHARE_TTL_MS } from "@goat/contracts";
import * as Deferred from "effect/Deferred";
import * as Effect from "effect/Effect";
import * as Stream from "effect/Stream";
import * as TestClock from "effect/testing/TestClock";

import { layerTest, shareThread, writeItem } from "./GuestShareService.testkit.ts";

it.effect("ends a running command's output when the link expires, before the next recheck", () =>
  Effect.gen(function* () {
    const { guestShares, credential } = yield* shareThread;
    const { token: session } = yield* guestShares.redeem({ credential, name: "Sam" });
    const command = yield* writeItem("item:running", {
      type: "command_execution",
      status: "running",
      input: "ls /work/src",
      output: "before-expiry\n",
    });
    // Opening 10s after the share puts the 30s rechecks at 10s past each half minute, off the expiry.
    yield* TestClock.adjust("10 seconds");
    const opened = yield* Deferred.make<void>();
    const collecting = yield* (yield* guestShares.commandOutput(session, command)).pipe(
      Stream.tap(() => Deferred.succeed(opened, undefined)),
      Stream.runCollect,
      Effect.forkChild,
    );
    yield* Deferred.await(opened);
    yield* TestClock.adjust(GUEST_SHARE_TTL_MS - 10_000 - 1);
    assert.isUndefined(collecting.pollUnsafe());
    yield* TestClock.adjust(2);
    assert.isDefined(collecting.pollUnsafe());
  }).pipe(Effect.provide(layerTest)),
);
