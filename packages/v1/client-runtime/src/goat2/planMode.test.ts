import { expect, it } from "@effect/vitest";
import { CommandId, ProjectId, ProviderInstanceId, ThreadId } from "@goat/contracts";
import type { ProviderCapabilities, ServerProviderEntry } from "@goat2/contracts-rs";
import { Effect, Stream } from "effect";
import { dispatchGoat2Command, launchGoat2Thread } from "./commandMethod.ts";
import { subscribeGoat2ProviderUpdates, toV1ServerProvider } from "./providersConfig.ts";
import { makeHostDouble } from "./testing/hostDouble.ts";
import { recordGoat2ThreadCardMeta } from "./threadRegistry.ts";
import { makeGoat2Wire } from "./wire.ts";

const provider: ServerProviderEntry = {
  instanceId: "codex", driver: "codex", enabled: true, showInteractionModeToggle: true,
  capabilities: {} as ProviderCapabilities,
  probe: { installed: true, version: "1", status: "ready", auth: { status: "authenticated" }, models: [], checkedAt: "2026-12-01T12:00:00Z" },
};
const selection = { instanceId: ProviderInstanceId.make("codex"), model: "gpt-5" };
const threadId = ThreadId.make("thread-1");
const projectId = ProjectId.make("project-1");
const input = { projectId, title: "Plan", modelSelection: selection, runtimeMode: "full-access" as const, interactionMode: "plan" as const };

it("forwards provider Plan support to mobile", () => {
  expect(toV1ServerProvider(provider).showInteractionModeToggle).toBe(true);
  const { showInteractionModeToggle: _ignored, ...olderProvider } = provider;
  expect(toV1ServerProvider(olderProvider).showInteractionModeToggle).toBe(false);
});

it("sends PM start and switch modes through the real adapter", async () => {
  const host = makeHostDouble({
    subscriptions: { subscribe_providers: [{ type: "providers", providers: [provider] }] },
    command: () => ({ type: "command_result", ok: true, value: { threadId: "host-thread" } }),
  });
  const result = await Effect.runPromise(Effect.scoped(Effect.gen(function* () {
    const wire = yield* makeGoat2Wire(host.socket);
    yield* Stream.runHead(subscribeGoat2ProviderUpdates(wire));
    recordGoat2ThreadCardMeta(wire, { threadId, appliedSeq: 1, cwd: "/repo", projectId, providerInstanceId: "codex" });
    yield* dispatchGoat2Command(wire, { ...input, createdBy: "user", creationSource: "mobile", type: "thread.create", commandId: CommandId.make("create"), threadId, branch: null, worktreePath: null });
    const launch = yield* launchGoat2Thread(wire, { ...input, commandId: CommandId.make("launch"), workspaceStrategy: { type: "root" } });
    yield* dispatchGoat2Command(wire, { type: "thread.interaction-mode.set", commandId: CommandId.make("switch-plan"), threadId, interactionMode: "plan" });
    yield* dispatchGoat2Command(wire, { type: "thread.interaction-mode.set", commandId: CommandId.make("switch-default"), threadId, interactionMode: "default" });
    return launch;
  })));
  expect(result.projection.thread.interactionMode).toBe("plan");
  expect(host.sent.filter((f) => "clientRequestId" in f)).toEqual([
    expect.objectContaining({ type: "start_thread", clientRequestId: "create", interactionMode: "plan" }),
    expect.objectContaining({ type: "start_thread", clientRequestId: "launch", interactionMode: "plan" }),
    expect.objectContaining({ type: "change_thread", clientRequestId: "switch-plan", threadId, interactionMode: "plan" }),
    expect.objectContaining({ type: "change_thread", clientRequestId: "switch-default", threadId, interactionMode: "default" }),
  ]);
});

it("refuses switching on an older or unsupported provider before sending", async () => {
  for (const advertised of [undefined, false]) {
    const { showInteractionModeToggle: _ignored, ...olderProvider } = provider;
    const host = makeHostDouble({ subscriptions: { subscribe_providers: [{ type: "providers", providers: [advertised === false ? { ...olderProvider, showInteractionModeToggle: false } : olderProvider] }] } });
    const error = await Effect.runPromise(Effect.scoped(Effect.gen(function* () {
      const wire = yield* makeGoat2Wire(host.socket);
      yield* Stream.runHead(subscribeGoat2ProviderUpdates(wire));
      recordGoat2ThreadCardMeta(wire, { threadId, appliedSeq: 1, cwd: "/repo", projectId, providerInstanceId: "codex" });
      const create = yield* Effect.flip(dispatchGoat2Command(wire, { ...input, createdBy: "user", creationSource: "mobile", type: "thread.create", commandId: CommandId.make("create"), threadId, branch: null, worktreePath: null }));
      const launch = yield* Effect.flip(launchGoat2Thread(wire, { ...input, commandId: CommandId.make("launch"), workspaceStrategy: { type: "root" } }));
      const change = yield* Effect.flip(dispatchGoat2Command(wire, { type: "thread.interaction-mode.set", commandId: CommandId.make("switch"), threadId, interactionMode: "plan" }));
      return [create, launch, change];
    })));
    for (const refusal of error) expect(String(refusal)).toContain("not supported");
    expect(host.sent.filter((f) => "clientRequestId" in f)).toHaveLength(0);
  }
});

it("surfaces the PM host's feature-disabled refusal", async () => {
  const host = makeHostDouble({
    subscriptions: { subscribe_providers: [{ type: "providers", providers: [provider] }] },
    command: () => ({ type: "command_result", ok: false, error: { code: "failed_precondition", reason: "not_allowed", message: "interaction mode is not enabled", retryable: false } }),
  });
  const error = await Effect.runPromise(Effect.scoped(Effect.gen(function* () {
    const wire = yield* makeGoat2Wire(host.socket);
    yield* Stream.runHead(subscribeGoat2ProviderUpdates(wire));
    return yield* Effect.flip(launchGoat2Thread(wire, { ...input, commandId: CommandId.make("launch-refused"), workspaceStrategy: { type: "root" } }));
  })));
  expect(String(error)).toContain("interaction mode is not enabled");
});
