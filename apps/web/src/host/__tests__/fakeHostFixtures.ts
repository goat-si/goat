import type { ServerProviderEntry } from "../../providers/wire.ts";
import { demoProviderEntries } from "../fakeProviders.ts";
import type { ClientRequestCommandBody } from "@goat2/client";
import { tick } from "../client.test-utils.ts";
import { demoWorld } from "../demoWorld.ts";
import { FakeHost, type FakeOptions } from "../fakeHost.ts";
import type { CommandResult, HostFrame, ThreadCard } from "../wire.ts";

export function recordHost(host: FakeHost) {
  const frames: HostFrame[] = [];
  host.onFrame((frame) => frames.push(frame));
  const result = (reqId: string) =>
    frames.find((f): f is CommandResult => f.type === "command_result" && f.reqId === reqId);

  // Batched sends share a tick. Only command waits for an individual reply.
  const send = (reqId: string, body: ClientRequestCommandBody, clientRequestId = reqId) =>
    host.send({ ...body, reqId, clientRequestId });
  let n = 0;
  const command = async (body: ClientRequestCommandBody, clientRequestId?: string) => {
    const reqId = `r${++n}`;
    send(reqId, body, clientRequestId ?? `c${n}`);
    await tick();
    return result(reqId)!;
  };
  return { host, frames, result, send, command };
}

export async function openCommandHost(options: FakeOptions = {}, world = demoWorld()) {
  const recorder = recordHost(new FakeHost(world, { runStepMs: 60_000, ...options }));
  await tick();
  return recorder;
}

export function handoffEntries(): ServerProviderEntry[] {
  return demoProviderEntries("2026-12-01T00:00:00Z").map((entry) => {
    const { message: _drop, ...probeRest } = entry.probe;
    return {
      ...entry,
      capabilities: {
        ...entry.capabilities,
        sessions: {
          ...entry.capabilities.sessions,
          supportsProviderSwitchingViaHandoff: true,
        },
      },
      ...(entry.instanceId === "claudeAgent"
        ? {
            probe: {
              ...probeRest,
              status: "ready" as const,
              auth: { status: "authenticated" as const },
            },
          }
        : {}),
    };
  });
}

export function threadCard(id: string, title: string, patch: Partial<ThreadCard> = {}): ThreadCard {
  return {
    id,
    kind: "user",
    title,
    projectId: null,
    botId: null,
    parent: null,
    engine: {
      providerInstanceId: "codex",
      modelSelection: { instanceId: "codex", model: "gpt-6.1-sol" },
      runtimeMode: "full-access",
      cwd: "/tmp/demo",
    },
    engineRef: null,
    status: "idle",
    needsYou: null,
    latestAnswerExcerpt: "",
    children: { running: 0, total: 0 },
    followUpMode: "steer",
    archivedAt: null,
    updatedAt: "2026-12-01T00:00:01Z",
    epoch: "e1",
    appliedSeq: 1,
    cardSeq: 1,
    ...patch,
  };
}

export function startedCard(patch: Partial<ThreadCard> = {}): ThreadCard {
  return threadCard("t-started", "Started thread", {
    engineRef: { driver: "codex", id: "sess-1" },
    latestAnswerExcerpt: "Finished initial step.",
    latestRunCompletedAt: "2026-12-01T00:00:00Z",
    appliedSeq: 2,
    cardSeq: 2,
    ...patch,
  });
}

export function parityCard(id: string, patch: Partial<ThreadCard> = {}): ThreadCard {
  return threadCard(id, `Thread ${id}`, {
    engine: {
      providerInstanceId: "codex",
      modelSelection: { instanceId: "codex", model: "gpt-5" },
      runtimeMode: "full-access",
      cwd: "/repo",
    },
    updatedAt: "2026-12-01T10:00:00.000Z",
    appliedSeq: 0,
    ...patch,
  });
}

const makeProvider = (id: string, label: string, modelId: string, modelLabel: string) => ({
  instanceId: id,
  label,
  driver: id,
  kind: "builtin",
  enabled: true,
  models: [{ id: modelId, label: modelLabel, supportsReasoning: true, defaultReasoningEffort: "high" }],
  status: { instanceId: id, driver: id, label, state: "ready", auth: { status: "authenticated" }, quota: null, checkedAt: "2026-12-01T00:00:00Z", models: [] },
});

export const parityProviders = () => [
  makeProvider("claudeAgent", "Claude Agent", "claude-opus-4-6", "Claude Opus 4.6"),
  makeProvider("codex", "Codex", "gpt-5", "GPT-5"),
] as unknown as ServerProviderEntry[];
