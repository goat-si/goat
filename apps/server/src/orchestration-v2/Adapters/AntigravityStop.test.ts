import * as NodeServices from "@goat/shared/testing/nodeServicesWithCrypto";
import { assert, describe, it } from "@effect/vitest";
import { MessageId, ProviderInstanceId, ProviderSessionId, RunId, ThreadId } from "@goat/contracts";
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
import * as Stream from "effect/Stream";
import { ChildProcessSpawner } from "effect/process";
import * as TestClock from "effect/testing/TestClock";
import * as IdAllocator from "@goat/provider-core/server/IdAllocator";
import * as McpProviderSessions from "@goat/provider-core/server/McpProviderSessions";
import * as ProviderAdapter from "@goat/provider-core/server/ProviderAdapter";
import * as ProviderHost from "@goat/provider-core/server/ProviderHost";
import { makeAcpAdapterV2 } from "@goat/provider-acp/server/adapter";
import * as TestProviderHost from "@goat/provider-testing/TestProviderHost";

import { makeAntigravityAcpRuntime } from "../../provider/acp/AntigravityAcpSupport.ts";
import { makeTurnInput } from "./AcpAdapterV2.testkit.ts";
import {
  makeAntigravityAcpAdapterFlavor,
  makeAntigravityAdapterV2,
} from "./AntigravityAdapterV2.ts";

const layerSession = Layer.mergeAll(
  NodeServices.layer,
  IdAllocator.layer,
  McpProviderSessions.layer,
  TestProviderHost.layer().pipe(Layer.provide(NodeServices.layer)),
);

const writeWedgedAntigravityV1Fixture = Effect.fn("writeWedgedAntigravityV1Fixture")(function* (
  directory: string,
) {
  const fs = yield* FileSystem.FileSystem;
  const path = yield* Path.Path;
  const fixturePath = path.join(directory, "antigravity-v1-wedged-stop.mjs");
  yield* fs.writeFileString(
    fixturePath,
    [
      'import * as readline from "node:readline";',
      "const write = (frame) => process.stdout.write(`${JSON.stringify(frame)}\\n`);",
      'const update = (sessionId, payload) => write({ jsonrpc: "2.0", method: "session/update", params: { sessionId, update: payload } });',
      "let promptCount = 0;",
      "let currentMode = 'default';",
      "const configOptions = () => [",
      '  { id: "model", name: "Model", category: "model", type: "select", currentValue: "gemini-test-low", options: [{ value: "gemini-test-low", name: "Gemini Test Low" }] },',
      '  { id: "mode", name: "Mode", category: "mode", type: "select", currentValue: currentMode, options: [{ value: "default", name: "Default" }, { value: "yolo", name: "YOLO" }] },',
      "];",
      "for await (const line of readline.createInterface({ input: process.stdin })) {",
      "  if (!line.trim()) continue;",
      "  const req = JSON.parse(line);",
      '  if (req.method === "session/cancel") {',
      '    update(req.params?.sessionId ?? "mock-session-1", { sessionUpdate: "agent_thought_chunk", content: { type: "text", text: "cancel-ignored" } });',
      "    continue;",
      "  }",
      "  if (req.id === undefined) continue;",
      '  if (req.method === "initialize") {',
      '    write({ jsonrpc: "2.0", id: req.id, result: { protocolVersion: 2, agentInfo: { name: "antigravity-acp", version: "1.5.21" }, agentCapabilities: { loadSession: true, sessionCapabilities: { resume: {} } }, authMethods: [] } });',
      "    continue;",
      "  }",
      '  if (req.method === "session/new") {',
      '    write({ jsonrpc: "2.0", id: req.id, result: { sessionId: "mock-session-1", configOptions: configOptions() } });',
      "    continue;",
      "  }",
      '  if (req.method === "session/resume" || req.method === "session/load") {',
      '    write({ jsonrpc: "2.0", id: req.id, result: { configOptions: configOptions() } });',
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
      '    if (process.env.TEST_COMPLETE_IMMEDIATELY === "1") {',
      '      update(sid, { sessionUpdate: "agent_message_chunk", content: { type: "text", text: "Recovered cleanly." } });',
      '      write({ jsonrpc: "2.0", id: req.id, result: { stopReason: "end_turn" } });',
      "      continue;",
      "    }",
      "    if (promptCount === 1) {",
      '      update(sid, { sessionUpdate: "agent_message_chunk", content: { type: "text", text: "Working..." } });',
      "      // Hold prompt #1 open indefinitely and ignore session/cancel.",
      "      continue;",
      "    }",
      '    update(sid, { sessionUpdate: "agent_message_chunk", content: { type: "text", text: "Steered..." } });',
      "    // Hold steer prompt #2 open too, simulating wedged agy after steer.",
      "    continue;",
      "  }",
      '  write({ jsonrpc: "2.0", id: req.id, error: { code: -32601, message: `Unsupported: ${req.method}` } });',
      "}",
      "",
    ].join("\n"),
  );
  return fixturePath;
});

