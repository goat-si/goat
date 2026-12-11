import { expect, it } from "@effect/vitest";
import { WS_METHODS } from "@goat2/contracts";
import * as Deferred from "effect/Deferred";
import * as Effect from "effect/Effect";
import * as Duration from "effect/Duration";
import * as Logger from "effect/Logger";
import * as Queue from "effect/Queue";
import * as RpcSerialization from "effect/rpc/RpcSerialization";
import * as Socket from "effect/socket/Socket";
import * as TestClock from "effect/testing/TestClock";
import { makeWsRpcSocketProtocol, WsRpcGroup } from "./protocol.ts";

it("installs exactly the declared memory routes for every client", () => {
  const methods = [...WsRpcGroup.requests.keys()].filter((tag) => tag.startsWith("memory."));
  const declared = Object.values(WS_METHODS).filter((tag) => tag.startsWith("memory."));
  expect(methods.sort()).toEqual(declared.sort());
});

it("installs every hub node RPC for web, desktop and mobile clients", () => {
  expect([...WsRpcGroup.requests.keys()].filter((tag) => tag.startsWith("hub.nodes."))).toEqual([
    "hub.nodes.list",
    "hub.nodes.subscribe",
    "hub.nodes.add",
    "hub.nodes.remove",
    "hub.nodes.check",
    "hub.nodes.import",
    "hub.nodes.dismissNotice",
  ]);
});

it.effect(
  "saturated server, no network event: socket kept through 299 s of silence, torn down at 300 s",
  () =>
    Effect.scoped(
      Effect.gen(function* () {
        const entered = yield* Deferred.make<void>();
        const expired = yield* Deferred.make<void>();
        const frames = yield* Queue.unbounded<readonly [string]>();
        const socket = Socket.make({
          reader: Deferred.succeed(entered, undefined).pipe(
            Effect.as({
              pull: Queue.take(frames),
              upgrade: () => Effect.void,
            }),
          ),
          writer: Effect.succeed({ write: () => Effect.void, writeAll: () => Effect.void }),
        });
        const protocol = yield* makeWsRpcSocketProtocol(
          Deferred.succeed(expired, undefined).pipe(Effect.asVoid),
          undefined,
          Effect.void,
        ).pipe(
          Effect.provideService(Socket.Socket, socket),
          Effect.provide(RpcSerialization.layerJson),
        );
        yield* protocol.run(1, () => Effect.void).pipe(Effect.forkScoped);
        yield* Deferred.await(entered);
        yield* TestClock.adjust("299 seconds");
        expect(yield* Deferred.isDone(expired)).toBe(false);
        yield* TestClock.adjust("1 second");
        expect(yield* Deferred.isDone(expired)).toBe(true);
      }),
    ),
);

it.effect.each([15, 30] as const)("logs slow after %s seconds of credited silence", (seconds) =>
  Effect.scoped(
    Effect.gen(function* () {
      const logs: unknown[] = [];
      const started = yield* Deferred.make<void>();
      const frames = yield* Queue.unbounded<readonly [string]>();
      const socket = Socket.make({
        reader: Deferred.succeed(started, undefined).pipe(
          Effect.as({ pull: Queue.take(frames), upgrade: () => Effect.void }),
        ),
        writer: Effect.succeed({ write: () => Effect.void, writeAll: () => Effect.void }),
      });
      yield* Effect.gen(function* () {
        const protocol = yield* makeWsRpcSocketProtocol(
          Effect.void,
          Duration.seconds(seconds),
          Effect.void,
        ).pipe(
          Effect.provideService(Socket.Socket, socket),
          Effect.provide(RpcSerialization.layerJson),
        );
        yield* protocol.run(1, () => Effect.void).pipe(Effect.forkScoped);
        yield* Deferred.await(started);
        yield* TestClock.adjust(`${seconds - 1} seconds`);
        expect(logs).toHaveLength(0);
        yield* TestClock.adjust("1 second");
        expect(logs).toHaveLength(1);
        yield* TestClock.adjust("10 seconds");
        expect(logs).toHaveLength(1);
      }).pipe(
        Effect.provide(
          Logger.layer([Logger.make(({ message }) => logs.push(message))], {
            mergeWithExisting: false,
          }),
        ),
      );
    }),
  ),
);
const pingSocket = Effect.fnUntraced(function* () {
  const started = yield* Deferred.make<void>();
  const frames = yield* Queue.unbounded<readonly [string]>();
  const writes: Array<unknown> = [];
  const socket = Socket.make({
    reader: Deferred.succeed(started, undefined).pipe(
      Effect.as({ pull: Queue.take(frames), upgrade: () => Effect.void }),
    ),
    writer: Effect.succeed({
      write: (chunk: unknown) => Effect.sync(() => void writes.push(chunk)),
      writeAll: () => Effect.void,
    }),
  });
  const protocol = yield* makeWsRpcSocketProtocol(
    Effect.void,
    undefined,
    Effect.void,
    "45 seconds",
  ).pipe(Effect.provideService(Socket.Socket, socket), Effect.provide(RpcSerialization.layerJson));
  yield* protocol.run(1, () => Effect.void).pipe(Effect.forkScoped);
  yield* Deferred.await(started);
  const pings = () => writes.filter((chunk) => String(chunk).includes('"Ping"')).length;
  return { frames, pings };
});

it.effect("skips keepalive pings while frames keep arriving within the interval", () =>
  Effect.scoped(
    Effect.gen(function* () {
      const { frames, pings } = yield* pingSocket();
      // A streaming thread: a frame every 10 s for 5 minutes (before: a ping every 45 s, 6 in 5 minutes).
      for (let second = 10; second <= 300; second += 10) {
        yield* TestClock.adjust("10 seconds");
        yield* Queue.offer(frames, ['{"_tag":"Pong"}']);
        yield* Effect.yieldNow;
      }
      expect(pings()).toBe(0);
    }),
  ),
);

it.effect("still pings once per interval when the socket is silent", () =>
  Effect.scoped(
    Effect.gen(function* () {
      const { pings } = yield* pingSocket();
      yield* TestClock.adjust("44 seconds");
      expect(pings()).toBe(0);
      yield* TestClock.adjust("1 second");
      expect(pings()).toBe(1);
      yield* TestClock.adjust("45 seconds");
      expect(pings()).toBe(2);
    }),
  ),
);
