import { expect, it } from "@effect/vitest";
import * as Effect from "effect/Effect";
import { EnvironmentId } from "@goat/contracts";
import { Goat2PenConnectionTarget } from "../connection/model.ts";
import { makeHostDouble } from "./testing/hostDouble.ts";
import { makeGoat2RpcSession } from "./session.ts";

it("treats malformed hello as transient", async () => {
  const target = new Goat2PenConnectionTarget({ environmentId: EnvironmentId.make("machine"), label: "Machine", connectionId: "pen", nodeId: "node", noisePub: "key", relays: [], phoneKeyRef: "ref" });
  const prepared = { environmentId: target.environmentId, label: target.label, target, httpBaseUrl: "http://pen.invalid", socketUrl: "ws://pen.invalid/ws", httpAuthorization: null };
  for (const hello of [{ type: "ping" }, { type: "phone_hello", environmentId: "machine", label: "Machine", phoneId: "abcdefghijklmnopqrstuvwxyz", hello: { protocolVersion: 2, minProtocolVersion: 3, capabilities: [], hostVersion: "test" } }]) {
    const error = await Effect.runPromise(Effect.scoped(Effect.gen(function* () {
      const session = yield* makeGoat2RpcSession(prepared, makeHostDouble({ hello }).socket);
      return yield* Effect.flip(session.ready);
    })));
    expect(error).toMatchObject({ _tag: "ConnectionTransientError", reason: "transport" });
  }
});

it("fails a probe after inbound silence", async () => {
  const target = new Goat2PenConnectionTarget({ environmentId: EnvironmentId.make("machine"), label: "Machine", connectionId: "pen", nodeId: "node", noisePub: "key", relays: [], phoneKeyRef: "ref" });
  const prepared = { environmentId: target.environmentId, label: target.label, target, httpBaseUrl: "http://pen.invalid", socketUrl: "ws://pen.invalid/ws", httpAuthorization: null };
  const host = makeHostDouble();
  const error = await Effect.runPromise(Effect.scoped(Effect.gen(function* () {
    const session = yield* makeGoat2RpcSession(prepared, host.socket, { silenceTimeoutMs: 40 });
    yield* session.probe;
    const closed = yield* Effect.flip(session.closed);
    expect(closed.message).toContain("host stopped responding");
    return yield* Effect.flip(session.probe);
  })));
  expect(error).toMatchObject({ _tag: "ConnectionTransientError", reason: "transport" });
  expect(host.socket.readyState).toBe(3);
});

it("accepts a GOAT 2 hello and exposes its environment", async () => {
  const target = new Goat2PenConnectionTarget({
    environmentId: EnvironmentId.make("machine"),
    label: "Machine",
    connectionId: "pen",
    nodeId: "node",
    noisePub: "key",
    relays: [],
    phoneKeyRef: "ref",
  });
  const host = makeHostDouble();
  const result = await Effect.runPromise(
    Effect.scoped(
      Effect.gen(function* () {
        const session = yield* makeGoat2RpcSession(
          {
            environmentId: target.environmentId,
            label: target.label,
            target,
            httpBaseUrl: "http://pen.invalid",
            socketUrl: "ws://pen.invalid/ws",
            httpAuthorization: null,
          },
          host.socket,
        );
        yield* session.ready;
        return yield* session.initialConfig;
      }),
    ),
  );
  expect(result.environment.environmentId).toBe("machine");
  expect(host.sent).toEqual([]);
});

it("rejects a mismatched environment", async () => {
  const target = new Goat2PenConnectionTarget({
    environmentId: EnvironmentId.make("different"),
    label: "Machine",
    connectionId: "pen",
    nodeId: "node",
    noisePub: "key",
    relays: [],
    phoneKeyRef: "ref",
  });
  const prepared = {
    environmentId: target.environmentId,
    label: target.label,
    target,
    httpBaseUrl: "http://pen.invalid",
    socketUrl: "ws://pen.invalid/ws",
    httpAuthorization: null,
  };
  const error = await Effect.runPromise(
    Effect.scoped(
      Effect.gen(function* () {
        const session = yield* makeGoat2RpcSession(prepared, makeHostDouble().socket);
        return yield* Effect.flip(session.ready);
      }),
    ),
  );
  expect(error).toMatchObject({ _tag: "ConnectionBlockedError", reason: "configuration" });
  expect(error.message).toContain("different GOAT install");
});

