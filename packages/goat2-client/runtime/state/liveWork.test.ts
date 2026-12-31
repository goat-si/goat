import type { LiveWorkItem, LogLine, ThreadLiveWork, TurnItem } from "@goat2/contracts-rs";
import { describe, expect, it } from "vitest";

import { endingWorkAfter, endingWorkWithLine } from "@goat2/client/ending-work";
import { currentWork, liveWorkTasks, runningWithLiveWork } from "./liveWork.ts";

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

it("shows the subagents a plain subagent started, which has no card to list them", () => {
  const merged = runningWithLiveWork({ threadId: "t", running: {}, lines: [], liveWork: live(work("outer", { itemId: "call-1" }), work("inner", { itemId: "call-2", parentTaskId: "outer" })) });
  expect(Object.keys(merged)).toEqual(["call-1", "call-2"]);
});

it("gives work of a later call a row of its own when the engine uses an agent's id again", () => {
  const first = ended(row("call-1", "agent", { status: "completed", updatedAt: at(2) }));
  const merged = runningWithLiveWork({ threadId: "t", running: {}, lines: [first], liveWork: live(work("agent", { itemId: "call-2", runId: "r2", title: "Again" })) });
  expect(Object.values(merged)).toMatchObject([{ id: "call-2", runId: "r2", title: "Again", ordinal: 0 }]);
});

describe("work whose stored item is still to come", () => {
  const wf = work("wf", { itemId: "call-1", runId: "r1", workflow });
  const gone = (lines: LogLine[], item: LiveWorkItem = wf) => endingWorkAfter({ liveWork: live(item), lines }, live());
  const finished = (outcome: string) => ({ type: "run.finished", seq: 8, at: at(7), runId: "r1", outcome }) as unknown as LogLine;

  it("stays on show after the live list dropped it, until its item is stored", () => {
    const endingWork = gone([finished("completed")]);
    expect(endingWork).toEqual([wf]);
    const view = { liveWork: null, endingWork, lines: [finished("completed")] };
    expect(currentWork(view)).toEqual([{ work: wf, ending: true }]);
    expect(Object.keys(runningWithLiveWork({ threadId: "t", running: {}, ...view }))).toEqual(["call-1"]);
    // The engine may date its item before the last live update.
    const stored = ended(row("call-1", "wf", { status: "completed", updatedAt: at(4), workflow }));
    expect(endingWorkWithLine(endingWork, stored)).toBeNull();
    expect(gone([stored])).toBeNull();
  });

  it("does not wait for an end nobody stores: no item of its own, or a turn cut short before the work reported anything", () => {
    const silent = work("wf", { itemId: "call-1", runId: "r1", workflow, updatedAt: at(0) });
    expect(gone([], work("wf", { runId: "r1" }))).toBeNull();
    expect(gone([finished("interrupted")], silent)).toBeNull();
    expect(gone([], silent)).toEqual([silent]);
    expect(endingWorkWithLine([silent], finished("failed"))).toBeNull();
    expect(endingWorkWithLine([silent], finished("completed"))).toEqual([silent]);
  });

  it("waits for work that had reported and went on after its turn was cut short", () => {
    expect(gone([finished("interrupted")])).toEqual([wf]);
    expect(endingWorkWithLine([wf], finished("interrupted"))).toEqual([wf]);
  });

  it("is not ended by the item of an earlier call with the same id", () => {
    const again = work("agent", { itemId: "call-2", runId: "r2" });
    const late = ended(row("call-1", "agent", { status: "completed", updatedAt: at(9) }));
    expect(endingWorkWithLine([again], late)).toEqual([again]);
    expect(currentWork({ liveWork: live(again), lines: [late] })).toEqual([{ work: again, ending: false }]);
    expect(endingWorkWithLine([again], ended(row("call-2", "agent", { runId: "r2", status: "completed", updatedAt: at(9) })))).toBeNull();
  });

  it("tells two calls of one run apart, and goes by the run where the call's item is not known", () => {
    const late = ended(row("call-1", "agent", { status: "completed", updatedAt: at(9) }));
    const again = work("agent", { itemId: "call-2", runId: "r1" });
    expect(endingWorkWithLine([again], late)).toEqual([again]);
    expect(currentWork({ liveWork: live(again), lines: [late] })).toHaveLength(1);
    expect(currentWork({ liveWork: live(work("agent", { runId: "r1" })), lines: [late] })).toEqual([]);
    expect(currentWork({ liveWork: live(work("agent", { runId: "r2" })), lines: [late] })).toHaveLength(1);
    expect(currentWork({ liveWork: live(work("agent", { parentTaskId: "wf" })), lines: [late] })).toHaveLength(1);
  });

  it("is live again when the host lists it again", () => {
    expect(endingWorkAfter({ endingWork: [wf], lines: [] }, live(wf))).toBeNull();
  });
});

describe("live work lists", () => {
  it("counts a workflow once for the sidebar", () => {
    const parent = work("wf", { workflow, runId: "r1" }), child = work("a", { parentTaskId: "wf" });
    const ids = (...items: LiveWorkItem[]) => liveWorkTasks({ lines: [], liveWork: live(...items) }).map(task => task.taskId);
    expect(ids(child, parent)).toEqual(["wf"]);
    expect(ids(parent, { ...parent, runId: "r2" }, child, { ...child, taskId: "known", runId: "r2" })).toEqual(["wf", "wf", "a"]);
    expect(liveWorkTasks({ lines: [], liveWork: live(work("wf", { workflow }), work("a", { parentTaskId: "wf" }),
      work("b", { title: "Explore", driver: "codex", parentTaskId: "wf" }), work("c", { parentTaskId: "wf", runId: "other" })) })).toEqual([
      { taskId: "wf", kind: "workflow", title: "Review" }, { taskId: "b", kind: "subagent", title: "Explore" }, { taskId: "c", kind: "subagent", title: null },
    ]);
  });

  it("keeps a live call when another driver or run ended the same item id", () => {
    const late = ended(row("call", "agent", { status: "completed", updatedAt: at(9) }));
    const next = work("agent", { itemId: "call", runId: "r2" });
    const other = work("agent", { itemId: "call", driver: "codex", runId: "r1" });
    expect(currentWork({ liveWork: live(next, other), lines: [late] }).map(x => x.work)).toEqual([next, other]);
    const prior = work("agent", { itemId: "call", runId: "r1" });
    const different = ended(row("call", "agent", { status: "completed", runId: "r2", updatedAt: at(9) }));
    expect(currentWork({ liveWork: live(prior), lines: [late, different] })).toEqual([]);
    expect(endingWorkAfter({ endingWork: [prior], lines: [] }, live(next, other))).toEqual([prior]);
    const registry = work("agent", { ...other, driver: { acpRegistry: { agentId: "example" } } });
    expect(endingWorkWithLine([registry], ended(row("call", "agent", { status: "completed", updatedAt: at(9), driver: "acpRegistry" })))).toBeNull();
  });
});
