// @effect-diagnostics nodeBuiltinImport:off -- node:sqlite seeds the Antigravity native step database fixture.
import * as NodeSqlite from "node:sqlite";

import * as NodeServices from "@goat/shared/testing/nodeServicesWithCrypto";
import { assert, describe, it } from "@effect/vitest";
import {
  EnvironmentId,
  MessageId,
  ProviderInstanceId,
  ProviderSessionId,
  RunId,
  ThreadId,
} from "@goat/contracts";
import { resolveSelfInvocation } from "@goat/shared/nodeRuntime";
import * as SecureRandom from "effect/crypto/SecureRandom";
import * as Cause from "effect/Cause";
import * as DateTime from "effect/DateTime";
import * as Deferred from "effect/Deferred";
import * as Effect from "effect/Effect";
import * as Exit from "effect/Exit";
import * as Fiber from "effect/Fiber";
import * as FileSystem from "effect/FileSystem";
import * as Layer from "effect/Layer";
import * as Option from "effect/Option";
import * as Path from "effect/Path";
import * as Schema from "effect/Schema";
import * as Stream from "effect/Stream";
import { ChildProcessSpawner } from "effect/process";
import * as TestClock from "effect/testing/TestClock";
import * as IdAllocator from "@goat/provider-core/server/IdAllocator";
import * as McpProviderSessions from "@goat/provider-core/server/McpProviderSessions";
import * as ProviderAdapter from "@goat/provider-core/server/ProviderAdapter";
import * as TestProviderHost from "@goat/provider-testing/TestProviderHost";
import type * as AcpSessionRuntime from "@goat/provider-acp/server/AcpSessionRuntime";

import { makeAntigravityAcpRuntime } from "../../provider/acp/AntigravityAcpSupport.ts";
import { normalizeAntigravitySessionUpdate } from "../../provider/acp/AntigravityProtocol.ts";
import { makeTurnInput } from "./AcpAdapterV2.testkit.ts";
import { makeAntigravityAdapterV2 } from "./AntigravityAdapterV2.ts";

const layerSession = Layer.mergeAll(
  NodeServices.layer,
  IdAllocator.layer,
  McpProviderSessions.layer,
  TestProviderHost.layer().pipe(Layer.provide(NodeServices.layer)),
);

const isProviderAdapterProtocolError = Schema.is(ProviderAdapter.ProviderAdapterProtocolError);
const isProviderAdapterTurnStartError = Schema.is(ProviderAdapter.ProviderAdapterTurnStartError);

const encodeProtoField = (field: number, value: Uint8Array) => {
  const tag = (field << 3) | 2;
  const varint = (n: number) => {
    const out: number[] = [];
    let v = n;
    while (v >= 0x80) {
      out.push((v & 0x7f) | 0x80);
      v >>>= 7;
    }
    out.push(v);
    return Buffer.from(out);
  };
  return Buffer.concat([varint(tag), varint(value.length), value]);
};

const encodePlannerPayload = (reply: string, toolCalls: ReadonlyArray<string> = []) =>
  encodeProtoField(
    20,
    Buffer.concat([
      encodeProtoField(1, Buffer.from(reply)),
      ...toolCalls.map((name, i) =>
        encodeProtoField(
          7,
          Buffer.concat([
            encodeProtoField(1, Buffer.from(`call_${i}`)),
            encodeProtoField(2, Buffer.from(name)),
          ]),
        ),
      ),
    ]),
  );

const appendFormattedStep = (dbPath: string, type: number, status: number, payload: Uint8Array) => {
  const database = new NodeSqlite.DatabaseSync(dbPath);
  try {
    database.exec(
      "CREATE TABLE IF NOT EXISTS steps (idx INTEGER PRIMARY KEY, step_type INTEGER, status INTEGER, step_format INTEGER, step_payload BLOB)",
    );
    database
      .prepare(
        "INSERT INTO steps (step_type, status, step_format, step_payload) VALUES (?, ?, 0, ?)",
      )
      .run(type, status, payload);
  } finally {
    database.close();
  }
};