it("records the accepted phone identity without blocking readiness", async () => {
  const { Goat2MachineIdentity } = await import("./machineIdentity.ts");
  const calls: unknown[] = [];
  const target = new Goat2PenConnectionTarget({
    environmentId: EnvironmentId.make("machine"),
    label: "Machine",
    connectionId: "pen",
    nodeId: "node",
    noisePub: "key",
    relays: [],
    phoneKeyRef: "ref",
  });
  await Effect.runPromise(
    Effect.scoped(
      Effect.gen(function* () {
        const session = yield* makeGoat2RpcSession(
          {
            environmentId: target.environmentId,
            label: target.label,
            target,
            httpBaseUrl: "http://pen.invalid",
            socketUrl: "ws://pen.invalid/ws",
            httpAuthorization: null,
          },
          makeHostDouble().socket,
        ).pipe(
          Effect.provideService(Goat2MachineIdentity, {
            completeMachineIdentity: async (...args) => {
              calls.push(["complete", ...args]);
            },
            noteMachineSession: async (...args) => {
              calls.push(["note", ...args]);
            },
            isBusyError: () => false,
          }),
        );
        yield* session.ready;
        yield* Effect.yieldNow;
        yield* Effect.yieldNow;
      }),
    ),
  );
  expect(calls).toEqual([["note", "node", "ref", "abcdefghijklmnopqrstuvwxyz"]]);
});

it("fails unsupported unary and stream RPCs without sending frames", async () => {
  const { WS_METHODS } = await import("@goat/contracts");
  const Stream = await import("effect/Stream");
  const { isUnknownRequestTagError } = await import("../hubNodes.ts");
  const target = new Goat2PenConnectionTarget({
    environmentId: EnvironmentId.make("machine"),
    label: "Machine",
    connectionId: "pen",
    nodeId: "node",
    noisePub: "key",
    relays: [],
    phoneKeyRef: "ref",
  });
  const host = makeHostDouble();
  const errors = await Effect.runPromise(
    Effect.scoped(
      Effect.gen(function* () {
        const session = yield* makeGoat2RpcSession(
          {
            environmentId: target.environmentId,
            label: target.label,
            target,
            httpBaseUrl: "http://pen.invalid",
            socketUrl: "ws://pen.invalid/ws",
            httpAuthorization: null,
          },
          host.socket,
        );
        yield* session.ready;
        return [
          yield* Effect.flip(session.client[WS_METHODS.serverGetConfig]({})),
          yield* Effect.flip(
            Stream.runCollect(session.client[WS_METHODS.subscribeTerminalEvents]({} as never)),
          ),
        ] as const;
      }),
    ),
  );
  expect(errors[0].message).toContain("is not on GOAT 2 yet");
  expect(errors[1].message).toContain("is not on GOAT 2 yet");
  expect(isUnknownRequestTagError(errors[1], WS_METHODS.subscribeTerminalEvents)).toBe(true);
  expect(host.sent).toEqual([]);
});

it("reports a dropped host", async () => {
  const target = new Goat2PenConnectionTarget({
    environmentId: EnvironmentId.make("machine"),
    label: "Machine",
    connectionId: "pen",
    nodeId: "node",
    noisePub: "key",
    relays: [],
    phoneKeyRef: "ref",
  });
  const host = makeHostDouble();
  const error = await Effect.runPromise(
    Effect.scoped(
      Effect.gen(function* () {
        const session = yield* makeGoat2RpcSession(
          {
            environmentId: target.environmentId,
            label: target.label,
            target,
            httpBaseUrl: "http://pen.invalid",
            socketUrl: "ws://pen.invalid/ws",
            httpAuthorization: null,
          },
          host.socket,
        );
        yield* session.ready;
        host.drop();
        return yield* Effect.flip(session.closed);
      }),
    ),
  );
  expect(error).toMatchObject({ _tag: "ConnectionTransientError", reason: "transport" });
  expect(error.message).toContain("Machine");
});

it("waits for hello before becoming ready", async () => {
  const Fiber = await import("effect/Fiber");
  const host = makeHostDouble();
  await Promise.resolve(); // Discard the double's automatic greeting before the socket is opened.
  const target = new Goat2PenConnectionTarget({
    environmentId: EnvironmentId.make("machine"),
    label: "Machine",
    connectionId: "pen",
    nodeId: "node",
    noisePub: "key",
    relays: [],
    phoneKeyRef: "ref",
  });
  let ready = false;
  await Effect.runPromise(
    Effect.scoped(
      Effect.gen(function* () {
        const session = yield* makeGoat2RpcSession(
          {
            environmentId: target.environmentId,
            label: target.label,
            target,
            httpBaseUrl: "http://pen.invalid",
            socketUrl: "ws://pen.invalid/ws",
            httpAuthorization: null,
          },
          host.socket,
        );
        const fiber = yield* Effect.forkChild(
          session.ready.pipe(
            Effect.tap(() =>
              Effect.sync(() => {
                ready = true;
              }),
            ),
          ),
        );
        yield* Effect.yieldNow;
        expect(ready).toBe(false);
        host.push({
          type: "phone_hello",
          hello: {
            protocolVersion: 1,
            minProtocolVersion: 1,
            capabilities: [],
            hostVersion: "test",
          },
          environmentId: "machine",
          label: "Machine",
          phoneId: "abcdefghijklmnopqrstuvwxyz",
        });
        yield* Fiber.join(fiber);
        expect(ready).toBe(true);
      }),
    ),
  );
});

