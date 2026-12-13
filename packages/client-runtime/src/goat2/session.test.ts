import { expect, it } from "@effect/vitest";
import * as Effect from "effect/Effect";
import { CommandId, EnvironmentId, MessageId, ORCHESTRATION_V2_WS_METHODS, ProjectId, ProviderInstanceId, ThreadId } from "@goat2/contracts";
import { Goat2PenConnectionTarget } from "../connection/model.ts";
import { makeHostDouble } from "./testing/hostDouble.ts";
import { makeGoat2RpcSession } from "./session.ts";

it("carries the side-chat host id through the phone RPC session to the first message", async () => {
  const target = new Goat2PenConnectionTarget({ environmentId: EnvironmentId.make("machine"), label: "Machine", connectionId: "pen", nodeId: "node", noisePub: "key", relays: [], phoneKeyRef: "ref" });
  const prepared = { environmentId: target.environmentId, label: target.label, target, httpBaseUrl: "http://pen.invalid", socketUrl: "ws://pen.invalid/ws", httpAuthorization: null };
  const host = makeHostDouble({ command: (frame) => frame.type === "start_thread"
    ? { type: "command_result", ok: true, value: { threadId: "host-side" } }
    : { type: "command_result", ok: true } });
  const result = await Effect.runPromise(Effect.scoped(Effect.gen(function* () {
    const session = yield* makeGoat2RpcSession(prepared, host.socket, { recordIdentity: false });
    const created = yield* session.client[ORCHESTRATION_V2_WS_METHODS.dispatchCommand]({
      type: "thread.create", commandId: CommandId.make("create-side"), createdBy: "user", creationSource: "mobile",
      threadId: ThreadId.make("client-uuid"), sideChatOf: ThreadId.make("parent"), projectId: ProjectId.make("project"),
      title: "Side chat: Parent", modelSelection: { instanceId: ProviderInstanceId.make("codex"), model: "gpt-5" },
      runtimeMode: "full-access", interactionMode: "default", branch: null, worktreePath: null,
    });
    expect(created.threadId).toBe("host-side");
    yield* session.client[ORCHESTRATION_V2_WS_METHODS.dispatchCommand]({
      type: "message.dispatch", commandId: CommandId.make("send-side"), createdBy: "user", creationSource: "mobile",
      threadId: created.threadId!, messageId: MessageId.make("message"), text: "question", attachments: [],
      dispatchMode: { type: "start_immediately" },
    });
    return host.sent;
  })));
  expect(result).toEqual([
    expect.objectContaining({ type: "start_thread", sideChatOf: "parent" }),
    expect.objectContaining({ type: "send_input", threadId: "host-side", text: "question" }),
  ]);
});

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

// ResumeFreeze-L2: after a long sleep the wall clock is past the silence deadline while the watchdog's timer has not
// run (Android's JS timers run on a clock that stops in deep sleep). The probe failed at once but left the dead socket
// open, and the lease waited for a close that came only with that timer, up to 90 s later.
it("a probe past the silence deadline by the wall clock closes the wire at once, before the watchdog timer runs", async () => {
  const target = new Goat2PenConnectionTarget({ environmentId: EnvironmentId.make("machine"), label: "Machine", connectionId: "pen", nodeId: "node", noisePub: "key", relays: [], phoneKeyRef: "ref" });
  const prepared = { environmentId: target.environmentId, label: target.label, target, httpBaseUrl: "http://pen.invalid", socketUrl: "ws://pen.invalid/ws", httpAuthorization: null };
  const host = makeHostDouble();
  const realNow = Date.now;
  let wallClockSkewMs = 0;
  Date.now = () => realNow() + wallClockSkewMs;
  try {
    const closed = await Effect.runPromise(Effect.scoped(Effect.gen(function* () {
      // A silence timeout this test never waits for in real time: only the wall clock jumps past it.
      const session = yield* makeGoat2RpcSession(prepared, host.socket, { silenceTimeoutMs: 600_000 });
      yield* session.probe;
      wallClockSkewMs = 600_001;
      yield* Effect.flip(session.probe);
      return yield* Effect.flip(session.closed).pipe(Effect.timeout("1 second"));
    })));
    expect(closed.message).toContain("host stopped responding");
    expect(host.socket.readyState).toBe(3);
  } finally {
    Date.now = realNow;
  }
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

it("opens one host_status subscription per identified session", async () => {
  const target = new Goat2PenConnectionTarget({ environmentId: EnvironmentId.make("machine"), label: "Machine", connectionId: "pen", nodeId: "node", noisePub: "key", relays: [], phoneKeyRef: "ref" });
  const prepared = { environmentId: target.environmentId, label: target.label, target, httpBaseUrl: "http://pen.invalid", socketUrl: "ws://pen.invalid/ws", httpAuthorization: null };
  const host = makeHostDouble({ subscriptions: { subscribe_host_status: [{ type: "host_status" } as never] } });
  await Effect.runPromise(Effect.scoped(Effect.gen(function* () {
    const session = yield* makeGoat2RpcSession(prepared, host.socket);
    yield* session.ready;
    yield* Effect.yieldNow;
    yield* Effect.yieldNow;
  })));
  expect(host.sent.filter((frame) => frame.type === "subscribe_host_status")).toHaveLength(1);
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

it("hands the hello's push advertisement to the machine identity service", async () => {
  const { Goat2MachineIdentity } = await import("./machineIdentity.ts");
  const pushes: unknown[] = [];
  const target = new Goat2PenConnectionTarget({
    environmentId: EnvironmentId.make("machine"),
    label: "Machine",
    connectionId: "pen",
    nodeId: "node",
    noisePub: "key",
    relays: [],
    phoneKeyRef: "ref",
  });
  const hello = {
    type: "phone_hello",
    environmentId: "machine",
    label: "Machine",
    phoneId: "abcdefghijklmnopqrstuvwxyz",
    hello: { protocolVersion: 1, minProtocolVersion: 1, capabilities: [], hostVersion: "v" },
    push: { baseUrl: "https://push.example.test", accountId: "acct" },
  };
  for (const [frame, expected] of [
    [hello, { baseUrl: "https://push.example.test", accountId: "acct" }],
    [{ ...hello, push: undefined }, null],
  ] as const) {
    pushes.length = 0;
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
            makeHostDouble({ hello: frame }).socket,
          ).pipe(
            Effect.provideService(Goat2MachineIdentity, {
              completeMachineIdentity: async () => undefined,
              noteMachineSession: async () => undefined,
              notePushTarget: async (...args) => {
                pushes.push(args);
              },
              isBusyError: () => false,
            }),
          );
          yield* session.ready;
          yield* Effect.yieldNow;
          yield* Effect.yieldNow;
          yield* Effect.yieldNow;
        }),
      ),
    );
    expect(pushes).toEqual([["machine", "ref", expected]]);
  }
});