describe("AntigravityAdapterV2 Stop escalation", () => {
  it.effect(
    "escalates Stop within 2.5s when agy ignores session/cancel, tears down the wedged runtime, and completes Turn 2 cleanly",
    () =>
      Effect.gen(function* () {
        const childProcessSpawner = yield* ChildProcessSpawner.ChildProcessSpawner;
        const fs = yield* FileSystem.FileSystem;
        const crypto = yield* SecureRandom.SecureRandom;
        const profileDirectory = yield* fs.makeTempDirectoryScoped({
          prefix: "goat-antigravity-stop-escalate-",
        });
        const fixturePath = yield* writeWedgedAntigravityV1Fixture(profileDirectory);
        let runtimeStarts = 0;
        const firstChunk = yield* Deferred.make<void>();
        const cancelEntered = yield* Deferred.make<void>();
        const instanceId = ProviderInstanceId.make("antigravity-stop-escalate-test");
        const adapter = yield* makeAntigravityAdapterV2({
          instanceId,
          selfInvocation: yield* resolveSelfInvocation(),
          profileDirectory,
          makeRuntime: (input) => {
            const startIndex = ++runtimeStarts;
            return makeAntigravityAcpRuntime({
              ...input,
              childProcessSpawner,
              spawn: {
                command: process.execPath,
                args: [fixturePath],
                cwd: input.cwd,
                env: startIndex > 1 ? { TEST_COMPLETE_IMMEDIATELY: "1" } : {},
              },
            }).pipe(
              Effect.provideService(SecureRandom.SecureRandom, crypto),
              Effect.map((runtime) => ({
                ...runtime,
                handleSessionUpdate: (handler: Parameters<typeof runtime.handleSessionUpdate>[0]) =>
                  runtime.handleSessionUpdate((notification) =>
                    handler(notification).pipe(
                      Effect.tap(() => {
                        if (
                          notification.update.sessionUpdate === "agent_message_chunk" &&
                          notification.update.content.type === "text" &&
                          notification.update.content.text === "Working..."
                        ) {
                          return Deferred.succeed(firstChunk, undefined).pipe(Effect.asVoid);
                        }
                        if (
                          notification.update.sessionUpdate === "agent_thought_chunk" &&
                          notification.update.content.type === "text" &&
                          notification.update.content.text === "cancel-ignored"
                        ) {
                          return Deferred.succeed(cancelEntered, undefined).pipe(Effect.asVoid);
                        }
                        return Effect.void;
                      }),
                    ),
                  ),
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
        const threadId = ThreadId.make("thread-antigravity-stop-escalate");
        const modelSelection = { instanceId, model: "gemini-test-low" } as const;
        const session = yield* adapter.openSession({
          threadId,
          providerSessionId: ProviderSessionId.make("provider-session-stop-escalate"),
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
        yield* Deferred.await(firstChunk);
        const started = Option.getOrThrow(yield* Fiber.join(turnStarted));
        assert.equal(started.type, "provider_turn.updated");
        if (started.type !== "provider_turn.updated") return;

        let rootStopResolved = false;
        const interruptFiber = yield* session
          .interruptTurn({
            providerThread,
            providerTurnId: started.providerTurn.id,
            requestRuntimeRestart: true,
            onRootStopResolved: Effect.sync(() => {
              rootStopResolved = true;
            }),
          })
          .pipe(Effect.exit, Effect.forkScoped);

        // Must finish strictly within 2.5 s (2 s cancel grace + <= 500 ms settle/teardown).
        yield* Deferred.await(cancelEntered);
        yield* TestClock.adjust("2500 millis");
        const stopExit = yield* Fiber.join(interruptFiber);
        assert.isTrue(
          Exit.isSuccess(stopExit),
          `expected Stop to succeed, got: ${Exit.isFailure(stopExit) ? Cause.pretty(stopExit.cause) : ""}`,
        );
        assert.isTrue(rootStopResolved, "expected onRootStopResolved to fire on Stop");
        const firstEnded = Option.getOrUndefined(yield* Fiber.join(firstTerminal));
        assert.equal(firstEnded?.type === "turn.terminal" && firstEnded.status, "interrupted");

        const secondTerminal = yield* session.events.pipe(
          Stream.filter((event) => event.type === "turn.terminal"),
          Stream.runHead,
          Effect.forkScoped,
        );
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
        assert.equal(secondEnded?.type === "turn.terminal" && secondEnded.status, "completed");
        assert.equal(runtimeStarts, 2, "next turn after escalated Stop must restart agy cleanly");
      }).pipe(Effect.provide(layerSession), Effect.scoped),
  );

  it.effect(
    "escalates Stop within 2.5s after a steer parks the root prompt in heldPromptFibers",
    () =>
      Effect.gen(function* () {
        const childProcessSpawner = yield* ChildProcessSpawner.ChildProcessSpawner;
        const fs = yield* FileSystem.FileSystem;
        const crypto = yield* SecureRandom.SecureRandom;
        const profileDirectory = yield* fs.makeTempDirectoryScoped({
          prefix: "goat-antigravity-steered-stop-",
        });
        const fixturePath = yield* writeWedgedAntigravityV1Fixture(profileDirectory);
        const firstChunk = yield* Deferred.make<void>();
        const steeredChunk = yield* Deferred.make<void>();
        const cancelEntered = yield* Deferred.make<void>();
        const instanceId = ProviderInstanceId.make("antigravity-steered-stop-test");
        const adapter = yield* makeAntigravityAdapterV2({
          instanceId,
          selfInvocation: yield* resolveSelfInvocation(),
          profileDirectory,
          makeRuntime: (input) =>
            makeAntigravityAcpRuntime({
              ...input,
              childProcessSpawner,
              spawn: { command: process.execPath, args: [fixturePath], cwd: input.cwd },
            }).pipe(
              Effect.provideService(SecureRandom.SecureRandom, crypto),
              Effect.map((runtime) => ({
                ...runtime,
                handleSessionUpdate: (handler: Parameters<typeof runtime.handleSessionUpdate>[0]) =>
                  runtime.handleSessionUpdate((notification) =>
                    handler(notification).pipe(
                      Effect.tap(() => {
                        if (
                          notification.update.sessionUpdate === "agent_message_chunk" &&
                          notification.update.content.type === "text"
                        ) {
                          if (notification.update.content.text === "Working...") {
                            return Deferred.succeed(firstChunk, undefined).pipe(Effect.asVoid);
                          }
                          if (notification.update.content.text === "Steered...") {
                            return Deferred.succeed(steeredChunk, undefined).pipe(Effect.asVoid);
                          }
                        }
                        if (
                          notification.update.sessionUpdate === "agent_thought_chunk" &&
                          notification.update.content.type === "text" &&
                          notification.update.content.text === "cancel-ignored"
                        ) {
                          return Deferred.succeed(cancelEntered, undefined).pipe(Effect.asVoid);
                        }
                        return Effect.void;
                      }),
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
        const threadId = ThreadId.make("thread-antigravity-steered-stop");
        const modelSelection = { instanceId, model: "gemini-test-low" } as const;
        const session = yield* adapter.openSession({
          threadId,
          providerSessionId: ProviderSessionId.make("provider-session-steered-stop"),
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
        yield* Deferred.await(firstChunk);
        const started = Option.getOrThrow(yield* Fiber.join(turnStarted));
        assert.equal(started.type, "provider_turn.updated");
        if (started.type !== "provider_turn.updated") return;

        yield* session.steerTurn({
          threadId,
          runId: RunId.make(`run:${threadId}:1`),
          providerThread,
          providerTurnId: started.providerTurn.id,
          message: {
            messageId: MessageId.make("msg-steered-stop"),
            text: "Switch direction",
            attachments: [],
            createdBy: "user",
            creationSource: "web",
          },
        });
        yield* Deferred.await(steeredChunk);

        const stopFiber = yield* session
          .interruptTurn({
            providerThread,
            providerTurnId: started.providerTurn.id,
            requestRuntimeRestart: true,
          })
          .pipe(Effect.exit, Effect.forkScoped);

        yield* Deferred.await(cancelEntered);
        yield* TestClock.adjust("2500 millis");
        const stopExit = yield* Fiber.join(stopFiber);
        assert.isTrue(
          Exit.isSuccess(stopExit),
          `expected steered Stop to succeed, got: ${Exit.isFailure(stopExit) ? Cause.pretty(stopExit.cause) : ""}`,
        );
        const ended = Option.getOrUndefined(yield* Fiber.join(terminal));
        assert.equal(ended?.type === "turn.terminal" && ended.status, "interrupted");
      }).pipe(Effect.provide(layerSession), Effect.scoped),
  );

  it.effect(
    "terminalizes carried-over background subagents as interrupted on orphan Stop after turn settlement",
    () =>
      Effect.gen(function* () {
        const childProcessSpawner = yield* ChildProcessSpawner.ChildProcessSpawner;
        const fs = yield* FileSystem.FileSystem;
        const path = yield* Path.Path;
        const crypto = yield* SecureRandom.SecureRandom;
        const profileDirectory = yield* fs.makeTempDirectoryScoped({
          prefix: "goat-antigravity-orphan-subagent-stop-",
        });
        const records = (conversationId: string, kind: "subagents" | "messages") =>
          path.join(
            profileDirectory,
            "antigravity-acp",
            "brain",
            conversationId,
            ".system_generated",
            kind,
          );
        yield* fs.makeDirectory(records("mock-session-1", "subagents"), { recursive: true });
        yield* fs.writeFileString(
          path.join(records("mock-session-1", "subagents"), "child-1.json"),
          "{}",
        );
        yield* fs.makeDirectory(records("child-1", "messages"), { recursive: true });
        yield* fs.writeFileString(
          path.join(records("child-1", "messages"), "launch.json"),
          JSON.stringify({
            sender: "mock-session-1",
            sourceMetadata: {
              tool: { toolCall: { id: "call_research", name: "invoke_subagent" } },
            },
          }),
        );
        const fixturePath = path.join(profileDirectory, "antigravity-v1-carryover-subagent.mjs");
        yield* fs.writeFileString(
          fixturePath,
          [
            'import * as readline from "node:readline";',
            "const write = (frame) => process.stdout.write(`${JSON.stringify(frame)}\\n`);",
            'const update = (sessionId, payload) => write({ jsonrpc: "2.0", method: "session/update", params: { sessionId, update: payload } });',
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
            '    write({ jsonrpc: "2.0", id: req.id, result: { protocolVersion: 2, agentInfo: { name: "antigravity-acp", version: "1.5.21" }, agentCapabilities: { loadSession: true, sessionCapabilities: { resume: {} } }, authMethods: [] } });',
            "    continue;",
            "  }",
            '  if (req.method === "session/new") {',
            '    write({ jsonrpc: "2.0", id: req.id, result: { sessionId: "mock-session-1", configOptions: configOptions() } });',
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
            '    const sid = req.params?.sessionId ?? "mock-session-1";',
            "    update(sid, {",
            '      sessionUpdate: "tool_call",',
            '      toolCallId: "call_research",',
            '      kind: "other",',
            '      title: "Run invoke_subagent",',
            '      status: "completed",',
            '      rawInput: { TypeName: "research", Role: "Researcher", Prompt: "Audit it" },',
            "    });",
            '    update(sid, { sessionUpdate: "agent_message_chunk", content: { type: "text", text: "Started researcher." } });',
            '    update(sid, { sessionUpdate: "usage_update", used: 500, size: 1048576 });',
            '    write({ jsonrpc: "2.0", id: req.id, result: { stopReason: "end_turn" } });',
            "    continue;",
            "  }",
            '  write({ jsonrpc: "2.0", id: req.id, error: { code: -32601, message: `Unsupported: ${req.method}` } });',
            "}",
            "",
          ].join("\n"),
        );
        const promptSettled = yield* Deferred.make<void>();
        const instanceId = ProviderInstanceId.make("antigravity-orphan-subagent-stop-test");
        const selfInvocation = yield* resolveSelfInvocation();
        const adapter = yield* makeAcpAdapterV2({
          instanceId,
          selfInvocation,
          flavor: {
            ...makeAntigravityAcpAdapterFlavor({
              instanceId,
              selfInvocation,
              profileDirectory,
              random: crypto,
              fileSystem: fs,
              path,
              host: yield* ProviderHost.ProviderHost,
              makeRuntime: (input) =>
                makeAntigravityAcpRuntime({
                  ...input,
                  childProcessSpawner,
                  spawn: { command: process.execPath, args: [fixturePath], cwd: input.cwd },
                }).pipe(Effect.provideService(SecureRandom.SecureRandom, crypto)),
              withProcess: (_stop, task) => task,
              defaultModel: Effect.undefined,
            }),
            // Keep background subagents running across soft interrupt so they park in carryoverSubagents.
            subagentsIdleOnTurnCompletion: false,
          },
          testHooks: {
            afterPromptSettledWithBackgroundWork: () =>
              Deferred.succeed(promptSettled, undefined).pipe(Effect.asVoid),
          },
        });
        const runtimePolicy = ProviderAdapter.ProviderAdapterV2RuntimePolicy.make({
          runtimeMode: "full-access",
          interactionMode: "default",
          cwd: process.cwd(),
        });
        const threadId = ThreadId.make("thread-antigravity-orphan-subagent-stop");
        const modelSelection = { instanceId, model: "gemini-test-low" } as const;
        const session = yield* adapter.openSession({
          threadId,
          providerSessionId: ProviderSessionId.make("provider-session-orphan-subagent-stop"),
          modelSelection,
          runtimePolicy,
        });
        const providerThread = yield* session.ensureThread({
          threadId,
          modelSelection,
          runtimePolicy,
        });
        const turnStarted = yield* Deferred.make<ProviderAdapter.ProviderAdapterV2Event>();
        const firstTerminal = yield* Deferred.make<ProviderAdapter.ProviderAdapterV2Event>();
        const interruptedSubagent = yield* Deferred.make<ProviderAdapter.ProviderAdapterV2Event>();
        yield* session.events.pipe(
          Stream.runForEach((event) =>
            Effect.gen(function* () {
              if (event.type === "provider_turn.updated") {
                yield* Deferred.succeed(turnStarted, event).pipe(Effect.asVoid);
              }
              if (event.type === "turn.terminal") {
                yield* Deferred.succeed(firstTerminal, event).pipe(Effect.asVoid);
              }
              if (
                event.type === "node.updated" &&
                event.node.kind === "subagent" &&
                event.node.status === "interrupted"
              ) {
                yield* Deferred.succeed(interruptedSubagent, event).pipe(Effect.asVoid);
              }
            }),
          ),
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
        const started = yield* Deferred.await(turnStarted);
        assert.equal(started.type, "provider_turn.updated");
        if (started.type !== "provider_turn.updated") return;
        yield* Deferred.await(promptSettled);
        // Soft interrupt settles Turn 1 while parking the running subagent in carryoverSubagents.
        yield* session.interruptTurn({
          providerThread,
          providerTurnId: started.providerTurn.id,
        });
        const firstEnded = yield* Deferred.await(firstTerminal);
        assert.equal(firstEnded.type === "turn.terminal" && firstEnded.status, "interrupted");
        assert.isFalse(
          yield* Deferred.isDone(interruptedSubagent),
          "soft interrupt must keep the carried-over subagent running until orphan Stop",
        );

        // Active turn is now null; orphan Stop must terminalize carryoverSubagents before tearing down.
        yield* session.interruptTurn({
          providerThread,
          providerTurnId: started.providerTurn.id,
          requestRuntimeRestart: true,
        });
        const subagentEvent = yield* Deferred.await(interruptedSubagent);
        assert.equal(subagentEvent.type, "node.updated");
      }).pipe(Effect.provide(layerSession), Effect.scoped),
  );
});
