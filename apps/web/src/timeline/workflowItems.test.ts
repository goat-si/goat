import { runningWithLiveWork } from "@goat2/client/runtime/state/liveWork";
import type { LiveWorkItem, ThreadLiveWork } from "@goat2/contracts-rs";
import { describe, expect, it } from "vitest";
import type { MessagesTimelineRow } from "../components/chat/MessagesTimeline.logic.ts";
import { item, line } from "../host/fakeHost.ts";
import type { LogLine } from "../host/wire.ts";
import { quotedRowIndex, workflowCardQuote } from "../quote/revealMessage.ts";
import { timelineEntryIsPersistentResourceCard } from "../session-logic.ts";
import { projectGoat2Thread } from "./testing/projectGoat2Thread.ts";
import { backgroundWakeOf, workflowOfItem } from "./workflowItems.ts";

const at = (second: number) => `2026-12-27T10:00:${String(second).padStart(2, "0")}.000Z`;
const workflow = { taskId: "wf", workflowName: "Review", status: "running", phases: [], agents: [], unphasedCounts: { total: 0, queued: 0, running: 0, completed: 0, failed: 0 } };
const work = (taskId: string, extra: Partial<LiveWorkItem> = {}): LiveWorkItem => ({ taskId, kind: "subagent", driver: "claudeAgent", status: "running", runId: "r1", startedAt: at(1), updatedAt: at(9), ...extra });
const live = (...items: LiveWorkItem[]): ThreadLiveWork => ({ revision: 1, items, total: items.length });
const say = (seq: number, run: string, id: string): LogLine =>
  line(seq, at(seq), { type: "item.completed", runId: run, engineLocator: null, item: item("t", run, id, at(seq), { type: "assistant_message", messageId: id, text: id, streaming: false }) });
const started = (seq: number, runId: string, ...inputIds: string[]): LogLine => line(seq, at(seq), { type: "run.started", runId, inputIds, generation: 1, engineRef: null });
const finished = (seq: number, runId: string): LogLine => line(seq, at(seq), { type: "run.finished", runId, outcome: "completed" } as never);
const project = (lines: LogLine[], liveWork: ThreadLiveWork | null) =>
  projectGoat2Thread({ threadId: "t", lines, streaming: {}, running: runningWithLiveWork({ threadId: "t", running: {}, liveWork, lines }), isBotThread: false });
const ids = (lines: LogLine[], liveWork: ThreadLiveWork | null) => project(lines, liveWork).visibleTurnItems.map((row) => row.item.id);

describe("live work in the timeline", () => {
  it("shows a workflow and a subagent that go on after their turn, with the workflow's snapshot", () => {
    const projected = project([started(1, "r1"), say(2, "r1", "a"), finished(3, "r1")], live(work("wf", { itemId: "call-wf", workflow }), work("sub", { itemId: "call-sub", title: "Explore" })));
    expect(projected.undecodable).toEqual([]);
    expect(projected.visibleTurnItems.map(({ item: shown }) => [shown.id, shown.status])).toEqual([["a", "completed"], ["call-wf", "running"], ["call-sub", "running"]]);
    expect(workflowOfItem(projected.visibleTurnItems[1]!.item)).toEqual(workflow);
    expect(workflowOfItem(projected.visibleTurnItems[2]!.item)).toBeUndefined();
  });

  it("keeps the row in the turn that started it, where its finished item will stand", () => {
    const lines = [started(1, "r1"), say(2, "r1", "a"), finished(3, "r1"), started(4, "r2"), say(5, "r2", "b"), finished(6, "r2")];
    const running = ids(lines, live(work("wf", { itemId: "call-wf", workflow })));
    const done = line(10, at(10), { type: "item.completed", runId: "r1", engineLocator: null, item: item("t", "r1", "call-wf", at(10), {
      type: "subagent", subagentId: "wf", origin: "provider_native", driver: "claudeAgent", providerInstanceId: "claudeAgent", childThreadId: null, prompt: "", result: null, workflow: { ...workflow, status: "completed" } }) });
    expect(running).toEqual(["a", "call-wf", "b"]);
    // The live list may still name it for a moment: one row, not two.
    expect(ids([...lines, done], live(work("wf", { itemId: "call-wf", workflow })))).toEqual(running);
  });

  it("never folds a workflow's card away with its turn", () => {
    const projectedItem = project([started(1, "r1"), finished(2, "r1")], live(work("wf", { itemId: "call-wf", workflow }), work("sub", { itemId: "call-sub" }))).visibleTurnItems;
    const kept = projectedItem.map((row) => timelineEntryIsPersistentResourceCard({ kind: "event", id: row.item.id, createdAt: at(1), projectedItem: row }));
    expect(kept).toEqual([true, false]);
  });
});

describe("the wake of a turn the agent began on its own", () => {
  const wake = (trigger?: object) => {
    const input = line(1, at(1), { type: "input.accepted", inputId: "c1", from: { kind: "system" }, text: "Claude continued after background work finished.", attachments: [], clientRequestId: "", ...(trigger ? { trigger } : {}) } as never);
    return project([input, started(2, "r2", "c1")], null).visibleTurnItems[0]!.item;
  };

  it("carries what ended to the divider, and is a plain wake on an older host", () => {
    const trigger = { taskId: "wf", workflowName: "Review", status: "completed", completedAgents: 4 };
    expect(backgroundWakeOf(wake(trigger))).toEqual({ trigger });
    expect(backgroundWakeOf(wake())).toEqual({ trigger: null });
  });

  it("leaves every other system line alone", () => {
    const input = line(1, at(1), { type: "input.accepted", inputId: "c1", from: { kind: "system" }, text: "Claude continued after background work finished. Then more.", attachments: [], clientRequestId: "" } as never);
    expect(backgroundWakeOf(project([input, started(2, "r2", "c1")], null).visibleTurnItems[0]!.item)).toBeNull();
  });

  it("finds the workflow's card to scroll to, and nothing when it is not loaded", () => {
    const rows = project([started(1, "r1"), say(2, "r1", "a"), finished(3, "r1")], live(work("wf", { itemId: "call-wf", workflow }))).visibleTurnItems
      .map((row) => ({ kind: "event", id: row.item.id, createdAt: at(1), projectedItem: row })) as unknown as MessagesTimelineRow[];
    expect(quotedRowIndex(rows, workflowCardQuote("wf"), "t")).toBe(1);
    expect(quotedRowIndex(rows, workflowCardQuote("gone"), "t")).toBe(-1);
  });
});