it("fails unsupported unary and stream RPCs without sending frames", async () => {
  const { WS_METHODS } = await import("@goat2/contracts");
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
          yield* Effect.flip(session.client[WS_METHODS.serverGetTraceDiagnostics]({})),
          yield* Effect.flip(
            Stream.runCollect(session.client[WS_METHODS.subscribeTerminalEvents]({} as never)),
          ),
        ] as const;
      }),
    ),
  );
  expect(errors[0].message).toContain("is not supported by this host");
  expect(errors[1].message).toContain("is not supported by this host");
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
        // discipline-allow: test-fixed-sleep lifted GOAT 1 test moved unchanged from packages/v1 (Stage 3 PR-4)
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
  for (const [version, detail] of [
    [0, "This host is too old. Update GOAT on the host."],
    [2, "This host requires a newer app. Update this app."],
  ] as const) {
    const unsupported = makeHostDouble({
      hello: {
        type: "phone_hello",
        hello: { protocolVersion: version, minProtocolVersion: version, capabilities: [], hostVersion: "test" },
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
    expect(error).toMatchObject({ _tag: "ConnectionBlockedError", reason: "unsupported", detail });
  }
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

it("wires live thread, command, fork, turn-item, and decision methods through session.client", async () => {
  const { CommandId, MessageId, ORCHESTRATION_V2_WS_METHODS, ThreadId, TurnItemId, WS_METHODS } =
    await import("@goat2/contracts");
  const { Fiber, Stream } = await import("effect");
  const { Goat2ResultUnknownError } = await import("./wire.ts");
  const at = "2026-11-01T00:00:00.000Z";
  const threadId = ThreadId.make("thr_live");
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

  const host = makeHostDouble({
    subscriptions: {
      subscribe_thread: [
        {
          type: "thread_event",
          threadId,
          line: {
            v: 1,
            seq: 1,
            at,
            type: "thread.created",
            kind: "human",
            title: "Live Thread",
            projectId: null,
            botId: null,
            parent: null,
            engine: {
              providerInstanceId: "codex",
              modelSelection: { instanceId: "codex", model: "gpt-5" },
              runtimeMode: "full-access",
              cwd: "/repo",
            },
            followUpMode: "steer",
          },
        },
        {
          type: "thread_caught_up",
          threadId,
          cursor: { epoch: "ep1", seq: 1 },
        },
      ],
      subscribe_inbox: [
        {
          type: "inbox",
          items: [
            {
              id: "decision:thr_live:req_1",
              source: "decision",
              kind: "decision",
              counted: true,
              dock: { threadId, requestId: "req_1" },
              from: { threadId, threadTitle: "Live Thread" },
              title: "Ship it?",
              context: "Ready to deploy",
              options: [{ id: "yes", label: "Yes", consequence: "Deploys now" }],
              recommended: "yes",
              expiresAt: null,
              status: "open",
              answer: null,
              answeredBy: null,
              createdAt: at,
              updatedAt: at,
              humanRequired: true,
              routedTo: "person",
            },
          ],
        },
      ],
    },
    command: (frame) => {
      if (frame.type === "fork_thread") {
        return { type: "command_result", ok: true, value: { threadId: "thr_fork_99" } };
      }
      if (frame.type === "get_turn_item") {
        return {
          type: "command_result",
          ok: true,
          value: {
            turnItem: {
              id: "item_1",
              threadId,
              runId: "run_1",
              providerThreadId: null,
              providerTurnId: null,
              nativeItemRef: null,
              parentItemId: null,
              ordinal: 0,
              status: "completed",
              title: "Command",
              startedAt: at,
              completedAt: at,
              updatedAt: at,
              type: "command_execution",
              input: "echo hi",
              output: "hi\n",
              exitCode: 0,
            },
          },
        };
      }
      return { type: "command_result", ok: true, value: { threadId, requestId: "req_1" } };
    },
  });

  const outcome = await Effect.runPromise(
    Effect.scoped(
      Effect.gen(function* () {
        const session = yield* makeGoat2RpcSession(prepared, host.socket, { recordIdentity: false });
        const config = yield* session.initialConfig;

        const threadFrames = Array.from(
          yield* Stream.runCollect(
            session.client[ORCHESTRATION_V2_WS_METHODS.subscribeThread]({ threadId }).pipe(
              Stream.take(2),
            ),
          ),
        );

        const dispatchRes = yield* session.client[ORCHESTRATION_V2_WS_METHODS.dispatchCommand]({
          type: "message.dispatch",
          commandId: CommandId.make("cmd_send_1"),
          threadId,
          messageId: MessageId.make("msg_1"),
          text: "hello goat2",
          attachments: [],
          dispatchMode: { type: "start_immediately" },
          createdBy: "user",
          creationSource: "mobile",
        });

        const forkRes = yield* session.client[ORCHESTRATION_V2_WS_METHODS.forkThread]({
          commandId: CommandId.make("cmd_fork_1"),
          sourceThreadId: threadId,
          targetThreadId: ThreadId.make("thr_client_ignored"),
          sourcePoint: { type: "latest_stable" },
          workspace: { type: "current" },
        });

        const turnItemRes = yield* session.client[ORCHESTRATION_V2_WS_METHODS.getTurnItem]({
          threadId,
          itemId: TurnItemId.make("item_1"),
        });

        const feedItems = Array.from(
          yield* Stream.runCollect(
            session.client[WS_METHODS.decisionSubscribe]({}).pipe(Stream.take(1)),
          ),
        );
        const listRes = yield* session.client[WS_METHODS.decisionList]({});
        const getRes = yield* session.client[WS_METHODS.decisionGet]({
          id: "decision:thr_live:req_1",
        });
        const answerRes = yield* session.client[WS_METHODS.decisionAnswer]({
          id: "decision:thr_live:req_1",
          optionId: "yes",
          reason: "Ship it",
        });

        return {
          config,
          threadFrames,
          dispatchRes,
          forkRes,
          turnItemRes,
          feedItems,
          listRes,
          getRes,
          answerRes,
        };
      }),
    ),
  );

  expect(outcome.config.environment.capabilities).toMatchObject({
    serverResolvedCommandContext: true,
    threadStop: true,
    threadForkWorkspace: true,
  });
  expect(outcome.threadFrames[0]).toMatchObject({
    kind: "snapshot",
    projection: { thread: { id: "thr_live", title: "Live Thread" } },
  });
  expect(outcome.threadFrames[1]).toEqual({ kind: "synchronized" });
  expect(outcome.dispatchRes.sequence).toBeGreaterThan(0);
  expect(outcome.forkRes.targetThreadId).toBe("thr_fork_99");
  expect(outcome.turnItemRes.item).toMatchObject({
    id: "item_1",
    type: "command_execution",
    output: "hi\n",
  });
  expect(outcome.feedItems[0]?.items).toHaveLength(1);
  expect(outcome.listRes.items[0]?.id).toBe("decision:thr_live:req_1");
  expect(outcome.getRes.from.environmentId).toBe("machine");
  expect(outcome.answerRes).toMatchObject({
    id: "decision:thr_live:req_1",
    status: "answered",
    answer: "yes",
  });

  // Fail-closed send_input over session.client: disconnect yields Goat2ResultUnknownError with 1 send.
  const dropHost = makeHostDouble({ command: () => undefined });
  const unknownOutcome = await Effect.runPromise(
    Effect.scoped(
      Effect.gen(function* () {
        const session = yield* makeGoat2RpcSession(prepared, dropHost.socket, {
          recordIdentity: false,
        });
        yield* session.ready;
        const fiber = yield* Effect.forkChild(
          Effect.flip(
            session.client[ORCHESTRATION_V2_WS_METHODS.dispatchCommand]({
              type: "message.dispatch",
              commandId: CommandId.make("cmd_drop_1"),
              threadId,
              messageId: MessageId.make("msg_drop_1"),
              text: "do not resend automatically",
              attachments: [],
              dispatchMode: { type: "start_immediately" },
              createdBy: "user",
              creationSource: "mobile",
            }),
          ),
        );
        yield* Effect.yieldNow;
        dropHost.drop(1006, "network lost");
        return yield* Fiber.join(fiber);
      }),
    ),
  );
  expect(unknownOutcome).toBeInstanceOf(Goat2ResultUnknownError);
  expect(dropHost.sent.filter((f) => f.type === "send_input")).toHaveLength(1);
});

it("routes startThreadTurn steer and queue modes directly to send_input without getThreadProjection", async () => {
  const { CommandId, MessageId, ThreadId } = await import("@goat2/contracts");
  const { Option, SubscriptionRef } = await import("effect");
  const SecureRandom = await import("effect/crypto/SecureRandom");
  const { AVAILABLE_CONNECTION_STATE } = await import("../connection/model.ts");
  type PreparedConnection = import("../connection/model.ts").PreparedConnection;
  const Supervisor = await import("../connection/supervisor.ts");
  const { startThreadTurn } = await import("../operations/commands.ts");

  const target = new Goat2PenConnectionTarget({
    environmentId: EnvironmentId.make("machine"),
    label: "Machine",
    connectionId: "pen",
    nodeId: "node",
    noisePub: "key",
    relays: [],
    phoneKeyRef: "ref",
  });
  const prepared: PreparedConnection = {
    environmentId: target.environmentId,
    label: target.label,
    target,
    httpBaseUrl: "http://pen.invalid",
    socketUrl: "ws://pen.invalid/ws",
    httpAuthorization: null,
  };
  const host = makeHostDouble({
    command: () => ({ type: "command_result", ok: true, value: { threadId: "thr_steer", inputId: "in_1" } }),
  });

  await Effect.runPromise(
    Effect.scoped(
      Effect.gen(function* () {
        const session = yield* makeGoat2RpcSession(prepared, host.socket, { recordIdentity: false });
        const supervisor = Supervisor.EnvironmentSupervisor.of({
          target,
          state: yield* SubscriptionRef.make(AVAILABLE_CONNECTION_STATE),
          session: yield* SubscriptionRef.make(Option.some(session)),
          prepared: yield* SubscriptionRef.make(Option.some(prepared)),
          connect: Effect.void,
          disconnect: Effect.void,
          retryNow: Effect.void,
        });
        yield* startThreadTurn({
          threadId: ThreadId.make("thr_steer"),
          commandId: CommandId.make("cmd_steer_1"),
          runtimeMode: "full-access",
          interactionMode: "default",
          message: {
            messageId: MessageId.make("msg_steer"),
            role: "user",
            text: "steer this run",
            attachments: [],
          },
          dispatchMode: "steer",
        }).pipe(Effect.provideService(Supervisor.EnvironmentSupervisor, supervisor));

        yield* startThreadTurn({
          threadId: ThreadId.make("thr_steer"),
          commandId: CommandId.make("cmd_queue_1"),
          runtimeMode: "full-access",
          interactionMode: "default",
          message: {
            messageId: MessageId.make("msg_queue"),
            role: "user",
            text: "queue next turn",
            attachments: [],
          },
          dispatchMode: "queue",
        }).pipe(Effect.provideService(Supervisor.EnvironmentSupervisor, supervisor));
      }),
    ).pipe(
      Effect.provideService(
        SecureRandom.SecureRandom,
        SecureRandom.make((size) => new Uint8Array(size)),
      ),
    ),
  );

  expect(host.sent.filter((f) => f.type === "send_input")).toEqual([
    expect.objectContaining({
      type: "send_input",
      threadId: "thr_steer",
      text: "steer this run",
      mode: "steer",
      clientRequestId: "cmd_steer_1",
    }),
    expect.objectContaining({
      type: "send_input",
      threadId: "thr_steer",
      text: "queue next turn",
      mode: "followup",
      clientRequestId: "cmd_queue_1",
    }),
  ]);
});

it("subscribes to subscribe_providers on connect to populate live initialConfig providers and safely ignores host refusal", async () => {
  const { GOAT2_OPEN_MACHINE_METHOD, GOAT2_SET_MACHINE_INTEREST_METHOD } = await import("./session.ts");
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
  const liveHost = makeHostDouble({
    subscriptions: {
      subscribe_providers: [
        {
          type: "providers",
          providers: [
            {
              instanceId: "claudeAgent",
              driver: "claudeAgent",
              displayName: "Claude",
              enabled: true,
              capabilities: {} as import("@goat2/contracts-rs").ProviderCapabilities,
              probe: {
                installed: true,
                version: "1.0.0",
                status: "ready",
                auth: { status: "authenticated" },
                checkedAt: "2026-11-01T00:00:00.000Z",
                models: [{ slug: "claude-sonnet-4-6", name: "Claude Sonnet 4.6", isCustom: false, capabilities: null }],
              },
            },
          ],
        },
      ],
    },
    command: (frame) => {
      if (frame.type === "open_machine" || frame.type === "set_machine_interest") {
        return { type: "command_result", ok: true };
      }
      return undefined;
    },
  });

  const liveOutcome = await Effect.runPromise(
    Effect.scoped(
      Effect.gen(function* () {
        const session = yield* makeGoat2RpcSession(prepared, liveHost.socket, {
          recordIdentity: false,
          subscribeProvidersOnConnect: true,
        });
        yield* session.ready;
        // discipline-allow: test-fixed-sleep lifted GOAT 1 test moved unchanged from packages/v1 (Stage 3 PR-4)
        yield* Effect.sleep("20 millis");
        const config = yield* session.initialConfig;
        const machine = { nodeId: "mac-studio", name: "Mac Studio" };
        const client = session.client as unknown as Record<
          string,
          (input: unknown) => Effect.Effect<unknown, unknown>
        >;
        const openRes = yield* client[GOAT2_OPEN_MACHINE_METHOD]!( { machine, clientRequestId: "open-1" });
        const focusRes = yield* client[GOAT2_SET_MACHINE_INTEREST_METHOD]!({
          machine,
          level: "focus",
          clientRequestId: "interest-1",
        });
        const visibleRes = yield* client[GOAT2_SET_MACHINE_INTEREST_METHOD]!({
          machine,
          level: "visible",
          clientRequestId: "interest-2",
        });
        const noneRes = yield* client[GOAT2_SET_MACHINE_INTEREST_METHOD]!({
          machine,
          level: "none",
          clientRequestId: "interest-3",
        });
        const summaryRes = yield* client[GOAT2_SET_MACHINE_INTEREST_METHOD]!({
          machine,
          level: "summary",
          clientRequestId: "interest-4",
        });
        return { config, openRes, focusRes, visibleRes, noneRes, summaryRes };
      }),
    ),
  );

  expect(liveOutcome.config.providers.map((p) => p.instanceId)).toEqual(["claudeAgent"]);
  expect(liveHost.sent.some((f) => f.type === "subscribe_providers")).toBe(true);
  expect(liveHost.sent).toEqual(
    expect.arrayContaining([
      expect.objectContaining({ type: "open_machine", machine: { nodeId: "mac-studio", name: "Mac Studio" }, clientRequestId: "open-1" }),
      expect.objectContaining({ type: "set_machine_interest", machine: { nodeId: "mac-studio", name: "Mac Studio" }, level: "focus", clientRequestId: "interest-1" }),
      expect.objectContaining({ type: "set_machine_interest", machine: { nodeId: "mac-studio", name: "Mac Studio" }, level: "visible", clientRequestId: "interest-2" }),
      expect.objectContaining({ type: "set_machine_interest", machine: { nodeId: "mac-studio", name: "Mac Studio" }, level: "summary", clientRequestId: "interest-3" }),
      expect.objectContaining({ type: "set_machine_interest", machine: { nodeId: "mac-studio", name: "Mac Studio" }, level: "summary", clientRequestId: "interest-4" }),
    ]),
  );
  expect(
    liveHost.sent.filter((f) => f.type === "set_machine_interest").every((f) => (f as { level: string }).level !== "none"),
  ).toBe(true);
  expect(
    liveHost.sent.some(
      (f) => f.type === "set_machine_interest" && f.level === "none",
    ),
  ).toBe(false);

  // Safely ignores host refusing subscribe_providers.
  const refusingHost = makeHostDouble({
    subscriptions: {
      subscribe_providers: [{ type: "error", code: "unsupported", message: "no providers" }],
    },
  });
  const fallbackConfig = await Effect.runPromise(
    Effect.scoped(
      Effect.gen(function* () {
        const session = yield* makeGoat2RpcSession(prepared, refusingHost.socket, {
          recordIdentity: false,
          subscribeProvidersOnConnect: true,
        });
        yield* session.ready;
        // discipline-allow: test-fixed-sleep lifted GOAT 1 test moved unchanged from packages/v1 (Stage 3 PR-4)
        yield* Effect.sleep("20 millis");
        return yield* session.initialConfig;
      }),
    ),
  );
  expect(fallbackConfig.providers).toEqual([]);
});

it("deduplicates subscribe_providers to a single stream across initialConfig and multiple subscribeServerConfig consumers", async () => {
  const { Fiber, Stream } = await import("effect");
  let providerSubId = "";
  const makeEntry = (version: string) => ({
    instanceId: "claudeAgent",
    driver: "claudeAgent",
    displayName: "Claude",
    enabled: true,
    capabilities: {} as import("@goat2/contracts-rs").ProviderCapabilities,
    probe: {
      installed: true,
      version,
      status: "ready" as const,
      auth: { status: "authenticated" as const },
      checkedAt: "2026-11-01T00:00:00.000Z",
      models: [{ slug: "claude-sonnet-4-6", name: "Claude Sonnet 4.6", isCustom: false, capabilities: null }],
    },
  });
  const host = makeHostDouble({
    onSend(frame, { push }) {
      if (frame.type === "subscribe_providers") {
        providerSubId = frame.subId;
        push({ type: "providers", subId: frame.subId, providers: [makeEntry("1.0.0")] });
      }
    },
  });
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

  const result = await Effect.runPromise(
    Effect.scoped(
      Effect.gen(function* () {
        const session = yield* makeGoat2RpcSession(prepared, host.socket, {
          recordIdentity: false,
          subscribeProvidersOnConnect: true,
        });
        yield* session.ready;
        // discipline-allow: test-fixed-sleep lifted GOAT 1 test moved unchanged from packages/v1 (Stage 3 PR-4)
        yield* Effect.sleep("20 millis");
        const initial = yield* session.initialConfig;
        const sub1 = yield* Effect.forkChild(
          Stream.runCollect(session.subscribeServerConfig().pipe(Stream.take(2))),
        );
        const sub2 = yield* Effect.forkChild(
          Stream.runCollect(session.subscribeServerConfig().pipe(Stream.take(2))),
        );
        // discipline-allow: test-fixed-sleep lifted GOAT 1 test moved unchanged from packages/v1 (Stage 3 PR-4)
        yield* Effect.sleep("20 millis");
        host.push({ type: "providers", subId: providerSubId, providers: [makeEntry("2.0.0")] });
        const [events1, events2] = yield* Effect.all([Fiber.join(sub1), Fiber.join(sub2)]);
        return { initial, events1: Array.from(events1), events2: Array.from(events2) };
      }),
    ),
  );

  expect(host.sent.filter((f) => f.type === "subscribe_providers")).toHaveLength(1);
  expect(result.initial.providers[0]?.version).toBe("1.0.0");
  expect(result.events1.map((e) => e.type)).toEqual(["snapshot", "providerStatuses"]);
  expect(result.events2.map((e) => e.type)).toEqual(["snapshot", "providerStatuses"]);
  expect(
    result.events1[1]?.type === "providerStatuses" ? result.events1[1].payload.providers[0]?.version : null,
  ).toBe("2.0.0");
  expect(
    result.events2[1]?.type === "providerStatuses" ? result.events2[1].payload.providers[0]?.version : null,
  ).toBe("2.0.0");
});

it("streams computer_use_state pushes and routes stop/resume computer-use RPCs", async () => {
  const { Fiber, Stream } = await import("effect");
  const { WS_METHODS } = await import("@goat2/contracts");
  const { GOAT2_COMPUTER_USE_STATES_METHOD } = await import("./session.ts");
  const host = makeHostDouble({
    command(frame) {
      if (frame.type === "stop_computer_use") {
        return {
          type: "command_result",
          ok: true,
          value: {
            computerUseState: {
              emergencyStopped: true,
              reason: frame.reason ?? "phone_stop",
              stoppedAt: 1733132500000,
            },
          },
        };
      }
      if (frame.type === "resume_computer_use") {
        return {
          type: "command_result",
          ok: true,
          value: {
            computerUseState: {
              emergencyStopped: false,
            },
          },
        };
      }
      return { type: "command_result", ok: true };
    },
  });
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

  const outcome = await Effect.runPromise(
    Effect.scoped(
      Effect.gen(function* () {
        const session = yield* makeGoat2RpcSession(prepared, host.socket, {
          recordIdentity: false,
          subscribeProvidersOnConnect: false,
        });
        yield* session.ready;
        host.push({ type: "computer_use_state", emergencyStopped: false });

        const changesFiber = yield* Effect.forkChild(
          Stream.runCollect(
            session.client[WS_METHODS.computerUseStatusChanges]({}).pipe(Stream.take(3)),
          ),
        );
        const statesFiber = yield* Effect.forkChild(
          Stream.runCollect(
            (
              session.client as unknown as Record<
                string,
                (input: unknown) => import("effect/Stream").Stream<unknown, unknown>
              >
            )[GOAT2_COMPUTER_USE_STATES_METHOD]!({}).pipe(Stream.take(3)),
          ),
        );
        yield* Effect.yieldNow;

        const stopRes = yield* session.client[WS_METHODS.computerUseStopAll]({});
        host.push({
          type: "computer_use_state",
          emergencyStopped: true,
          reason: "phone_stop",
          stoppedAt: 1733132500000,
        });
        const resumeRes = yield* session.client[WS_METHODS.computerUseResume]({});
        host.push({ type: "computer_use_state", emergencyStopped: false });

        const [changes, states] = yield* Effect.all([
          Fiber.join(changesFiber),
          Fiber.join(statesFiber),
        ]);
        return {
          stopRes,
          resumeRes,
          changes: Array.from(changes),
          states: Array.from(states),
        };
      }),
    ),
  );

  expect(outcome.stopRes).toEqual({ stopped: 1 });
  expect(outcome.resumeRes).toEqual({});
  expect(outcome.changes).toEqual([{ revision: 1 }, { revision: 2 }, { revision: 3 }]);
  expect(outcome.states).toEqual([
    { type: "computer_use_state", emergencyStopped: false },
    {
      type: "computer_use_state",
      emergencyStopped: true,
      reason: "phone_stop",
      stoppedAt: 1733132500000,
    },
    { type: "computer_use_state", emergencyStopped: false },
  ]);
  expect(host.sent.map((f) => f.type).filter((type) => type !== "subscribe_host_status" && type !== "unsubscribe")).toEqual(["stop_computer_use", "resume_computer_use"]);
});

it("advertises threadSnapshotPagination + threadResumeCompletionMarker on initialConfig and exposes awaitingReply", async () => {
  const Fiber = await import("effect/Fiber");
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
  const host = makeHostDouble({
    command: () => undefined,
  });
  const result = await Effect.runPromise(
    Effect.scoped(
      Effect.gen(function* () {
        const session = yield* makeGoat2RpcSession(prepared, host.socket, {
          recordIdentity: false,
          subscribeProvidersOnConnect: false,
        });
        yield* session.ready;
        const config = yield* session.initialConfig;
        const idle = yield* session.awaitingReply!;
        const pendingFiber = yield* Effect.forkChild(
          (session.client as unknown as Record<string, (i: unknown) => Effect.Effect<unknown>>)[
            "goat2.openMachine"
          ]!({ machine: { nodeId: "node-1" } }),
        );
        yield* Effect.yieldNow;
        const duringPending = yield* session.awaitingReply!;
        const req = host.sent.find((f) => f.type === "open_machine");
        if (!req || !("reqId" in req)) throw new Error("missing open_machine request");
        host.push({ type: "command_result", reqId: req.reqId, ok: true });
        yield* Fiber.join(pendingFiber);
        const afterReply = yield* session.awaitingReply!;
        return { config, idle, duringPending, afterReply };
      }),
    ),
  );
  expect(result.config.threadSnapshotPagination).toBe(true);
  expect(result.config.threadResumeCompletionMarker).toBe(true);
  expect(result.idle).toBe(false);
  expect(result.duringPending).toBe(true);
  expect(result.afterReply).toBe(false);
});

it("offers bot memory isolation only on a host that serves memory (phone_hello host_memory)", async () => {
  const { GOAT2_PHONE_CAPABILITY_HOST_MEMORY } = await import("./session.ts");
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
  const isolationFor = (capabilities: ReadonlyArray<string>) => {
    const host = makeHostDouble({
      hello: {
        type: "phone_hello",
        hello: { protocolVersion: 1, minProtocolVersion: 1, capabilities: [...capabilities], hostVersion: "test" },
        environmentId: "machine",
        label: "Machine",
        phoneId: "abcdefghijklmnopqrstuvwxyz",
      },
      command: () => undefined,
    });
    return Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const session = yield* makeGoat2RpcSession(prepared, host.socket, {
            recordIdentity: false,
            subscribeProvidersOnConnect: false,
          });
          const config = yield* session.initialConfig;
          return config.environment.capabilities.goatBotMemoryIsolation;
        }),
      ),
    );
  };
  expect(await isolationFor([])).toBeUndefined();
  expect(await isolationFor([GOAT2_PHONE_CAPABILITY_HOST_MEMORY])).toBe(true);
});

