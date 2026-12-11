import { expect, it } from "@effect/vitest";
import { EnvironmentId, ORCHESTRATION_V2_WS_METHODS } from "@goat2/contracts";
import { Effect, Option, Queue, Stream, SubscriptionRef } from "effect";
import * as TestClock from "effect/testing/TestClock";
import { Goat2PenConnectionTarget } from "../connection/model.ts";
import * as EnvironmentSupervisor from "../connection/supervisor.ts";
import { subscribeDynamic } from "../rpc/client.ts";
import { makeHarness } from "../rpc/client.testkit.ts";
import { makeGoat2RpcSession } from "./session.ts";
import { makeHostDouble } from "./testing/hostDouble.ts";

it.effect("parks an unsupported durable subscription without triggering reload", () => Effect.gen(function* () {
  const target = new Goat2PenConnectionTarget({ environmentId: EnvironmentId.make("machine"), label: "Machine", connectionId: "pen", nodeId: "node", noisePub: "key", relays: [], phoneKeyRef: "ref" });
  const prepared = { environmentId: target.environmentId, label: target.label, target, httpBaseUrl: "http://pen.invalid", socketUrl: "ws://pen.invalid/ws", httpAuthorization: null };
  const session = yield* makeGoat2RpcSession(prepared, makeHostDouble().socket);
  const { activeSession, supervisor } = yield* makeHarness();
  const reload = yield* Queue.unbounded<void>();
  let attempts = 0, defects = 0;
  const tag = ORCHESTRATION_V2_WS_METHODS.subscribeCommandOutput;
  const subscription = subscribeDynamic(tag, () => Effect.sync(() => { attempts++; return {} as never; }), {
    onDefect: () => Effect.sync(() => { defects++; Queue.offerUnsafe(reload, undefined); }),
    resubscribe: Stream.fromQueue(reload),
  }).pipe(Stream.runDrain, Effect.provideService(EnvironmentSupervisor.EnvironmentSupervisor, supervisor), Effect.forkScoped);
  yield* subscription;
  yield* SubscriptionRef.set(activeSession, Option.some(session));
  yield* Effect.yieldNow;
  yield* TestClock.adjust("5 seconds");
  yield* Effect.yieldNow;
  expect(defects).toBe(0);
  expect(attempts).toBe(1);
}));
