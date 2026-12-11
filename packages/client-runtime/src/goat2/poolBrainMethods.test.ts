// The Pool's primary computer on the phone (W2-Pool Step 3): goat2.poolPrimarySet sends pool_primary_set and answers the
// record's choice or the host's reason, and an identified session keeps host_status.poolBrain in @goat2/client/pool-brain
// for the phone's Bot screens (and forgets it when the session ends).
import { EnvironmentId } from "@goat2/contracts";
import { GOAT2_POOL_PRIMARY_SET_METHOD, poolBrainStatus, subscribePoolBrainStatus } from "@goat2/client/pool-brain";
import * as Deferred from "effect/Deferred";
import * as Effect from "effect/Effect";
import type * as Scope from "effect/Scope";
import { describe, expect, it } from "vite-plus/test";
import { Goat2PenConnectionTarget } from "../connection/model.ts";
import { registerGoat2PoolBrainMethods, setGoat2PoolPrimary } from "./poolBrainMethods.ts";
import { goat2Methods, makeGoat2RpcSession } from "./session.ts";
import { makeHostDouble } from "./testing/hostDouble.ts";
import { makeGoat2Wire } from "./wire.ts";

const run = <A, E>(effect: Effect.Effect<A, E, Scope.Scope>) => Effect.runPromise(Effect.scoped(effect));
const STATUS = { type: "host_status", pressure: { level: "normal" }, disk: { totalBytes: 1, freeBytes: 1 }, admission: { running: 0, starting: 0 } };
const BRAIN = { machine: "m-b", primarySet: "m-home", primary: "m-home", answering: "m-b", failover: { id: "m-home:3", sleepingMachine: "m-home", answeredBy: "m-b" } };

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

describe("host_status.poolBrain on the phone", () => {
  it("an identified session keeps the paired host's poolBrain for its environment and forgets it when it ends", async () => {
    const target = new Goat2PenConnectionTarget({ environmentId: EnvironmentId.make("pool-machine"), label: "Machine", connectionId: "pen", nodeId: "node", noisePub: "key", relays: [], phoneKeyRef: "ref" });
    const prepared = { environmentId: target.environmentId, label: target.label, target, httpBaseUrl: "http://pen.invalid", socketUrl: "ws://pen.invalid/ws", httpAuthorization: null };
    const host = makeHostDouble({
      hello: { type: "phone_hello", hello: { protocolVersion: 1, minProtocolVersion: 1, capabilities: [], hostVersion: "test" }, environmentId: "pool-machine", label: "Machine", phoneId: "abcdefghijklmnopqrstuvwxyz" },
      subscriptions: { subscribe_host_status: [{ ...STATUS, poolBrain: BRAIN }] },
    } as Parameters<typeof makeHostDouble>[0]);
    expect(poolBrainStatus("pool-machine")).toBeNull();
    const seen = await run(Effect.gen(function* () {
      const arrived = yield* Deferred.make<void>();
      const stop = subscribePoolBrainStatus(() => {
        if (poolBrainStatus("pool-machine") !== null) Deferred.doneUnsafe(arrived, Effect.void);
      });
      yield* Effect.addFinalizer(() => Effect.sync(stop));
      const session = yield* makeGoat2RpcSession(prepared, host.socket);
      yield* session.ready;
      yield* Deferred.await(arrived);
      return poolBrainStatus("pool-machine");
    }));
    expect(seen).toEqual(BRAIN);
    expect(poolBrainStatus("pool-machine")).toBeNull();
  });
});