it("gates mobile computer-use subscription and host memory RPCs on phone_hello capabilities and replays cached state", async () => {
  const { Fiber, Stream } = await import("effect");
  const {
    GOAT2_MEMORY_LIST_FILES_METHOD,
    GOAT2_MEMORY_READ_FILE_METHOD,
    GOAT2_MEMORY_SEARCH_METHOD,
    GOAT2_MEMORY_STATUS_METHOD,
    GOAT2_PHONE_CAPABILITIES_METHOD,
    GOAT2_PHONE_CAPABILITY_COMPUTER_USE_STOP,
    GOAT2_PHONE_CAPABILITY_HOST_MEMORY,
    GOAT2_STOP_COMPUTER_USE_METHOD,
    GOAT2_SUBSCRIBE_COMPUTER_USE_STATE_METHOD,
  } = await import("./session.ts");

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

  // Host advertising capabilities: [] — zero memory or mobile CUA subscription frames sent.
  const restrictedHost = makeHostDouble({
    hello: {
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
    },
  });

  const restricted = await Effect.runPromise(
    Effect.scoped(
      Effect.gen(function* () {
        const session = yield* makeGoat2RpcSession(prepared, restrictedHost.socket, {
          recordIdentity: false,
          subscribeProvidersOnConnect: false,
        });
        const client = session.client as unknown as Record<
          string,
          (input?: unknown) => Effect.Effect<unknown, unknown>
        >;
        const streamClient = session.client as unknown as Record<
          string,
          () => import("effect/Stream").Stream<unknown, unknown>
        >;
        const capabilities = yield* client[GOAT2_PHONE_CAPABILITIES_METHOD]!();
        const cuaEvents = yield* Stream.runCollect(
          streamClient[GOAT2_SUBSCRIBE_COMPUTER_USE_STATE_METHOD]!(),
        );
        const memStatus = yield* client[GOAT2_MEMORY_STATUS_METHOD]!({});
        const memListErr = yield* Effect.flip(client[GOAT2_MEMORY_LIST_FILES_METHOD]!({}));
        const memReadErr = yield* Effect.flip(
          client[GOAT2_MEMORY_READ_FILE_METHOD]!({ path: "MEMORY.md" }),
        );
        const memSearch = yield* client[GOAT2_MEMORY_SEARCH_METHOD]!({ query: "test" });
        return {
          capabilities,
          cuaEvents: Array.from(cuaEvents),
          memStatus,
          memListErr,
          memReadErr,
          memSearch,
        };
      }),
    ),
  );

  expect(restricted.capabilities).toEqual([]);
  expect(restricted.cuaEvents).toEqual([]);
  expect(restricted.memStatus).toBeNull();
  expect(restricted.memListErr).toMatchObject({ reason: "not_authorized" });
  expect(restricted.memReadErr).toMatchObject({ reason: "not_authorized" });
  expect(restricted.memSearch).toBeNull();
  expect(restrictedHost.sent).toEqual([]);

  // Host advertising computer_use_stop + host_memory — early cached state replays and frames flow.
  const enabledHost = makeHostDouble({
    hello: {
      type: "phone_hello",
      hello: {
        protocolVersion: 1,
        minProtocolVersion: 1,
        capabilities: [
          GOAT2_PHONE_CAPABILITY_COMPUTER_USE_STOP,
          GOAT2_PHONE_CAPABILITY_HOST_MEMORY,
        ],
        hostVersion: "test",
      },
      environmentId: "machine",
      label: "Machine",
      phoneId: "abcdefghijklmnopqrstuvwxyz",
    },
    command: (frame) => {
      if (frame.type === "stop_computer_use") {
        return { type: "command_result", ok: true };
      }
      if (frame.type === "memory_list_files") {
        return {
          type: "command_result",
          ok: true,
          value: {
            memoryFiles: [
              {
                path: "MEMORY.md",
                kind: "l1",
                bytes: 42,
                revision: "r1",
                updatedAt: "2026-12-01T00:00:00.000Z",
                synced: true,
                virtualMerged: false,
                hasConflict: false,
              },
            ],
          },
        };
      }
      return undefined;
    },
  });

  const enabled = await Effect.runPromise(
    Effect.scoped(
      Effect.gen(function* () {
        const session = yield* makeGoat2RpcSession(prepared, enabledHost.socket, {
          recordIdentity: false,
          subscribeProvidersOnConnect: false,
        });
        yield* session.ready;
        // Early computer_use_state pushed before mobile subscribes must still be replayed!
        enabledHost.push({ type: "computer_use_state", emergencyStopped: false });

        const client = session.client as unknown as Record<
          string,
          (input?: unknown) => Effect.Effect<unknown, unknown>
        >;
        const streamClient = session.client as unknown as Record<
          string,
          () => import("effect/Stream").Stream<unknown, unknown>
        >;
        const capabilities = yield* client[GOAT2_PHONE_CAPABILITIES_METHOD]!();
        const cuaFiber = yield* Effect.forkChild(
          Stream.runCollect(
            streamClient[GOAT2_SUBSCRIBE_COMPUTER_USE_STATE_METHOD]!().pipe(Stream.take(2)),
          ),
        );
        yield* Effect.yieldNow;
        yield* client[GOAT2_STOP_COMPUTER_USE_METHOD]!({ reason: "  Mobile stop  " });
        enabledHost.push({
          type: "computer_use_state",
          emergencyStopped: true,
          reason: "Mobile stop",
        });
        const cuaStates = Array.from(yield* Fiber.join(cuaFiber));
        const files = yield* client[GOAT2_MEMORY_LIST_FILES_METHOD]!({ includeConflicts: true });
        return { capabilities, cuaStates, files };
      }),
    ),
  );

  expect(enabled.capabilities).toEqual([
    GOAT2_PHONE_CAPABILITY_COMPUTER_USE_STOP,
    GOAT2_PHONE_CAPABILITY_HOST_MEMORY,
  ]);
  expect(enabled.cuaStates).toEqual([
    { type: "computer_use_state", emergencyStopped: false },
    { type: "computer_use_state", emergencyStopped: true, reason: "Mobile stop" },
  ]);
  expect(enabled.files).toHaveLength(1);
  expect(enabledHost.sent).toContainEqual(
    expect.objectContaining({ type: "stop_computer_use", reason: "Mobile stop" }),
  );
  expect(enabledHost.sent.some((f) => f.type === "memory_list_files")).toBe(true);
});

