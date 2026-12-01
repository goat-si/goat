import { assert, describe, it } from "@effect/vitest";
import { ProviderInstanceId, ProviderSessionId, ThreadId } from "@goat/contracts";
import { resolveSelfInvocation } from "@goat/shared/nodeRuntime";
import * as SecureRandom from "effect/crypto/SecureRandom";
import * as DateTime from "effect/DateTime";
import * as Deferred from "effect/Deferred";
import * as Effect from "effect/Effect";
import * as Fiber from "effect/Fiber";
import * as FileSystem from "effect/FileSystem";
import * as Path from "effect/Path";
import * as Stream from "effect/Stream";
import * as ChildProcessSpawner from "effect/process/ChildProcessSpawner";
import * as AcpSessionRuntime from "@goat/provider-acp/server/AcpSessionRuntime";
import { AcpProviderCapabilitiesV2, makeAcpAdapterV2 } from "@goat/provider-acp/server/adapter";
import * as ProviderAdapter from "@goat/provider-core/server/ProviderAdapter";
import type * as ProviderContinuationRequests from "@goat/provider-core/server/ProviderContinuationRequests";

import { makeTurnInput } from "./AcpAdapterV2.testkit.ts";
import { ACP_TEST_DRIVER, layerTest } from "./AcpAdapterV2.host.testkit.ts";

const writeReplayLeakV1Fixture = Effect.fn("writeReplayLeakV1Fixture")(function* (
  directory: string,
) {
  const fs = yield* FileSystem.FileSystem;
  const path = yield* Path.Path;
  const fixturePath = path.join(directory, "acp-v1-replay-leak.mjs");
  yield* fs.writeFileString(
    fixturePath,
    [
      'import * as readline from "node:readline";',
      "const write = (frame) => process.stdout.write(`${JSON.stringify(frame)}\\n`);",
      'const update = (sessionId, payload) => write({ jsonrpc: "2.0", method: "session/update", params: { sessionId, update: payload } });',
      "let heldLoadId;",
      "let heldLoadSessionId = 'mock-session-1';",
      "const methods = [];",
      "const advertiseResume = process.env.TEST_ADVERTISE_RESUME === '1';",
      "const holdLoadForReplayIdle = process.env.TEST_HOLD_LOAD === '1';",
      "for await (const line of readline.createInterface({ input: process.stdin })) {",
      "  if (!line.trim()) continue;",
      "  const req = JSON.parse(line);",
      "  if (req.id === undefined) continue;",
      "  methods.push(req.method);",
      '  if (req.method === "initialize") {',
      "    write({",
      '      jsonrpc: "2.0",',
      "      id: req.id,",
      "      result: {",
      "        protocolVersion: 1,",
      '        agentInfo: { name: "replay-leak-fixture", version: "1.5.21" },',
      "        agentCapabilities: {",
      "          loadSession: true,",
      "          ...(advertiseResume ? { sessionCapabilities: { resume: {} } } : {}),",
      "        },",
      "        authMethods: [],",
      "      },",
      "    });",
      "    continue;",
      "  }",
      '  if (req.method === "session/new") {',
      '    write({ jsonrpc: "2.0", id: req.id, result: { sessionId: "mock-session-1" } });',
      "    continue;",
      "  }",
      '  if (req.method === "session/resume") {',
      '    write({ jsonrpc: "2.0", id: req.id, result: {} });',
      "    continue;",
      "  }",
      '  if (req.method === "session/load") {',
      '    const sid = req.params?.sessionId ?? "mock-session-1";',
      "    // Emit unflagged historical replay chunks (no _meta.isReplay, matching agy).",
      '    update(sid, { sessionUpdate: "user_message_chunk", content: { type: "text", text: "Turn 1 user prompt" } });',
      '    update(sid, { sessionUpdate: "agent_message_chunk", content: { type: "text", text: "HISTORICAL_TURN_1_REPLAY_CHUNK" } });',
      '    update(sid, { sessionUpdate: "usage_update", used: 1234, size: 1048576 });',
      '    update(sid, { sessionUpdate: "session_info_update", title: "Loaded Title" });',
      "    if (holdLoadForReplayIdle) {",
      "      heldLoadId = req.id;",
      "      heldLoadSessionId = sid;",
      "      continue;",
      "    }",
      '    write({ jsonrpc: "2.0", id: req.id, result: {} });',
      "    continue;",
      "  }",
      '  if (req.method === "_test/emit-late-replay") {',
      '    update(heldLoadSessionId, { sessionUpdate: "agent_message_chunk", content: { type: "text", text: "LATE_PROVISIONAL_REPLAY_LEAK" } });',
      '    write({ jsonrpc: "2.0", id: req.id, result: {} });',
      "    continue;",
      "  }",
      '  if (req.method === "_test/emit-post-settle-wake") {',
      '    update(heldLoadSessionId, { sessionUpdate: "agent_message_chunk", content: { type: "text", text: "POST_SETTLE_BACKGROUND_REPORT" } });',
      '    write({ jsonrpc: "2.0", id: req.id, result: {} });',
      "    continue;",
      "  }",
      '  if (req.method === "_test/release-load") {',
      "    if (heldLoadId !== undefined) {",
      '      write({ jsonrpc: "2.0", id: heldLoadId, result: {} });',
      "      heldLoadId = undefined;",
      "    }",
      '    write({ jsonrpc: "2.0", id: req.id, result: {} });',
      "    continue;",
      "  }",
      '  if (req.method === "_test/methods") {',
      '    write({ jsonrpc: "2.0", id: req.id, result: { methods } });',
      "    continue;",
      "  }",
      '  if (req.method === "session/prompt") {',
      '    const sid = req.params?.sessionId ?? "mock-session-1";',
      '    update(sid, { sessionUpdate: "agent_message_chunk", content: { type: "text", text: "LIVE_TURN_ANSWER" } });',
      '    write({ jsonrpc: "2.0", id: req.id, result: { stopReason: "end_turn" } });',
      "    continue;",
      "  }",
      '  write({ jsonrpc: "2.0", id: req.id, error: { code: -32601, message: `Unsupported: ${req.method}` } });',
      "}",
      "",
    ].join("\n"),
  );
  return fixturePath;
});

