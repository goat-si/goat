import { expect, it } from "@effect/vitest";
import { WS_METHODS } from "@goat2/contracts";
import * as Deferred from "effect/Deferred";
import * as Clock from "effect/Clock";
import * as Effect from "effect/Effect";
import * as Exit from "effect/Exit";
import * as Fiber from "effect/Fiber";
import * as Duration from "effect/Duration";
import * as Logger from "effect/Logger";
import * as Queue from "effect/Queue";
import * as RpcSerialization from "effect/rpc/RpcSerialization";
import * as Socket from "effect/socket/Socket";
import * as TestClock from "effect/testing/TestClock";
import { makeReaderPump, makeWsRpcSocketProtocol, WsRpcGroup } from "./protocol.ts";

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

const frameSocket = Effect.fnUntraced(function* () {
  const started = yield* Deferred.make<void>();
  const frames = yield* Queue.unbounded<readonly [string]>();
  const socket = Socket.make({
    reader: Deferred.succeed(started, undefined).pipe(
      Effect.as({ pull: Queue.take(frames), upgrade: () => Effect.void }),
    ),
    writer: Effect.succeed({ write: () => Effect.void, writeAll: () => Effect.void }),
  });
  return { started, frames, socket };
});

const nextFiberId = Effect.forkChild(Effect.void).pipe(Effect.map((fiber) => fiber.id));

it.effect("hands inbound frames to the client without forking fibers per frame", () =>
  Effect.scoped(
    Effect.gen(function* () {
      const { started, frames, socket } = yield* frameSocket();
      const received = yield* Queue.unbounded<unknown>();
      const protocol = yield* makeWsRpcSocketProtocol(Effect.void, undefined, Effect.void).pipe(
        Effect.provideService(Socket.Socket, socket),
        Effect.provide(RpcSerialization.layerJson),
      );
      yield* protocol.run(1, (message) => Queue.offer(received, message).pipe(Effect.asVoid)).pipe(Effect.forkScoped);
      yield* Deferred.await(started);
      const before = yield* nextFiberId;
      for (let index = 0; index < 50; index += 1) {
        yield* Queue.offer(frames, ['{"_tag":"Defect","defect":"frame ' + index + '"}']);
        expect(yield* Queue.take(received)).toMatchObject({ _tag: "Defect", defect: "frame " + index });
      }
      const after = yield* nextFiberId;
      // Before: every pull raced the socket against the silence deadline, at least two fibers per frame.
      expect(after - before).toBeLessThan(5);
    }),
  ),
);

it.effect("fails the waiting pull with a ping timeout once the socket stays silent", () =>
  Effect.scoped(
    Effect.gen(function* () {
      const { started, socket } = yield* frameSocket();
      const errors: Array<string> = [];
      const failed = yield* Deferred.make<void>();
      const protocol = yield* makeWsRpcSocketProtocol(Effect.void, undefined, Effect.void).pipe(
        Effect.provideService(Socket.Socket, socket),
        Effect.provide(RpcSerialization.layerJson),
      );
      yield* protocol
        .run(1, (message) =>
          Effect.suspend(() => {
            if (message._tag === "ClientProtocolError") errors.push(String(message.error.reason.cause ?? message.error));
            return Deferred.succeed(failed, undefined);
          }).pipe(Effect.asVoid),
        )
        .pipe(Effect.forkScoped);
      yield* Deferred.await(started);
      yield* TestClock.adjust("300 seconds");
      yield* Deferred.await(failed);
      expect(errors.join(" ")).toContain("ping timeout");
    }),
  ),
);


it.effect("runs one timer per socket: keepalive pings ride the silence tick", () =>
  Effect.scoped(
    Effect.gen(function* () {
      const { started, socket } = yield* frameSocket();
      const clock = yield* Clock.Clock;
      const sleeps: Array<number> = [];
      const counting = {
        ...clock,
        sleep: (duration: Duration.Duration) => {
          sleeps.push(Duration.toMillis(duration));
          // discipline-allow: test-fixed-sleep forwards the protocol's own sleep to the TestClock, only counting it
          return clock.sleep(duration);
        },
      };
      const writes: Array<unknown> = [];
      const pinging = Socket.make({
        reader: socket.reader,
        writer: Effect.succeed({ write: (chunk: unknown) => Effect.sync(() => void writes.push(chunk)), writeAll: () => Effect.void }),
      });
      yield* Effect.gen(function* () {
        const protocol = yield* makeWsRpcSocketProtocol(Effect.void, undefined, Effect.void).pipe(
          Effect.provideService(Socket.Socket, pinging),
          Effect.provide(RpcSerialization.layerJson),
        );
        yield* protocol.run(1, () => Effect.void).pipe(Effect.forkScoped);
      }).pipe(Effect.provideService(Clock.Clock, counting));
      yield* Deferred.await(started);
      yield* TestClock.adjust("60 seconds");
      // Before: Effect's pinger slept beside the silence tick, two timers every 5 s.
      expect(sleeps.filter((millis) => millis === 5_000).length).toBeLessThanOrEqual(13);
      expect(sleeps.filter((millis) => millis !== 5_000 && Number.isFinite(millis))).toEqual([]);
      // A silent socket still pings once per interval (5 s by default).
      expect(writes.filter((chunk) => String(chunk).includes('"Ping"')).length).toBe(12);
    }),
  ),
);

it.effect("the reader pump delivers every batch whatever the scheduler's yield point", () =>
  Effect.gen(function* () {
    // Effect yields a running fiber after its operation budget. A yield between pull's "nothing buffered" check and
    // its waiter registration left a batch buffered and the reader waiting for good.
    for (let spin = 2000; spin <= 2100; spin += 1) {
      const consumer = yield* Effect.scoped(
        Effect.gen(function* () {
          let sent = 0;
          const pump = yield* makeReaderPump({
            pull: Effect.sync(() => [String(++sent)] as const),
            upgrade: () => Effect.void,
          });
          for (let index = 0; index < spin; index += 1) yield* Effect.sync(() => undefined);
          for (let index = 0; index < 10; index += 1) yield* pump.pull;
          return 10;
        }),
      ).pipe(Effect.forkChild);
      // Both sides only hand off to each other: a deadlock is a consumer still waiting after the scheduler ran dry.
      for (let turn = 0; turn < 200 && consumer.pollUnsafe() === undefined; turn += 1) yield* Effect.yieldNow;
      const exit = consumer.pollUnsafe();
      if (exit === undefined) yield* Fiber.interrupt(consumer);
      expect([spin, exit !== undefined && Exit.isSuccess(exit) ? exit.value : 0]).toEqual([spin, 10]);
    }
  }),
);