it("probes with a round trip: the host's answer passes, a silently dead socket never does", async () => {
  const target = new Goat2PenConnectionTarget({ environmentId: EnvironmentId.make("machine"), label: "Machine", connectionId: "pen", nodeId: "node", noisePub: "key", relays: [], phoneKeyRef: "ref" });
  const prepared = { environmentId: target.environmentId, label: target.label, target, httpBaseUrl: "http://pen.invalid", socketUrl: "ws://pen.invalid/ws", httpAuthorization: null };
  // A host with a status feed answers host_status; the probe unsubscribes after it.
  const live = makeHostDouble({ subscriptions: { subscribe_host_status: [{ type: "host_status", remoteMarkRead: true } as never] } });
  await Effect.runPromise(Effect.scoped(Effect.gen(function* () {
    const session = yield* makeGoat2RpcSession(prepared, live.socket, { recordIdentity: false });
    yield* session.probe;
  })));
  const probeSub = live.sent.find((frame) => frame.type === "subscribe_host_status");
  expect(probeSub).toBeDefined();
  expect(live.sent).toContainEqual({ type: "unsubscribe", subId: (probeSub as { subId: string }).subId });

  // The OS killed the socket in background: it still reports open, but nothing reaches the host.
  const host = makeHostDouble();
  let dead = false;
  const socket = {
    get readyState() { return host.socket.readyState; },
    addEventListener: host.socket.addEventListener.bind(host.socket),
    removeEventListener: host.socket.removeEventListener.bind(host.socket),
    close: host.socket.close.bind(host.socket),
    send: (data: string | Uint8Array) => { if (!dead) host.socket.send(data as never); },
  } as typeof host.socket;
  const outcome = await Effect.runPromise(Effect.scoped(Effect.gen(function* () {
    const session = yield* makeGoat2RpcSession(prepared, socket, { recordIdentity: false });
    yield* session.probe;
    dead = true;
    return yield* session.probe.pipe(Effect.timeoutOption("200 millis"));
  })));
  expect(outcome._tag).toBe("None");
});