const writeAntigravityV1HeldPromptFixture = Effect.fn("writeAntigravityV1HeldPromptFixture")(
  function* (directory: string) {
    const fs = yield* FileSystem.FileSystem;
    const path = yield* Path.Path;
    const fixturePath = path.join(directory, "antigravity-v1-held-prompt.mjs");
    // Mirrors real agy 1.5.21 ACP v1 wire framing (protocolVersion: 2 + v1 agentInfo/agentCapabilities).
    yield* fs.writeFileString(
      fixturePath,
      [
        'import * as readline from "node:readline";',
        'import * as sqlite from "node:sqlite";',
        "const write = (frame) => process.stdout.write(`${JSON.stringify(frame)}\\n`);",
        'const update = (sessionId, payload) => write({ jsonrpc: "2.0", method: "session/update", params: { sessionId, update: payload } });',
        "let promptCount = 0;",
        "let heldPromptId;",
        "let currentMode = 'default';",
        "const configOptions = () => [",
        '  { id: "model", name: "Model", category: "model", type: "select", currentValue: "gemini-test-low", options: [{ value: "gemini-test-low", name: "Gemini Test Low" }] },',
        '  { id: "mode", name: "Mode", category: "mode", type: "select", currentValue: currentMode, options: [{ value: "default", name: "Default" }, { value: "yolo", name: "YOLO" }] },',
        "];",
        "for await (const line of readline.createInterface({ input: process.stdin })) {",
        "  if (!line.trim()) continue;",
        "  const req = JSON.parse(line);",
        "  if (req.id === undefined) continue;",
        '  if (req.method === "initialize") {',
        "    write({",
        '      jsonrpc: "2.0",',
        "      id: req.id,",
        "      result: {",
        "        protocolVersion: 2,",
        '        agentInfo: { name: "antigravity-acp", version: "1.5.21" },',
        "        agentCapabilities: { _meta: { antigravity: { tier: true, systemPrompt: { append: true } } } },",
        "        authMethods: [],",
        "      },",
        "    });",
        "    continue;",
        "  }",
        '  if (req.method === "session/new") {',
        "    write({",
        '      jsonrpc: "2.0",',
        "      id: req.id,",
        '      result: { sessionId: "mock-session-1", configOptions: configOptions() },',
        "    });",
        "    continue;",
        "  }",
        '  if (req.method === "session/set_config_option") {',
        '    if (req.params?.configId === "mode" && typeof req.params?.value === "string") currentMode = req.params.value;',
        '    write({ jsonrpc: "2.0", id: req.id, result: { configOptions: configOptions() } });',
        "    continue;",
        "  }",
        '  if (req.method === "authenticate" || req.method === "session/set_mode") {',
        '    write({ jsonrpc: "2.0", id: req.id, result: {} });',
        "    continue;",
        "  }",
        '  if (req.method === "session/prompt") {',
        "    promptCount += 1;",
        '    const sid = req.params?.sessionId ?? "mock-session-1";',
        "    if (promptCount === 1) {",
        "      heldPromptId = req.id;",
        "      update(sid, {",
        '        sessionUpdate: "tool_call",',
        '        toolCallId: "call_schedule",',
        '        kind: "other",',
        '        title: "Run schedule",',
        '        status: "in_progress",',
        '        rawInput: { DurationSeconds: 9900, Prompt: "Milestone check" },',
        "      });",
        "      update(sid, {",
        '        sessionUpdate: "agent_message_chunk",',
        '        content: { type: "text", text: "Milestone report complete." },',
        "      });",
        '      if (process.env.TEST_WRITE_DONE_STEP === "1" && process.env.TEST_DB_PATH && process.env.TEST_DONE_PAYLOAD_HEX) {',
        "        const db = new sqlite.DatabaseSync(process.env.TEST_DB_PATH);",
        '        db.prepare("INSERT INTO steps (step_type, status, step_format, step_payload) VALUES (15, 3, 0, ?)").run(Buffer.from(process.env.TEST_DONE_PAYLOAD_HEX, "hex"));',
        "        db.close();",
        "      }",
        '      update(sid, { sessionUpdate: "usage_update", used: 1000, size: 1048576 });',
        "      // Intentionally hold session/prompt #1 open until prompt #2 arrives (real agy 1.5.21 behavior).",
        "      continue;",
        "    }",
        "    if (heldPromptId !== undefined) {",
        '      write({ jsonrpc: "2.0", id: heldPromptId, result: { stopReason: "end_turn" } });',
        "      heldPromptId = undefined;",
        "    }",
        "    update(sid, {",
        '      sessionUpdate: "agent_message_chunk",',
        '      content: { type: "text", text: "Turn 2 unblocked." },',
        "    });",
        '    write({ jsonrpc: "2.0", id: req.id, result: { stopReason: "end_turn" } });',
        "    continue;",
        "  }",
        '  write({ jsonrpc: "2.0", id: req.id, error: { code: -32601, message: `Unsupported method: ${req.method}` } });',
        "}",
        "",
      ].join("\n"),
    );
    return fixturePath;
  },
);

