import * as NodeCrypto from "@effect/platform-node/NodeCrypto";
import { assert, describe, it } from "@effect/vitest";
import {
  NodeId,
  PlanId,
  ProviderDriverKind,
  ProviderThreadId,
  ProviderTurnId,
  RunId,
  ThreadId,
  type OrchestrationV2ProviderThread,
  type ServerProviderModel,
} from "@goat/contracts";
import * as IdAllocator from "@goat/provider-core/server/IdAllocator";
import type { ProviderAdapterV2Event } from "@goat/provider-core/server/ProviderAdapter";
import * as DateTime from "effect/DateTime";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";

import { buildClaudeCapabilitiesProbeQueryOptions } from "../../provider/ClaudeProvider.ts";
import {
  recordCodexAutoReviewDenial,
  resolveCodexCommandDeclinedOutput,
} from "./CodexAutoReview.ts";
import {
  buildCodexAssistantArtifacts,
  buildCodexProposedPlanArtifacts,
} from "./CodexAssistantArtifacts.ts";
import { makeCodexMcpStartup } from "./CodexMcpStartup.ts";
import { codexThreadRuntimeParams } from "./CodexThreadRuntimeParams.ts";
import { codexReasoningEffort } from "./CodexTurnStartParams.ts";
import { startsAwaitedClaudeBackgroundTask } from "./ClaudeBackgroundTasks.ts";
import { withClaudeFolderTrust } from "./ClaudeInterruptedResume.ts";
import { claudeFileChangeText } from "./ClaudeToolFrames.ts";
import type { ActiveCodexTurnContext } from "./CodexAdapterV2.ts";

const allocatorLayer = IdAllocator.layer.pipe(Layer.provide(NodeCrypto.layer));

