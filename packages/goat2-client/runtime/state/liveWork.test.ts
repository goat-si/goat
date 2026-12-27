import type { LiveWorkItem, LogLine, ThreadLiveWork, TurnItem } from "@goat2/contracts-rs";
import { describe, expect, it } from "vitest";

import { liveWorkStopTarget, liveWorkTasks, runningWithLiveWork, threadWorkflows } from "./liveWork.ts";

const at = (second: number) => `2026-12-27T10:00:${String(second).padStart(2, "0")}Z`;
const workflow = { taskId: "task", workflowName: "Review", status: "running", phases: [], agents: [], unphasedCounts: { total: 0, queued: 0, running: 0, completed: 0, failed: 0 } };
const work = (taskId: string, extra: Partial<LiveWorkItem> = {}): LiveWorkItem => ({
  taskId, kind: "subagent", driver: "claudeAgent", status: "running", startedAt: at(0), updatedAt: at(5), ...extra,
});
const live = (...items: LiveWorkItem[]): ThreadLiveWork => ({ revision: 1, items, total: items.length });
const row = (id: string, subagentId: string, extra: object = {}): TurnItem => ({
  id, threadId: "t", runId: "r1", providerThreadId: null, providerTurnId: "turn", nativeItemRef: null, parentItemId: null, ordinal: 3,
  status: "running", title: "From the call", startedAt: at(0), completedAt: null, updatedAt: at(1), type: "subagent", subagentId,
  origin: "provider_native", driver: "claudeAgent", providerInstanceId: "claude-2", childThreadId: null, prompt: "export const meta", result: null, ...extra,
}) as TurnItem;
const ended = (item: TurnItem): LogLine => ({ type: "item.completed", seq: 9, at: item.updatedAt, runId: item.runId, item }) as unknown as LogLine;

describe("runningWithLiveWork", () => {
  it("returns the same object when nothing runs, so no row is projected again", () => {
    const running = { a: row("a", "s") };
    expect(runningWithLiveWork({ threadId: "t", running, liveWork: null, lines: [] })).toBe(running);
  });

  it("gives work whose run ended a row again", () => {
    const merged = runningWithLiveWork({ threadId: "t", running: {}, liveWork: live(work("s", { itemId: "call-1", runId: "r1", title: "Explore" })), lines: [] });
    expect(merged["call-1"]).toMatchObject({ id: "call-1", runId: "r1", status: "running", title: "Explore", type: "subagent", subagentId: "s", startedAt: at(0) });
  });

  it("updates the row the call already has and keeps its place, script and account", () => {
    const merged = runningWithLiveWork({
      threadId: "t", running: { "call-1": row("call-1", "s") },
      liveWork: live(work("s", { itemId: "call-1", kind: "workflow", status: "waiting", workflow })), lines: [],
    });
    expect(Object.keys(merged)).toEqual(["call-1"]);
    expect(merged["call-1"]).toMatchObject({ status: "waiting", title: "Review", ordinal: 3, providerInstanceId: "claude-2", prompt: "export const meta", workflow });
  });

  it("draws no second row for work whose end is stored, but follows work that goes on after its stored item", () => {
    const list = live(work("s", { itemId: "call-1" }));
    const done = ended(row("call-1", "s", { status: "completed", updatedAt: at(6) }));
    expect(runningWithLiveWork({ threadId: "t", running: {}, liveWork: list, lines: [done] })).toEqual({});
    const earlier = ended(row("call-1", "s", { status: "completed", updatedAt: at(2) }));
    expect(Object.keys(runningWithLiveWork({ threadId: "t", running: {}, liveWork: list, lines: [earlier] }))).toEqual(["call-1"]);
  });

  it("leaves the agents of a listed workflow to its card", () => {
    const merged = runningWithLiveWork({
      threadId: "t", running: {}, lines: [],
      liveWork: live(work("wf", { itemId: "call-1", workflow }), work("agent-1", { parentTaskId: "wf" }), work("other", { parentTaskId: "gone" })),
    });
    expect(Object.values(merged).map((item) => (item as { subagentId?: string }).subagentId)).toEqual(["wf", "other"]);
  });
});

describe("live work targets and lists", () => {
  it("addresses a stop by task, driver and run, and none without a run", () => {
    expect(liveWorkStopTarget(work("s", { runId: "r1" }))).toEqual({ kind: "native", driver: "claudeAgent", subagentId: "s", expectedRunId: "r1" });
    expect(liveWorkStopTarget(work("s"))).toBeNull();
  });

  it("counts a workflow once for the sidebar", () => {
    expect(liveWorkTasks(live(work("wf", { workflow }), work("a", { parentTaskId: "wf" }), work("b", { title: "Explore" })))).toEqual([
      { taskId: "wf", kind: "workflow", title: "Review" }, { taskId: "b", kind: "subagent", title: "Explore" },
    ]);
  });

  it("knows stored workflows and prefers the live one while it runs", () => {
    const stored = ended(row("call-1", "wf", { status: "completed", updatedAt: at(2), workflow: { ...workflow, status: "completed" } }));
    const only = [...threadWorkflows({ liveWork: null, running: {}, lines: [stored] }).values()];
    expect(only).toMatchObject([{ subagentId: "wf", live: false, prompt: "export const meta", run: { status: "completed" } }]);
    const both = [...threadWorkflows({ liveWork: live(work("wf", { workflow })), running: {}, lines: [stored] }).values()];
    expect(both).toMatchObject([{ live: true, status: "running", prompt: "export const meta" }]);
  });
});