const assertPreviousTurnActive = (exit: Exit.Exit<unknown, unknown>) => {
  assert.isTrue(Exit.isFailure(exit), "expected startTurn to fail while Turn 1 is still active");
  if (!Exit.isFailure(exit)) return;
  const error = Cause.squash(exit.cause);
  const cause = isProviderAdapterTurnStartError(error) ? error.cause : null;
  assert.isTrue(
    isProviderAdapterProtocolError(cause) && cause.reason === "previous_turn_active",
    `expected previous_turn_active, got: ${String(cause ?? error)}`,
  );
};

describe("AntigravityAdapterV2 silent finished reply", () => {
  it.effect("completes a turn whose finished reply went silent instead of failing on timeout", () =>
    Effect.gen(function* () {
      const childProcessSpawner = yield* ChildProcessSpawner.ChildProcessSpawner;
      const fs = yield* FileSystem.FileSystem;
      const path = yield* Path.Path;
      const crypto = yield* SecureRandom.SecureRandom;
      const mockAgentPath = yield* path.fromFileUrl(
        new URL("../../../scripts/acp-mock-agent.ts", import.meta.url),
      );
      const profileDirectory = yield* fs.makeTempDirectoryScoped({
        prefix: "goat-antigravity-silent-reply-",
      });
      const conversations = path.join(profileDirectory, "antigravity-acp", "conversations");
      yield* fs.makeDirectory(conversations, { recursive: true });
      const appendStep = (type: number, status: number, payload: string) => {
        const database = new NodeSqlite.DatabaseSync(path.join(conversations, "mock-session-1.db"));
        try {
          database.exec(
            "CREATE TABLE IF NOT EXISTS steps (idx INTEGER PRIMARY KEY, step_type INTEGER, status INTEGER, step_payload BLOB)",
          );
          database
            .prepare("INSERT INTO steps (step_type, status, step_payload) VALUES (?, ?, ?)")
            .run(type, status, Buffer.from(payload));
        } finally {
          database.close();
        }
      };
      // USER_INPUT before the prompt, so the outcome check reads only this turn's steps.
      appendStep(14, 3, "Summarize the README.");
      type RuntimeService = AcpSessionRuntime.AcpSessionRuntime["Service"];
      let sessionUpdate: Parameters<RuntimeService["handleSessionUpdate"]>[0] | undefined;
      const replied = yield* Deferred.make<void>();
      const instanceId = ProviderInstanceId.make("antigravity-silent-reply-test");
      const adapter = yield* makeAntigravityAdapterV2({
        instanceId,
        selfInvocation: yield* resolveSelfInvocation(),
        profileDirectory,
        makeRuntime: (input) =>
          makeAntigravityAcpRuntime({
            ...input,
            childProcessSpawner,
            spawn: {
              command: process.execPath,
              args: [mockAgentPath],
              cwd: input.cwd,
              env: { GOAT_ACP_ANTIGRAVITY: "1", GOAT_ACP_HANG_PROMPT_FOREVER: "1" },
            },
          }).pipe(
            Effect.provideService(SecureRandom.SecureRandom, crypto),
            Effect.map((runtime): RuntimeService => ({
              ...runtime,
              handleSessionUpdate: (handler) =>
                Effect.sync(() => {
                  sessionUpdate = handler;
                }).pipe(Effect.andThen(runtime.handleSessionUpdate(handler))),
              // The reply streams and the session log records it DONE; session/prompt never answers.
              prompt: (request, promptOptions) =>
                Effect.gen(function* () {
                  const fiber = yield* runtime
                    .prompt(request, promptOptions)
                    .pipe(Effect.forkChild);
                  if (promptOptions?.dispatched !== undefined) {
                    yield* Deferred.await(promptOptions.dispatched);
                  }
                  if (sessionUpdate !== undefined) {
                    yield* sessionUpdate(
                      normalizeAntigravitySessionUpdate({
                        sessionId: "mock-session-1",
                        update: {
                          sessionUpdate: "agent_message_chunk",
                          content: { type: "text", text: "The README describes GOAT." },
                        },
                      }),
                    );
                  }
                  appendStep(15, 3, "The README describes GOAT.");
                  yield* Deferred.succeed(replied, undefined);
                  return yield* Fiber.join(fiber);
                }),
            })),
          ),
        withProcess: (_stop, task) => task,
        defaultModel: Effect.undefined,
      });
      const runtimePolicy = ProviderAdapter.ProviderAdapterV2RuntimePolicy.make({
        runtimeMode: "full-access",
        interactionMode: "default",
        cwd: process.cwd(),
      });
      const threadId = ThreadId.make("thread-antigravity-silent-reply");
      const modelSelection = { instanceId, model: "gemini-test-low" } as const;
      const session = yield* adapter.openSession({
        threadId,
        providerSessionId: ProviderSessionId.make("provider-session-antigravity-silent-reply"),
        modelSelection,
        runtimePolicy,
      });
      const providerThread = yield* session.ensureThread({
        threadId,
        modelSelection,
        runtimePolicy,
      });
      const terminal = yield* session.events.pipe(
        Stream.filter((event) => event.type === "turn.terminal"),
        Stream.runHead,
        Effect.forkScoped,
      );
      const now = yield* DateTime.now;
      yield* session
        .startTurn(
          makeTurnInput({
            threadId,
            providerThread,
            instanceId,
            modelSelection,
            runtimePolicy,
            now,
          }),
        )
        .pipe(Effect.forkScoped);
      yield* Deferred.await(replied);
      // Exactly the deadline: a longer jump would also fire the outcome check's own timeout.
      yield* TestClock.adjust("15 minutes");
      const ended = Option.getOrUndefined(yield* Fiber.join(terminal));
      assert.equal(
        ended?.type === "turn.terminal" && ended.status,
        "completed",
        ended?.type === "turn.terminal" ? ended.failure?.message : undefined,
      );
    }).pipe(Effect.provide(layerSession), Effect.scoped),
  );

  it.effect(
    "settles a real held AcpSessionRuntime prompt after finished reply + usage_update without restarting agy, unblocking Turn 2",
    () =>
      Effect.gen(function* () {
        const childProcessSpawner = yield* ChildProcessSpawner.ChildProcessSpawner;
        const fs = yield* FileSystem.FileSystem;
        const path = yield* Path.Path;
        const crypto = yield* SecureRandom.SecureRandom;
        const profileDirectory = yield* fs.makeTempDirectoryScoped({
          prefix: "goat-antigravity-held-prompt-",
        });
        const fixturePath = yield* writeAntigravityV1HeldPromptFixture(profileDirectory);
        const conversations = path.join(profileDirectory, "antigravity-acp", "conversations");
        yield* fs.makeDirectory(conversations, { recursive: true });
        const dbPath = path.join(conversations, "mock-session-1.db");
        appendFormattedStep(dbPath, 14, 3, Buffer.from("Earlier turn."));
        type RuntimeService = AcpSessionRuntime.AcpSessionRuntime["Service"];
        let runtimeStarts = 0;
        let promptCalls = 0;
        const firstReplied = yield* Deferred.make<void>();
        const instanceId = ProviderInstanceId.make("antigravity-held-prompt-test");
        const adapter = yield* makeAntigravityAdapterV2({
          instanceId,
          selfInvocation: yield* resolveSelfInvocation(),
          profileDirectory,
          makeRuntime: (input) => {
            runtimeStarts += 1;
            return makeAntigravityAcpRuntime({
              ...input,
              childProcessSpawner,
              spawn: {
                command: process.execPath,
                args: [fixturePath],
                cwd: input.cwd,
                env: {
                  TEST_WRITE_DONE_STEP: "1",
                  TEST_DB_PATH: dbPath,
                  TEST_DONE_PAYLOAD_HEX: encodePlannerPayload(
                    "Milestone report complete.",
                  ).toString("hex"),
                },
              },
            }).pipe(
              Effect.provideService(SecureRandom.SecureRandom, crypto),
              Effect.map((runtime): RuntimeService => ({
                ...runtime,
                handleSessionUpdate: (handler) =>
                  runtime.handleSessionUpdate((notification) =>
                    handler(notification).pipe(
                      Effect.tap(() =>
                        notification.update.sessionUpdate === "usage_update"
                          ? Deferred.succeed(firstReplied, undefined).pipe(Effect.asVoid)
                          : Effect.void,
                      ),
                    ),
                  ),
                prompt: (request, promptOptions) =>
                  Effect.sync(() => {
                    promptCalls += 1;
                  }).pipe(Effect.andThen(runtime.prompt(request, promptOptions))),
              })),
            );
          },
          withProcess: (_stop, task) => task,
          defaultModel: Effect.undefined,
        });
        const runtimePolicy = ProviderAdapter.ProviderAdapterV2RuntimePolicy.make({
          runtimeMode: "full-access",
          interactionMode: "default",
          cwd: process.cwd(),
        });
        const threadId = ThreadId.make("thread-antigravity-held-prompt");
        const modelSelection = { instanceId, model: "gemini-test-low" } as const;
        const session = yield* adapter.openSession({
          threadId,
          providerSessionId: ProviderSessionId.make("provider-session-antigravity-held-prompt"),
          modelSelection,
          runtimePolicy,
        });
        const providerThread = yield* session.ensureThread({
          threadId,
          modelSelection,
          runtimePolicy,
        });
        const firstTerminal = yield* session.events.pipe(
          Stream.filter((event) => event.type === "turn.terminal"),
          Stream.runHead,
          Effect.forkScoped,
        );
        const now = yield* DateTime.now;
        yield* session.startTurn(
          makeTurnInput({
            threadId,
            providerThread,
            instanceId,
            modelSelection,
            runtimePolicy,
            now,
            ordinal: 1,
          }),
        );
        yield* Deferred.await(firstReplied);
        yield* TestClock.adjust("3 seconds");
        const firstEnded = Option.getOrUndefined(yield* Fiber.join(firstTerminal));
        assert.equal(firstEnded?.type === "turn.terminal" && firstEnded.status, "completed");

        const secondTerminal = yield* session.events.pipe(
          Stream.filter((event) => event.type === "turn.terminal"),
          Stream.runHead,
          Effect.forkScoped,
        );
        // Real AcpSessionRuntime released promptSerializationSemaphore via foregroundIdle;
        // Turn 2 runs on the same live ACP v1 agy process while prompt #1 resolves late.
        yield* session.startTurn(
          makeTurnInput({
            threadId,
            providerThread,
            instanceId,
            modelSelection,
            runtimePolicy,
            now,
            ordinal: 2,
          }),
        );
        const secondEnded = Option.getOrUndefined(yield* Fiber.join(secondTerminal));
        assert.equal(
          secondEnded?.type === "turn.terminal" && secondEnded.status,
          "completed",
          `unexpected Turn 2 terminal: ${JSON.stringify(secondEnded)}`,
        );
        assert.equal(runtimeStarts, 1, "settling a held prompt must not restart the agy process");
        assert.equal(promptCalls, 2);
      }).pipe(Effect.provide(layerSession), Effect.scoped),
  );

  it.effect(
    "retries held-prompt idle verification on backoff when the DONE step flushes late",
    () =>
      Effect.gen(function* () {
        const childProcessSpawner = yield* ChildProcessSpawner.ChildProcessSpawner;
        const fs = yield* FileSystem.FileSystem;
        const path = yield* Path.Path;
        const crypto = yield* SecureRandom.SecureRandom;
        const profileDirectory = yield* fs.makeTempDirectoryScoped({
          prefix: "goat-antigravity-held-retry-",
        });
        const fixturePath = yield* writeAntigravityV1HeldPromptFixture(profileDirectory);
        const conversations = path.join(profileDirectory, "antigravity-acp", "conversations");
        yield* fs.makeDirectory(conversations, { recursive: true });
        const dbPath = path.join(conversations, "mock-session-1.db");
        appendFormattedStep(dbPath, 14, 3, Buffer.from("Earlier."));
        type RuntimeService = AcpSessionRuntime.AcpSessionRuntime["Service"];
        const sentUsage = yield* Deferred.make<void>();
        const instanceId = ProviderInstanceId.make("antigravity-held-retry-test");
        const adapter = yield* makeAntigravityAdapterV2({
          instanceId,
          selfInvocation: yield* resolveSelfInvocation(),
          profileDirectory,
          makeRuntime: (input) =>
            makeAntigravityAcpRuntime({
              ...input,
              childProcessSpawner,
              spawn: {
                command: process.execPath,
                args: [fixturePath],
                cwd: input.cwd,
                env: { TEST_WRITE_DONE_STEP: "0" },
              },
            }).pipe(
              Effect.provideService(SecureRandom.SecureRandom, crypto),
              Effect.map((runtime): RuntimeService => ({
                ...runtime,
                handleSessionUpdate: (handler) =>
                  runtime.handleSessionUpdate((notification) =>
                    handler(notification).pipe(
                      Effect.tap(() =>
                        notification.update.sessionUpdate === "usage_update"
                          ? Deferred.succeed(sentUsage, undefined).pipe(Effect.asVoid)
                          : Effect.void,
                      ),
                    ),
                  ),
              })),
            ),
          withProcess: (_stop, task) => task,
          defaultModel: Effect.undefined,
        });
        const runtimePolicy = ProviderAdapter.ProviderAdapterV2RuntimePolicy.make({
          runtimeMode: "full-access",
          interactionMode: "default",
          cwd: process.cwd(),
        });
        const threadId = ThreadId.make("thread-antigravity-held-retry");
        const modelSelection = { instanceId, model: "gemini-test-low" } as const;
        const session = yield* adapter.openSession({
          threadId,
          providerSessionId: ProviderSessionId.make("provider-session-antigravity-held-retry"),
          modelSelection,
          runtimePolicy,
        });
        const providerThread = yield* session.ensureThread({
          threadId,
          modelSelection,
          runtimePolicy,
        });
        const terminal = yield* session.events.pipe(
          Stream.filter((event) => event.type === "turn.terminal"),
          Stream.runHead,
          Effect.forkScoped,
        );
        const now = yield* DateTime.now;
        yield* session.startTurn(
          makeTurnInput({
            threadId,
            providerThread,
            instanceId,
            modelSelection,
            runtimePolicy,
            now,
            ordinal: 1,
          }),
        );
        yield* Deferred.await(sentUsage);
        // First check at 3 s sees no DONE step yet.
        yield* TestClock.adjust("3 seconds");
        assertPreviousTurnActive(
          yield* session
            .startTurn(
              makeTurnInput({
                threadId,
                providerThread,
                instanceId,
                modelSelection,
                runtimePolicy,
                now,
                ordinal: 2,
              }),
            )
            .pipe(Effect.exit),
        );
        // Step flushes before the 10 s retry; retry settles Turn 1 cleanly.
        appendFormattedStep(dbPath, 15, 3, encodePlannerPayload("Flushed late."));
        yield* TestClock.adjust("10 seconds");
        const ended = Option.getOrUndefined(yield* Fiber.join(terminal));
        assert.equal(ended?.type === "turn.terminal" && ended.status, "completed");
      }).pipe(Effect.provide(layerSession), Effect.scoped),
  );

  it.effect.each([
    { label: "mid-turn planner step has tool calls", mode: "tool-calls" as const },
    { label: "non-daemon foreground command is still running", mode: "foreground-tool" as const },
    { label: "unread high-priority inbox wake is pending", mode: "pending-reply" as const },
    { label: "steer arrives during the quiet window", mode: "steer" as const },
    { label: "agent version does not support prompt steering (1.4.5)", mode: "agy-145" as const },
  ])("does not settle a held prompt early when $label", ({ mode }) =>
    Effect.gen(function* () {
      const childProcessSpawner = yield* ChildProcessSpawner.ChildProcessSpawner;
      const fs = yield* FileSystem.FileSystem;
      const path = yield* Path.Path;
      const crypto = yield* SecureRandom.SecureRandom;
      const mockAgentPath = yield* path.fromFileUrl(
        new URL("../../../scripts/acp-mock-agent.ts", import.meta.url),
      );
      const profileDirectory = yield* fs.makeTempDirectoryScoped({
        prefix: `goat-antigravity-guard-${mode}-`,
      });
      const conversations = path.join(profileDirectory, "antigravity-acp", "conversations");
      yield* fs.makeDirectory(conversations, { recursive: true });
      const dbPath = path.join(conversations, "mock-session-1.db");
      appendFormattedStep(dbPath, 14, 3, Buffer.from("Earlier."));
      if (mode === "pending-reply") {
        const inboxDir = path.join(
          profileDirectory,
          "antigravity-acp",
          "brain",
          "mock-session-1",
          ".system_generated",
          "messages",
        );
        yield* fs.makeDirectory(inboxDir, { recursive: true });
        yield* fs.writeFileString(
          path.join(inboxDir, "wake-1.json"),
          JSON.stringify({ id: "wake-1", priority: "MESSAGE_PRIORITY_HIGH", sender: "task-1" }),
        );
      }
      type RuntimeService = AcpSessionRuntime.AcpSessionRuntime["Service"];
      let sessionUpdate: Parameters<RuntimeService["handleSessionUpdate"]>[0] | undefined;
      const sentUsage = yield* Deferred.make<void>();
      const releasePrompt = yield* Deferred.make<void>();
      const instanceId = ProviderInstanceId.make(`antigravity-guard-${mode}`);
      const adapter = yield* makeAntigravityAdapterV2({
        instanceId,
        selfInvocation: yield* resolveSelfInvocation(),
        profileDirectory,
        makeRuntime: (input) =>
          makeAntigravityAcpRuntime({
            ...input,
            childProcessSpawner,
            spawn: {
              command: process.execPath,
              args: [mockAgentPath],
              cwd: input.cwd,
              env: {
                GOAT_ACP_ANTIGRAVITY: "1",
                GOAT_ACP_AGENT_VERSION: mode === "agy-145" ? "1.4.5" : "1.5.21",
              },
            },
          }).pipe(
            Effect.provideService(SecureRandom.SecureRandom, crypto),
            Effect.map((runtime): RuntimeService => ({
              ...runtime,
              handleSessionUpdate: (handler) =>
                Effect.sync(() => {
                  sessionUpdate = handler;
                }).pipe(Effect.andThen(runtime.handleSessionUpdate(handler))),
              prompt: (_request, promptOptions) =>
                Effect.gen(function* () {
                  if (promptOptions?.dispatched !== undefined) {
                    yield* Deferred.succeed(promptOptions.dispatched, undefined);
                  }
                  if (mode === "foreground-tool") {
                    yield* sessionUpdate!(
                      normalizeAntigravitySessionUpdate({
                        sessionId: "mock-session-1",
                        update: {
                          sessionUpdate: "tool_call",
                          toolCallId: "call_cmd",
                          kind: "execute",
                          title: "npm test",
                          status: "in_progress",
                          rawInput: { CommandLine: "npm test", WaitMsBeforeAsync: 10000 },
                        },
                      }),
                    );
                  }
                  appendFormattedStep(
                    dbPath,
                    15,
                    3,
                    mode === "tool-calls"
                      ? encodePlannerPayload("", ["run_command"])
                      : encodePlannerPayload("Final answer."),
                  );
                  yield* sessionUpdate!(
                    normalizeAntigravitySessionUpdate({
                      sessionId: "mock-session-1",
                      update: { sessionUpdate: "usage_update", used: 500, size: 1048576 },
                    }),
                  );
                  yield* Deferred.succeed(sentUsage, undefined);
                  yield* Deferred.await(releasePrompt);
                  return { stopReason: "end_turn" as const };
                }),
            })),
          ),
        withProcess: (_stop, task) => task,
        defaultModel: Effect.undefined,
      });
      const runtimePolicy = ProviderAdapter.ProviderAdapterV2RuntimePolicy.make({
        runtimeMode: "full-access",
        interactionMode: "default",
        cwd: process.cwd(),
      });
      const threadId = ThreadId.make(`thread-antigravity-guard-${mode}`);
      const modelSelection = { instanceId, model: "gemini-test-low" } as const;
      const session = yield* adapter.openSession({
        threadId,
        providerSessionId: ProviderSessionId.make(`provider-session-guard-${mode}`),
        modelSelection,
        runtimePolicy,
      });
      const providerThread = yield* session.ensureThread({
        threadId,
        modelSelection,
        runtimePolicy,
      });
      const turnStarted = yield* session.events.pipe(
        Stream.filter((event) => event.type === "provider_turn.updated"),
        Stream.runHead,
        Effect.forkScoped,
      );
      const now = yield* DateTime.now;
      yield* session.startTurn(
        makeTurnInput({
          threadId,
          providerThread,
          instanceId,
          modelSelection,
          runtimePolicy,
          now,
          ordinal: 1,
        }),
      );
      yield* Deferred.await(sentUsage);
      if (mode === "steer") {
        const started = Option.getOrThrow(yield* Fiber.join(turnStarted));
        assert.equal(started.type, "provider_turn.updated");
        if (started.type !== "provider_turn.updated") return;
        yield* TestClock.adjust("1 second");
        yield* session.steerTurn({
          threadId,
          runId: RunId.make(`run:${threadId}:1`),
          providerThread,
          providerTurnId: started.providerTurn.id,
          message: {
            messageId: MessageId.make("msg-steer-guard"),
            text: "Wait, also check X",
            attachments: [],
            createdBy: "user",
            creationSource: "web",
          },
        });
      }
      yield* TestClock.adjust("45 seconds");
      assertPreviousTurnActive(
        yield* session
          .startTurn(
            makeTurnInput({
              threadId,
              providerThread,
              instanceId,
              modelSelection,
              runtimePolicy,
              now,
              ordinal: 2,
            }),
          )
          .pipe(Effect.exit),
      );
      yield* Deferred.succeed(releasePrompt, undefined);
    }).pipe(Effect.provide(layerSession), Effect.scoped),
  );

  it.effect(
    "passes Antigravity systemPromptAppend steering away from native schedule only when GOAT MCP is attached",
    () =>
      Effect.gen(function* () {
        const childProcessSpawner = yield* ChildProcessSpawner.ChildProcessSpawner;
        const path = yield* Path.Path;
        const crypto = yield* SecureRandom.SecureRandom;
        const mcpSessions = yield* McpProviderSessions.McpProviderSessions;
        const mockAgentPath = yield* path.fromFileUrl(
          new URL("../../../scripts/acp-mock-agent.ts", import.meta.url),
        );
        const capturedAppends: Array<string | undefined> = [];
        const openWithMcp = (withGoatMcp: boolean, suffix: string) =>
          Effect.gen(function* () {
            const threadId = ThreadId.make(`thread-antigravity-sysprompt-${suffix}`);
            const instanceId = ProviderInstanceId.make(`antigravity-sysprompt-${suffix}`);
            if (withGoatMcp) {
              yield* mcpSessions.set({
                environmentId: EnvironmentId.make("env-test"),
                threadId,
                providerSessionId: `provider-session-sysprompt-${suffix}`,
                endpoint: "http://127.0.0.1:1/mcp",
                authorizationHeader: "Bearer test-token",
                providerInstanceId: instanceId,
                browserToolsAvailable: false,
              });
            }
            const adapter = yield* makeAntigravityAdapterV2({
              instanceId,
              selfInvocation: yield* resolveSelfInvocation(),
              makeRuntime: (input) => {
                capturedAppends.push(input.sessionSystemPromptAppend);
                return makeAntigravityAcpRuntime({
                  ...input,
                  childProcessSpawner,
                  spawn: {
                    command: process.execPath,
                    args: [mockAgentPath],
                    cwd: input.cwd,
                    env: { GOAT_ACP_ANTIGRAVITY: "1", GOAT_ACP_AGENT_VERSION: "1.5.21" },
                  },
                }).pipe(Effect.provideService(SecureRandom.SecureRandom, crypto));
              },
              withProcess: (_stop, task) => task,
              defaultModel: Effect.undefined,
            });
            const runtimePolicy = ProviderAdapter.ProviderAdapterV2RuntimePolicy.make({
              runtimeMode: "full-access",
              interactionMode: "default",
              cwd: process.cwd(),
            });
            const modelSelection = { instanceId, model: "gemini-test-low" } as const;
            const session = yield* adapter.openSession({
              threadId,
              providerSessionId: ProviderSessionId.make(`provider-session-sysprompt-${suffix}`),
              modelSelection,
              runtimePolicy,
            });
            yield* session.ensureThread({ threadId, modelSelection, runtimePolicy });
          });
        yield* openWithMcp(true, "with-mcp");
        yield* openWithMcp(false, "without-mcp");
        assert.isDefined(capturedAppends[0]);
        assert.include(capturedAppends[0]!, "schedule.create");
        assert.include(capturedAppends[0]!, "schedule");
        assert.isUndefined(capturedAppends[1]);
      }).pipe(Effect.provide(layerSession), Effect.scoped),
  );
});