it("completes a missing identity and retries a busy store", async () => {
  const { Goat2MachineIdentity } = await import("./machineIdentity.ts");
  const calls: unknown[] = [];
  const target = {
    _tag: "Goat2PenConnectionTarget",
    environmentId: "" as typeof EnvironmentId.Type,
    label: "Machine",
    connectionId: "pen",
    nodeId: "node",
    noisePub: "key",
    relays: [],
    phoneKeyRef: "ref",
  } as Goat2PenConnectionTarget;
  let attempts = 0;
  await Effect.runPromise(
    Effect.scoped(
      Effect.gen(function* () {
        const session = yield* makeGoat2RpcSession(
          {
            environmentId: target.environmentId,
            label: target.label,
            target,
            httpBaseUrl: "http://pen.invalid",
            socketUrl: "ws://pen.invalid/ws",
            httpAuthorization: null,
          },
          makeHostDouble().socket,
        ).pipe(
          Effect.provideService(Goat2MachineIdentity, {
            completeMachineIdentity: async (...args) => {
              attempts++;
              if (attempts === 1) throw new Error("busy");
              calls.push(["complete", ...args]);
            },
            noteMachineSession: async (...args) => {
              calls.push(["note", ...args]);
            },
            isBusyError: (error) => error instanceof Error && error.message === "busy",
          }),
        );
        yield* session.ready;
        yield* Effect.sleep("1.2 seconds");
      }),
    ),
  );
  expect(attempts).toBe(2);
  expect(calls).toEqual([
    ["complete", "node", { environmentId: "machine", label: "Machine" }],
    ["note", "node", "ref", "abcdefghijklmnopqrstuvwxyz"],
  ]);
});

it("blocks unsupported phone protocol and fails a probe after disconnect", async () => {
  const target = new Goat2PenConnectionTarget({
    environmentId: EnvironmentId.make("machine"),
    label: "Machine",
    connectionId: "pen",
    nodeId: "node",
    noisePub: "key",
    relays: [],
    phoneKeyRef: "ref",
  });
  const prepared = {
    environmentId: target.environmentId,
    label: target.label,
    target,
    httpBaseUrl: "http://pen.invalid",
    socketUrl: "ws://pen.invalid/ws",
    httpAuthorization: null,
  };
  const unsupported = makeHostDouble({
    hello: {
      type: "phone_hello",
      hello: { protocolVersion: 2, minProtocolVersion: 2, capabilities: [], hostVersion: "test" },
      environmentId: "machine",
      label: "Machine",
      phoneId: "abcdefghijklmnopqrstuvwxyz",
    },
  });
  const error = await Effect.runPromise(
    Effect.scoped(
      Effect.gen(function* () {
        const session = yield* makeGoat2RpcSession(prepared, unsupported.socket);
        return yield* Effect.flip(session.ready);
      }),
    ),
  );
  expect(error).toMatchObject({ _tag: "ConnectionBlockedError", reason: "unsupported" });
  const host = makeHostDouble();
  const afterDrop = await Effect.runPromise(
    Effect.scoped(
      Effect.gen(function* () {
        const session = yield* makeGoat2RpcSession(prepared, host.socket);
        yield* session.probe;
        host.drop();
        return yield* Effect.flip(session.probe);
      }),
    ),
  );
  expect(afterDrop).toMatchObject({ _tag: "ConnectionTransientError", reason: "transport" });
});

it("does not record identity for a probe-only session", async () => {
  const { Goat2MachineIdentity } = await import("./machineIdentity.ts");
  let calls = 0;
  const target = new Goat2PenConnectionTarget({
    environmentId: EnvironmentId.make("machine"),
    label: "Machine",
    connectionId: "pen",
    nodeId: "node",
    noisePub: "key",
    relays: [],
    phoneKeyRef: "ref",
  });
  await Effect.runPromise(
    Effect.scoped(
      Effect.gen(function* () {
        const session = yield* makeGoat2RpcSession(
          {
            environmentId: target.environmentId,
            label: target.label,
            target,
            httpBaseUrl: "http://pen.invalid",
            socketUrl: "ws://pen.invalid/ws",
            httpAuthorization: null,
          },
          makeHostDouble().socket,
          { recordIdentity: false },
        ).pipe(
          Effect.provideService(Goat2MachineIdentity, {
            completeMachineIdentity: async () => {
              calls++;
            },
            noteMachineSession: async () => {
              calls++;
            },
            isBusyError: () => false,
          }),
        );
        yield* session.probe;
        yield* Effect.yieldNow;
      }),
    ),
  );
  expect(calls).toBe(0);
});