describe("Claude and Codex upstream chase regressions", () => {
  it("keeps leading-dot and multi-duration sleep timers awaited in Claude", () => {
    assert.isTrue(
      startsAwaitedClaudeBackgroundTask(
        { taskId: "t1", kind: "command", command: "sleep .5 && echo done" },
        undefined,
      ),
    );
    assert.isTrue(
      startsAwaitedClaudeBackgroundTask(
        { taskId: "t2", kind: "command", command: "sleep 1m 30s; date" },
        undefined,
      ),
    );
    assert.isFalse(
      startsAwaitedClaudeBackgroundTask(
        { taskId: "t3", kind: "command", command: "sleep 5 && npm run dev" },
        undefined,
      ),
    );
  });

  it("quotes tabs in Claude tool diff filenames", () => {
    const patch = claudeFileChangeText({
      type: "structured_tool_use_result",
      value: {
        type: "update",
        filePath: "src/with\ttab.ts",
        structuredPatch: [
          { oldStart: 1, oldLines: 1, newStart: 1, newLines: 1, lines: ["-old", "+new"] },
        ],
      },
    });
    assert.include(patch, '"src/with\\ttab.ts"');
  });

  it("leaves project folders untrusted below Full access in Claude", () => {
    const restricted = withClaudeFolderTrust(
      { permissionMode: "default", env: { HOME: "/tmp" } as NodeJS.ProcessEnv },
      { PATH: "/usr/bin" },
    );
    assert.equal(restricted.env?.CLAUDE_CODE_IGNORE_PERSISTED_TRUST, "1");

    const fullAccess = withClaudeFolderTrust(
      { permissionMode: "bypassPermissions", env: { HOME: "/tmp" } as NodeJS.ProcessEnv },
      { PATH: "/usr/bin" },
    );
    assert.isUndefined(fullAccess.env?.CLAUDE_CODE_IGNORE_PERSISTED_TRUST);

    const probe = buildClaudeCapabilitiesProbeQueryOptions({
      executablePath: "/usr/bin/claude",
      abortController: new AbortController(),
      cwd: undefined,
      environment: { PATH: "/usr/bin" },
      managedMcpConfig: false,
    });
    assert.equal(probe.env?.CLAUDE_CODE_IGNORE_PERSISTED_TRUST, "1");
  });

  it("resolves Codex catalog default reasoning effort when none is selected", () => {
    const models = [
      {
        slug: "gpt-test",
        name: "GPT Test",
        isCustom: false,
        capabilities: {
          optionDescriptors: [
            {
              id: "reasoningEffort",
              label: "Reasoning effort",
              type: "select",
              currentValue: "high",
              options: [{ value: "high", label: "High" }],
            },
          ],
        },
      },
    ] as unknown as ReadonlyArray<ServerProviderModel>;
    const effort = codexReasoningEffort(models, {
      model: "gpt-test",
    });
    assert.equal(effort, "high");
    const runtime = codexThreadRuntimeParams({
      mcpSession: undefined,
      modelSelection: { model: "gpt-test" },
      reasoningEffort: effort,
    });
    assert.equal(runtime.config.model_reasoning_effort, "high");
  });

  it("attaches Codex auto-review denial rationale to declined command items", () => {
    const context: { autoReviewDenials?: Map<string, string> } = {};
    recordCodexAutoReviewDenial(context, {
      turnId: "turn-1",
      targetItemId: "cmd-1",
      review: { status: "denied", rationale: "Touches production secrets" },
    } as never);
    assert.deepEqual(
      resolveCodexCommandDeclinedOutput(context, {
        id: "cmd-1",
        status: "declined",
        aggregatedOutput: null,
      }),
      {
        declined: true,
        output: "Auto-review denied this command: Touches production secrets",
      },
    );
  });

  it.effect("marks interrupted Codex replies and proposed plans as interrupted", () =>
    Effect.gen(function* () {
      const allocator = yield* IdAllocator.IdAllocatorV2;
      const now = DateTime.makeUnsafe("2026-12-01T00:00:00Z");
      const context = {
        projectionThreadId: ThreadId.make("thread-1"),
        projectionRunId: RunId.make("run-1"),
        itemParentNodeId: NodeId.make("node-root"),
        rootNodeId: NodeId.make("node-root"),
        providerThread: {
          id: ProviderThreadId.make("pt-1"),
        } as OrchestrationV2ProviderThread,
        providerTurnId: ProviderTurnId.make("turn-1"),
        messagePhases: new Map(),
        asyncMessageIds: new Set<string>(),
      };
      const assistant = buildCodexAssistantArtifacts(
        allocator,
        context,
        { id: "msg-1", text: "partial", interrupted: true },
        true,
        0,
        now,
        now,
      );
      assert.equal(assistant.node.status, "interrupted");
      assert.equal(assistant.turnItem.status, "interrupted");

      const plan = buildCodexProposedPlanArtifacts(allocator, {
        context,
        nativeItemId: "plan-1",
        planId: PlanId.make("plan-1"),
        ordinal: 1,
        startedAt: now,
        updatedAt: now,
        status: "active",
        markdown: "# Partial",
        completed: false,
        interrupted: true,
      });
      assert.equal(plan.node.status, "interrupted");
      assert.equal(plan.turnItem.status, "interrupted");
      assert.equal(plan.turnItem.streaming, false);
    }).pipe(Effect.provide(allocatorLayer)),
  );

  it.effect("reports a failing Codex MCP server once per thread until it becomes ready", () =>
    Effect.gen(function* () {
      const allocator = yield* IdAllocator.IdAllocatorV2;
      const now = DateTime.makeUnsafe("2026-12-01T00:00:00Z");
      const emitted: Array<ProviderAdapterV2Event> = [];
      const shown = new Map<string, Map<string, string>>();
      const context = {
        projectionThreadId: ThreadId.make("thread-1"),
        projectionRunId: RunId.make("run-1"),
        providerNodeId: NodeId.make("node-root"),
        providerThread: {
          id: ProviderThreadId.make("pt-1"),
          nativeThreadRef: {
            driver: ProviderDriverKind.make("codex"),
            nativeId: "native-1",
            strength: "strong",
          },
        },
        providerTurnId: ProviderTurnId.make("turn-1"),
      } as unknown as ActiveCodexTurnContext;

      const makeSessionStartup = () =>
        makeCodexMcpStartup({
          deriveId: allocator.derive.turnItemFromProviderItem,
          resolveItemPosition: () => Effect.succeed({ ordinal: 0, startedAt: now }),
          findActiveTurn: () => Effect.succeed(context),
          emitProviderEvent: (event) => Effect.sync(() => void emitted.push(event)),
          shown,
        });

      const first = makeSessionStartup();
      yield* first.handle({
        threadId: "native-1",
        name: "broken",
        status: "failed",
        error: "boom",
      } as never);
      assert.equal(emitted.length, 1);

      const second = makeSessionStartup();
      yield* second.handle({
        threadId: "native-1",
        name: "broken",
        status: "failed",
        error: "boom",
      } as never);
      assert.equal(emitted.length, 1);

      yield* second.handle({
        threadId: "native-1",
        name: "broken",
        status: "ready",
      } as never);
      yield* second.handle({
        threadId: "native-1",
        name: "broken",
        status: "failed",
        error: "boom",
      } as never);
      assert.equal(emitted.length, 2);
    }).pipe(Effect.provide(allocatorLayer)),
  );
});