it("closes the wire when a probe cannot be sent on a socket that still reports open", async () => {
  const target = new Goat2PenConnectionTarget({ environmentId: EnvironmentId.make("machine"), label: "Machine", connectionId: "pen", nodeId: "node", noisePub: "key", relays: [], phoneKeyRef: "ref" });
  const prepared = { environmentId: target.environmentId, label: target.label, target, httpBaseUrl: "http://pen.invalid", socketUrl: "ws://pen.invalid/ws", httpAuthorization: null };
  const host = makeHostDouble();
  let broken = false;
  const socket = {
    get readyState() { return host.socket.readyState; },
    addEventListener: host.socket.addEventListener.bind(host.socket),
    removeEventListener: host.socket.removeEventListener.bind(host.socket),
    close: host.socket.close.bind(host.socket),
    send: (data: string | Uint8Array) => {
      if (broken) throw new Error("send failed");
      host.socket.send(data as never);
    },
  } as typeof host.socket;
  const closed = await Effect.runPromise(Effect.scoped(Effect.gen(function* () {
    const session = yield* makeGoat2RpcSession(prepared, socket, { recordIdentity: false });
    yield* session.probe;
    broken = true;
    yield* Effect.flip(session.probe);
    // Without this the dead socket would stay until the 90 s silence watchdog.
    return yield* Effect.flip(session.closed).pipe(Effect.timeoutOption("100 millis"));
  })));
  expect(closed._tag).toBe("Some");
  expect(host.socket.readyState).toBe(3);
});

