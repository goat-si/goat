import { OrchestrationV2GetThreadProjectionError, ThreadId } from "@goat2/contracts";
import { Cause, Effect } from "effect";
import { describe, expect, it } from "vite-plus/test";
import { Goat2SubscriptionError } from "../goat2/wire.ts";
import { makeThreadSubscriptionRecovery } from "./threadSubscriptionRecovery.ts";

describe("thread subscription recovery", () => {
  it("preserves an outdated remote refusal on a cold socket open", async () => {
    const observed: Array<[string | null, string | undefined]> = [];
    await Effect.runPromise(Effect.gen(function* () {
      const recovery = yield* makeThreadSubscriptionRecovery({
        isCold: () => true,
        setStreamError: (message, code) => Effect.sync(() => { observed.push([message, code]); }),
        logAttributes: {},
      });
      recovery.openColdOverSocket(true);
      const error = new OrchestrationV2GetThreadProjectionError({
        threadId: ThreadId.make("remote"), message: "old host",
        cause: new Goat2SubscriptionError({ code: "remote_outdated", message: "old host" }),
      });
      yield* recovery.onExpectedFailure(Cause.fail(error));
    }));
    expect(observed).toEqual([["old host", "remote_outdated"]]);
  });
});
