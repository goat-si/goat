// C5-12 stop_agents in the demo host: a thread target stops only the run the client saw, holds that child's queue
// like stop_thread (no cascade to its own children), a native target is unsupported, anything else not_running.
import { expect, it } from "vitest";
import { demoWorld } from "./demoWorld.ts";
import { blankCard, FakeHost, line } from "./fakeHost.ts";
import type { ClientFrame, CommandResult, HostFrame } from "./wire.ts";

type StopAgents = Extract<ClientFrame, { type: "stop_agents" }>;
type Target = StopAgents["targets"][number];
const PARENT = "t-reviewer";
const CHILD = "t-fix-empty"; // a running child of t-reviewer (run-f1) in the demo world

function setup(world = demoWorld()) {
  const host = new FakeHost(world, { runStepMs: 60_000 });
  const frames: HostFrame[] = [];
  host.onFrame((frame) => frames.push(frame));
  let n = 0;
  const command = async (body: Record<string, unknown>, key?: string): Promise<CommandResult> => {
    const reqId = `r${++n}`;
    host.send({ ...body, reqId, clientRequestId: key ?? `c${n}` } as unknown as ClientFrame);
    await new Promise((resolve) => setTimeout(resolve, 0));
    return frames.find((f): f is CommandResult => f.type === "command_result" && f.reqId === reqId)!;
  };
  const stop = (targets: Target[], key?: string) => command({ type: "stop_agents", threadId: PARENT, targets }, key);
  const active = (threadId: string) => {
    let run: string | null = null;
    for (const l of host.world.threads[threadId]!.lines) {
      if (l.type === "run.started") run = l.runId;
      if (l.type === "run.finished" && l.runId === run) run = null;
    }
    return run;
  };
  return { host, command, stop, active };
}

it("stops the child's run the client saw and reports it, then a retry reports the current state", async () => {
  const { host, stop, active } = setup();
  await new Promise((resolve) => setTimeout(resolve, 0));
  const target: Target = { kind: "thread", threadId: CHILD, expectedRunId: "run-f1" };
  const res = await stop([target], "key");
  expect(res.ok).toBe(true);
  expect(res.value?.stopAgents).toEqual([{ target, status: "stopped", runId: "run-f1" }]);
  expect(active(CHILD)).toBeNull();
  const finished = host.world.threads[CHILD]!.lines.filter((l) => l.type === "run.finished");
  expect(finished).toMatchObject([{ runId: "run-f1", outcome: "interrupted" }]);
  // Same key and arguments: run again, not replayed.
  const retry = await stop([target], "key");
  expect(retry.value?.stopAgents).toEqual([{ target, status: "not_running" }]);
  expect(retry.value?.deduped).toBeUndefined();
  // Same key, other arguments: refused.
  const other = await stop([{ ...target, expectedRunId: "run-other" }], "key");
  expect(other.error?.reason).toBe("idempotency_conflict");
  host.close();
});

it("answers not_running for a run other than expectedRunId and leaves that run going", async () => {
  const { host, stop, active } = setup();
  await new Promise((resolve) => setTimeout(resolve, 0));
  const target: Target = { kind: "thread", threadId: CHILD, expectedRunId: "run-from-an-old-snapshot" };
  const res = await stop([target]);
  expect(res.value?.stopAgents).toEqual([{ target, status: "not_running" }]);
  expect(active(CHILD)).toBe("run-f1");
  expect(host.world.threads[CHILD]!.lines.some((l) => l.type === "run.finished")).toBe(false);
  host.close();
});

it("answers unsupported for a native subagent and failed for a thread that is not this thread's child", async () => {
  const { host, stop, active } = setup();
  await new Promise((resolve) => setTimeout(resolve, 0));
  const native: Target = { kind: "native", driver: "claudeAgent", subagentId: "task-1", expectedRunId: "run-r" };
  const stranger: Target = { kind: "thread", threadId: "t-copy", expectedRunId: "run-x" };
  const missing: Target = { kind: "thread", threadId: "t-gone", expectedRunId: "run-x" };
  const res = await stop([native, stranger, missing]);
  expect(res.ok).toBe(true);
  expect(res.value?.stopAgents).toEqual([
    { target: native, status: "unsupported" },
    { target: stranger, status: "failed" },
    { target: missing, status: "failed" },
  ]);
  expect(active(CHILD)).toBe("run-f1");
  host.close();
});

it("holds the stopped child's queue until resume_queue (P3-A)", async () => {
  const { host, command, stop, active } = setup();
  await new Promise((resolve) => setTimeout(resolve, 0));
  const sent = await command({ type: "send_input", threadId: CHILD, text: "then this", mode: "followup" });
  const inputId = sent.value!.inputId!;
  const res = await stop([{ kind: "thread", threadId: CHILD, expectedRunId: "run-f1" }]);
  expect(res.value?.stopAgents?.[0]).toMatchObject({ status: "stopped", runId: "run-f1" });
  await new Promise((resolve) => setTimeout(resolve, 20));
  expect(active(CHILD)).toBeNull();
  const starts = () => host.world.threads[CHILD]!.lines.filter((l) => l.type === "run.started" && l.inputIds.includes(inputId));
  expect(starts()).toHaveLength(0);
  expect((await command({ type: "resume_queue", threadId: CHILD })).ok).toBe(true);
  expect(starts()).toHaveLength(1);
  expect(active(CHILD)).not.toBeNull();
  host.close();
});

it("does not stop the stopped child's own children", async () => {
  const world = demoWorld();
  const at = "2026-11-28T06:40:00.000Z";
  const card = { ...blankCard("t-grandchild", "worker", "Grandchild", at, { botId: null, parent: { threadId: CHILD, byItemId: "f1-2" }, model: "m", cwd: "~" }), status: "running" as const };
  world.threads[card.id] = { card, lines: [
    line(1, at, { type: "thread.created", kind: card.kind, title: card.title, projectId: null, botId: null, parent: card.parent, engine: card.engine, followUpMode: card.followUpMode }),
    line(2, at, { type: "run.started", runId: "run-g1", inputIds: [], generation: 1, engineRef: null }),
  ] };
  const { host, stop, active } = setup(world);
  await new Promise((resolve) => setTimeout(resolve, 0));
  const res = await stop([{ kind: "thread", threadId: CHILD, expectedRunId: "run-f1" }]);
  expect(res.value?.stopAgents).toHaveLength(1);
  expect(active(CHILD)).toBeNull();
  expect(active("t-grandchild")).toBe("run-g1");
  host.close();
});