it("registers artifact commands and returns the host's values", async () => {
  const { goat2Methods } = await import("./session.ts");
  const { makeGoat2Wire } = await import("./wire.ts");
  const values = {
    artifact_list: { artifactList: { artifacts: [], nextCursor: null } },
    artifact_get: { artifactDetail: { artifact: { title: "A" }, versions: [] } },
    artifact_read_text: { artifactText: { text: "one" } },
    artifact_set_pinned: { artifactDetail: { artifact: { title: "A" }, versions: [{ pinned: true }] } },
    artifact_delete: { artifactDeleted: { artifact: { title: "A" }, replayed: false } },
    artifact_rename: { artifactDetail: { artifact: { title: "B" }, versions: [] } },
    artifact_restore: { artifactWrite: { artifact: { title: "A" }, version: 2 } },
    artifact_update: { artifactWrite: { artifact: { title: "A" }, version: 3 } },
    artifact_set_starred: { artifactDetail: { artifact: { title: "A", starred: true }, versions: [] } },
  };
  const host = makeHostDouble({ command: (frame) => ({ type: "command_result", ok: true, value: values[frame.type as keyof typeof values] as never }) });
  const calls = [
    ["goat2.artifactList", {}],
    ["goat2.artifactGet", { artifactId: "a" }],
    ["goat2.artifactReadText", { artifactId: "a", version: 1 }],
    ["goat2.artifactSetPinned", { artifactId: "a", version: 1, pinned: true }],
    ["goat2.artifactDelete", { artifactId: "a", expectedVersion: 1 }],
    ["goat2.artifactRename", { artifactId: "a", title: "B" }],
    ["goat2.artifactRestore", { artifactId: "a", version: 1, expectedVersion: 2 }],
    ["goat2.artifactUpdate", { artifactId: "a", expectedVersion: 2, text: "new" }],
    ["goat2.artifactSetStarred", { artifactId: "a", starred: true }],
  ] as const;
  const result = await Effect.runPromise(Effect.scoped(Effect.gen(function* () {
    const wire = yield* makeGoat2Wire(host.socket);
    return yield* Effect.all(calls.map(([name, input]) => goat2Methods[name]!(wire, input) as Effect.Effect<unknown, unknown>));
  })));
  expect(result).toEqual(Object.values(values).map((value) => Object.values(value)[0]));
  expect(host.sent.map((frame) => frame.type)).toEqual(Object.keys(values));
  for (let i = 0; i < calls.length; i++) expect(host.sent[i]).toMatchObject(calls[i]![1]);
});