describe("ACP session/load replay leak prevention", () => {
  it.live(
    "honors preferResumeSession during activateSession so Antigravity uses session/resume instead of replaying session/load",
    () =>
      Effect.gen(function* () {
        const childProcessSpawner = yield* ChildProcessSpawner.ChildProcessSpawner;
        const fs = yield* FileSystem.FileSystem;
        const crypto = yield* SecureRandom.SecureRandom;
        const dir = yield* fs.makeTempDirectoryScoped({ prefix: "goat-acp-prefer-resume-" });
        const fixturePath = yield* writeReplayLeakV1Fixture(dir);
        let acpRuntime: AcpSessionRuntime.AcpSessionRuntime["Service"] | undefined;
        const instanceId = ProviderInstanceId.make("acp-prefer-resume-test");
        const adapter = yield* makeAcpAdapterV2({
          instanceId,
          selfInvocation: yield* resolveSelfInvocation(),
          flavor: {
            driver: ACP_TEST_DRIVER,
            capabilities: AcpProviderCapabilitiesV2,
            preferResumeSession: true,
            makeRuntime: (input) =>
              AcpSessionRuntime.make({
                ...input,
                resumeMethod: "resume",
                spawn: {
                  command: process.execPath,
                  args: [fixturePath],
                  cwd: input.cwd,
                  env: { TEST_ADVERTISE_RESUME: "1" },
                },
              }).pipe(
                Effect.provideService(ChildProcessSpawner.ChildProcessSpawner, childProcessSpawner),
                Effect.provideService(SecureRandom.SecureRandom, crypto),
                Effect.tap((runtime) =>
                  Effect.sync(() => {
                    acpRuntime = runtime;
                  }),
                ),
              ),
          },
        });
        const runtimePolicy = ProviderAdapter.ProviderAdapterV2RuntimePolicy.make({
          runtimeMode: "full-access",
          interactionMode: "default",
          cwd: process.cwd(),
        });
        const threadId = ThreadId.make("thread-acp-prefer-resume");
        const modelSelection = { instanceId, model: "default" } as const;
        const session = yield* adapter.openSession({
          threadId,
          providerSessionId: ProviderSessionId.make("provider-session-prefer-resume"),
          modelSelection,
          runtimePolicy,
        });
        const providerThread = yield* session.ensureThread({
          threadId,
          modelSelection,
          runtimePolicy,
        });
        const resumedThread = yield* session.resumeThread({
          threadId,
          providerThread: {
            ...providerThread,
            nativeThreadRef:
              providerThread.nativeThreadRef === null
                ? null
                : { ...providerThread.nativeThreadRef, nativeId: "mock-session-2" },
          },
          modelSelection,
          runtimePolicy,
        });
        assert.equal(resumedThread.nativeThreadRef?.nativeId, "mock-session-2");
        const recorded = (yield* acpRuntime!.request("_test/methods", {})) as {
          readonly methods: ReadonlyArray<string>;
        };
        assert.include(recorded.methods, "session/resume");
        assert.notInclude(
          recorded.methods,
          "session/load",
          "preferResumeSession must use session/resume when both load and resume exist",
        );
      }).pipe(Effect.provide(layerTest), Effect.scoped),
  );

  it.live(
    "quarantines unflagged session/load replay chunks so they never populate wakeBuffer or offer a continuation run",
    () =>
      Effect.gen(function* () {
        const childProcessSpawner = yield* ChildProcessSpawner.ChildProcessSpawner;
        const fs = yield* FileSystem.FileSystem;
        const crypto = yield* SecureRandom.SecureRandom;
        const dir = yield* fs.makeTempDirectoryScoped({ prefix: "goat-acp-load-quarantine-" });
        const fixturePath = yield* writeReplayLeakV1Fixture(dir);
        let acpRuntime: AcpSessionRuntime.AcpSessionRuntime["Service"] | undefined;
        const offers: Array<ProviderContinuationRequests.ProviderContinuationRequest> = [];
        const instanceId = ProviderInstanceId.make("acp-load-quarantine-test");
        const adapter = yield* makeAcpAdapterV2({
          instanceId,
          selfInvocation: yield* resolveSelfInvocation(),
          continuationRequests: {
            offer: (request) =>
              Effect.sync(() => {
                offers.push(request);
              }),
          },
          flavor: {
            driver: ACP_TEST_DRIVER,
            capabilities: AcpProviderCapabilitiesV2,
            enablePostSettleContinuation: true,
            makeRuntime: (input) =>
              AcpSessionRuntime.make({
                ...input,
                spawn: {
                  command: process.execPath,
                  args: [fixturePath],
                  cwd: input.cwd,
                  env: { TEST_ADVERTISE_RESUME: "0" },
                },
              }).pipe(
                Effect.provideService(ChildProcessSpawner.ChildProcessSpawner, childProcessSpawner),
                Effect.provideService(SecureRandom.SecureRandom, crypto),
                Effect.tap((runtime) =>
                  Effect.sync(() => {
                    acpRuntime = runtime;
                  }),
                ),
              ),
          },
        });
        const runtimePolicy = ProviderAdapter.ProviderAdapterV2RuntimePolicy.make({
          runtimeMode: "full-access",
          interactionMode: "default",
          cwd: process.cwd(),
        });
        const threadId = ThreadId.make("thread-acp-load-quarantine");
        const modelSelection = { instanceId, model: "default" } as const;
        const session = yield* adapter.openSession({
          threadId,
          providerSessionId: ProviderSessionId.make("provider-session-load-quarantine"),
          modelSelection,
          runtimePolicy,
        });
        const providerThread = yield* session.ensureThread({
          threadId,
          modelSelection,
          runtimePolicy,
        });

        // Loading a persisted session replays unflagged historical chunks.
        const loadedThread = yield* session.resumeThread({
          threadId,
          providerThread: {
            ...providerThread,
            nativeThreadRef:
              providerThread.nativeThreadRef === null
                ? null
                : { ...providerThread.nativeThreadRef, nativeId: "mock-session-2" },
          },
          modelSelection,
          runtimePolicy,
        });
        const recorded = (yield* acpRuntime!.request("_test/methods", {})) as {
          readonly methods: ReadonlyArray<string>;
        };
        assert.include(recorded.methods, "session/load");

        assert.lengthOf(
          offers,
          0,
          "unflagged session/load replay must never trigger a post-settle continuation wake",
        );

        const emittedTexts: Array<string> = [];
        let updatedProviderThread:
          | Extract<
              ProviderAdapter.ProviderAdapterV2Event,
              { type: "provider_thread.updated" }
            >["providerThread"]
          | undefined;
        const collector = yield* session.events.pipe(
          Stream.tap((event) =>
            Effect.sync(() => {
              if (
                event.type === "turn_item.updated" &&
                event.turnItem.type === "assistant_message"
              ) {
                emittedTexts.push(event.turnItem.text);
              }
              if (event.type === "provider_thread.updated") {
                updatedProviderThread = event.providerThread;
              }
            }),
          ),
          Stream.takeUntil((event) => event.type === "turn.terminal"),
          Stream.runDrain,
          Effect.forkScoped,
        );
        yield* session.startTurn(
          makeTurnInput({
            threadId,
            providerThread: loadedThread,
            instanceId,
            modelSelection,
            runtimePolicy,
            now: yield* DateTime.now,
            ordinal: 1,
          }),
        );
        yield* Fiber.join(collector);
        assert.equal(updatedProviderThread?.contextUsage?.usedTokens, 1234);
        assert.equal(updatedProviderThread?.nativeMetadata?.title, "Loaded Title");
        assert.isTrue(emittedTexts.some((text) => text.includes("LIVE_TURN_ANSWER")));
        assert.isFalse(
          emittedTexts.some((text) => text.includes("HISTORICAL_TURN_1_REPLAY_CHUNK")),
          `historical replay leaked into live turn: ${JSON.stringify(emittedTexts)}`,
        );
      }).pipe(Effect.provide(layerTest), Effect.scoped),
  );

  it.live(
    "suppresses late unflagged replay chunks emitted after provisional replay_idle so none leak into the next session/prompt turn",
    () =>
      Effect.gen(function* () {
        const childProcessSpawner = yield* ChildProcessSpawner.ChildProcessSpawner;
        const fs = yield* FileSystem.FileSystem;
        const crypto = yield* SecureRandom.SecureRandom;
        const dir = yield* fs.makeTempDirectoryScoped({ prefix: "goat-acp-provisional-leak-" });
        const fixturePath = yield* writeReplayLeakV1Fixture(dir);
        let acpRuntime: AcpSessionRuntime.AcpSessionRuntime["Service"] | undefined;
        const offers: Array<ProviderContinuationRequests.ProviderContinuationRequest> = [];
        const postSettleOffer =
          yield* Deferred.make<ProviderContinuationRequests.ProviderContinuationRequest>();
        const lateReplayObserved = yield* Deferred.make<void>();
        const instanceId = ProviderInstanceId.make("acp-provisional-leak-test");
        const adapter = yield* makeAcpAdapterV2({
          instanceId,
          selfInvocation: yield* resolveSelfInvocation(),
          continuationRequests: {
            offer: (request) =>
              Effect.sync(() => {
                offers.push(request);
              }).pipe(
                Effect.andThen(Deferred.succeed(postSettleOffer, request).pipe(Effect.asVoid)),
              ),
          },
          flavor: {
            driver: ACP_TEST_DRIVER,
            capabilities: AcpProviderCapabilitiesV2,
            enablePostSettleContinuation: true,
            makeRuntime: (input) =>
              AcpSessionRuntime.make({
                ...input,
                sessionLoadReplayIdleReadiness: true,
                sessionLoadReplayIdleGap: "50 millis",
                spawn: {
                  command: process.execPath,
                  args: [fixturePath],
                  cwd: input.cwd,
                  env: { TEST_ADVERTISE_RESUME: "0", TEST_HOLD_LOAD: "1" },
                },
              }).pipe(
                Effect.provideService(ChildProcessSpawner.ChildProcessSpawner, childProcessSpawner),
                Effect.provideService(SecureRandom.SecureRandom, crypto),
                Effect.map((runtime) => {
                  acpRuntime = runtime;
                  return {
                    ...runtime,
                    handleSessionUpdate: (
                      handler: Parameters<typeof runtime.handleSessionUpdate>[0],
                    ) =>
                      runtime.handleSessionUpdate((notification) =>
                        handler(notification).pipe(
                          Effect.tap(() =>
                            notification.update.sessionUpdate === "agent_message_chunk" &&
                            notification.update.content.type === "text" &&
                            notification.update.content.text === "LATE_PROVISIONAL_REPLAY_LEAK"
                              ? Deferred.succeed(lateReplayObserved, undefined).pipe(Effect.asVoid)
                              : Effect.void,
                          ),
                        ),
                      ),
                  };
                }),
              ),
          },
        });
        const runtimePolicy = ProviderAdapter.ProviderAdapterV2RuntimePolicy.make({
          runtimeMode: "full-access",
          interactionMode: "default",
          cwd: process.cwd(),
        });
        const threadId = ThreadId.make("thread-acp-provisional-leak");
        const modelSelection = { instanceId, model: "default" } as const;
        // Opens session via session/load, hits replay_idle (provisional: true) while load stays in flight.
        const session = yield* adapter.openSession({
          threadId,
          providerSessionId: ProviderSessionId.make("provider-session-provisional-leak"),
          modelSelection,
          runtimePolicy,
          initialNativeThreadId: "mock-session-1",
        });
        const providerThread = yield* session.ensureThread({
          threadId,
          modelSelection,
          runtimePolicy,
        });
        assert.equal(providerThread.contextUsage?.usedTokens, 1234);

        // While session/load is still in flight after replay_idle, late replay chunks arrive.
        yield* acpRuntime!.request("_test/emit-late-replay", {});
        yield* Deferred.await(lateReplayObserved);
        assert.lengthOf(
          offers,
          0,
          "late replay chunks after replay_idle must never trigger a continuation wake",
        );

        const emittedTexts: Array<string> = [];
        const collector = yield* session.events.pipe(
          Stream.tap((event) =>
            Effect.sync(() => {
              if (
                event.type === "turn_item.updated" &&
                event.turnItem.type === "assistant_message"
              ) {
                emittedTexts.push(event.turnItem.text);
              }
            }),
          ),
          Stream.takeUntil((event) => event.type === "turn.terminal"),
          Stream.runDrain,
          Effect.forkScoped,
        );
        yield* session.startTurn(
          makeTurnInput({
            threadId,
            providerThread,
            instanceId,
            modelSelection,
            runtimePolicy,
            now: yield* DateTime.now,
            ordinal: 1,
          }),
        );
        yield* Fiber.join(collector);
        assert.isTrue(emittedTexts.some((text) => text.includes("LIVE_TURN_ANSWER")));
        assert.isFalse(
          emittedTexts.some(
            (text) =>
              text.includes("HISTORICAL_TURN_1_REPLAY_CHUNK") ||
              text.includes("LATE_PROVISIONAL_REPLAY_LEAK"),
          ),
          `provisional session/load replay leaked into live prompt turn: ${JSON.stringify(emittedTexts)}`,
        );

        // Once a prompt has run after provisional replay_idle, subsequent post-settle output
        // must still be delivered even if the real session/load RPC response is still pending.
        yield* acpRuntime!.request("_test/emit-post-settle-wake", {});
        const wakeOffer = yield* Deferred.await(postSettleOffer);
        assert.equal(wakeOffer.providerThreadId, providerThread.id);
        assert.lengthOf(offers, 1);

        yield* acpRuntime!.request("_test/release-load", {});
      }).pipe(Effect.provide(layerTest), Effect.scoped),
  );
});
