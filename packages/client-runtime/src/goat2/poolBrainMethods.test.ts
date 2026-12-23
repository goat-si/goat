import { GOAT2_POOL_PRIMARY_SET_METHOD } from "@goat2/client/pool-brain";
import * as Effect from "effect/Effect";
import type * as Scope from "effect/Scope";
import { describe, expect, it } from "vite-plus/test";
import { registerGoat2PoolBrainMethods, setGoat2PoolPrimary } from "./poolBrainMethods.ts";
import { goat2Methods } from "./session.ts";
import { makeHostDouble } from "./testing/hostDouble.ts";
import { makeGoat2Wire } from "./wire.ts";

const run = <A, E>(effect: Effect.Effect<A, E, Scope.Scope>) => Effect.runPromise(Effect.scoped(effect));

describe("goat2.poolPrimarySet (phone)", () => {
  it("is registered on the session", () => {
    expect(Object.keys(registerGoat2PoolBrainMethods())).toEqual([GOAT2_POOL_PRIMARY_SET_METHOD]);
    expect(typeof goat2Methods[GOAT2_POOL_PRIMARY_SET_METHOD]).toBe("function");
  });

  it("sends the machine or Auto and answers the primary computer the record names", async () => {
    const host = makeHostDouble({
      command: (frame) => frame.type === "pool_primary_set"
        ? { type: "command_result", ok: true, value: { poolPrimary: (frame as { primary?: string }).primary ? { primarySet: (frame as { primary?: string }).primary } : {} } }
        : { type: "command_result", ok: true },
    } as Parameters<typeof makeHostDouble>[0]);
    const answers = await run(Effect.gen(function* () {
      const wire = yield* makeGoat2Wire(host.socket);
      yield* wire.hello;
      return [yield* setGoat2PoolPrimary(wire, { primary: "m-c" }), yield* setGoat2PoolPrimary(wire, { primary: null })] as const;
    }));
    expect(answers).toEqual([{ ok: true, primarySet: "m-c" }, { ok: true, primarySet: null }]);
    expect(host.sent.filter((f) => f.type === "pool_primary_set").map(({ type, primary }) => ({ type, ...(primary === undefined ? {} : { primary }) }))).toEqual([
      { type: "pool_primary_set", primary: "m-c" },
      { type: "pool_primary_set" },
    ]);
  });

  it("answers the host's reason on a refusal and sends nothing for a malformed machine", async () => {
    const host = makeHostDouble({
      command: () => ({ type: "command_result", ok: false, error: { code: "invalid_request", reason: "worker", message: "That machine is a worker", retryable: false } }),
    } as Parameters<typeof makeHostDouble>[0]);
    const answers = await run(Effect.gen(function* () {
      const wire = yield* makeGoat2Wire(host.socket);
      yield* wire.hello;
      return [yield* setGoat2PoolPrimary(wire, { primary: "m-w" }), yield* setGoat2PoolPrimary(wire, { primary: 7 })] as const;
    }));
    expect(answers[0]).toEqual({ ok: false, message: "That machine is a worker" });
    expect(answers[1]).toEqual({ ok: false, message: null });
    expect(host.sent.filter((f) => f.type === "pool_primary_set")).toHaveLength(1);
  });
});