it("rejects missing payloads for every artifact mutation", async () => {
  const { goat2Methods } = await import("./session.ts");
  const { makeGoat2Wire } = await import("./wire.ts");
  const host = makeHostDouble({ command: () => ({ type: "command_result", ok: true, value: {} }) });
  const cases = [
    ["goat2.artifactDelete", "artifactDeleted"],
    ["goat2.artifactRename", "artifactDetail"],
    ["goat2.artifactRestore", "artifactWrite"],
    ["goat2.artifactUpdate", "artifactWrite"],
    ["goat2.artifactSetStarred", "artifactDetail"],
  ] as const;
  const errors = await Effect.runPromise(Effect.scoped(Effect.gen(function* () {
    const wire = yield* makeGoat2Wire(host.socket);
    return yield* Effect.all(cases.map(([name]) => Effect.flip(goat2Methods[name]!(wire, { artifactId: "a" }) as Effect.Effect<unknown, unknown>)));
  })));
  expect(errors.map((error) => (error as Error).message)).toEqual(cases.map(([, key]) => `Host did not return ${key}`));
});

it("preserves artifact refusals and rejects missing result payloads", async () => {
  const { goat2Methods } = await import("./session.ts");
  const { makeGoat2Wire } = await import("./wire.ts");
  const host = makeHostDouble({ command: (frame) => frame.type === "artifact_set_pinned"
    ? { type: "command_result", ok: false, error: { code: "resource_exhausted", reason: "pinned_version_limit_exceeded", message: "Pin limit reached", retryable: false } }
    : { type: "command_result", ok: true, value: {} } });
  const errors = await Effect.runPromise(Effect.scoped(Effect.gen(function* () {
    const wire = yield* makeGoat2Wire(host.socket);
    return yield* Effect.all([
      Effect.flip(goat2Methods["goat2.artifactSetPinned"]!(wire, { artifactId: "a", version: 1, pinned: true }) as Effect.Effect<unknown, unknown>),
      Effect.flip(goat2Methods["goat2.artifactGet"]!(wire, { artifactId: "a" }) as Effect.Effect<unknown, unknown>),
    ]);
  })));
  expect(errors[0]).toMatchObject({ reason: "pinned_version_limit_exceeded", message: "Pin limit reached" });
  expect(errors[1]).toMatchObject({ message: "Host did not return artifactDetail" });
});
