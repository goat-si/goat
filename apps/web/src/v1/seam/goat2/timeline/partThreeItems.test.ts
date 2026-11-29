import { describe, expect, it } from "vitest";
// P3-R: the three Part 3 item kinds (goat2-contracts TurnItemBody FileSearch, Checkpoint, ThreadCreated) through the v1
// projection and v1's own row logic (session-logic.ts, MessagesTimeline.logic.ts, work-log/presentation.ts @916b5ccc1b2).
import { line, item } from "../../../../host/fakeHost.ts";
import type { LogLine } from "../../../../host/wire.ts";
import { projectGoat2Thread } from "./projectThread.ts";
import { deriveTimelineEntriesFromVisibleTurnItems } from "../../../session-logic.ts";
import { deriveMessagesTimelineRows } from "../../../components/chat/MessagesTimeline.logic.ts";

const T = "2026-11-28T01:00:00.000Z";
const at = (s: number) => new Date(Date.parse(T) + s * 1000).toISOString();
const done = (seq: number, id: string, body: Record<string, unknown> & { type: string }): LogLine =>
  line(seq, at(seq), { type: "item.completed", runId: "r1", engineLocator: null, item: item("t", "r1", id, at(seq), body as never) });
const turn = (tools: LogLine[]): LogLine[] => [
  line(1, at(1), { type: "input.accepted", inputId: "i1", from: { kind: "user" }, mode: "followup", text: "look", clientRequestId: "c1" }),
  line(2, at(2), { type: "run.started", runId: "r1", inputIds: ["i1"], generation: 1, engineRef: null }),
  ...tools,
  done(90, "a1", { type: "assistant_message", messageId: "m-a1", text: "done", streaming: false }),
  line(91, at(91), { type: "run.finished", runId: "r1", outcome: "completed" }),
];
const fileSearch = done(3, "fs", { type: "file_search", pattern: "Sidebar", results: [{ fileName: "src/Sidebar.tsx", line: 3, preview: "export" }] });
const checkpoint = done(4, "ck", { type: "checkpoint", checkpointId: "ck1", scopeId: "s1", files: [{ path: "a.ts", kind: "modified", additions: 2, deletions: 1 }] });
const threadCreated = done(5, "tc", { type: "thread_created", targetThreadId: "t2", targetRunId: null, targetProviderInstanceId: "codex", targetModel: "gpt-6.1-terra" });

function view(lines: LogLine[]) {
  const p = projectGoat2Thread({ threadId: "t", lines, streaming: {} });
  const entries = deriveTimelineEntriesFromVisibleTurnItems({ visibleTurnItems: p.visibleTurnItems, optimisticMessages: [] });
  const rows = deriveMessagesTimelineRows({ timelineEntries: entries, isWorking: false, turnDiffSummaries: [], supportsConversationRollback: false, expandedRunIds: new Set(["r1" as never]) });
  return { p, entries, rows };
}

describe("Part 3 item kinds in v1's timeline (P3-R)", () => {
  it("decodes file_search, checkpoint and thread_created with v1's schema", () => {
    const { p } = view(turn([fileSearch, checkpoint, threadCreated]));
    expect(p.undecodable).toEqual([]);
    expect(p.visibleTurnItems.map((r) => r.item.type)).toEqual(["user_message", "file_search", "checkpoint", "thread_created", "assistant_message"]);
  });

  it("file_search is a code search work row, also inside Explored", () => {
    const { entries, rows } = view(turn([fileSearch]));
    expect(entries.flatMap((e) => (e.kind === "work" ? [e.entry.label] : []))).toEqual(["Searched Sidebar"]);
    const read = done(6, "c1", { type: "command_execution", input: "cat a.ts", commandActions: [{ type: "read", command: "cat a.ts", name: "a.ts", path: "a.ts" }], exitCode: 0, outputOmitted: true });
    expect(view(turn([fileSearch, read])).rows.flatMap((r) => (r.kind === "work-toggle" ? [r.summary] : []))).toEqual(["Explored 1 file, 1 search"]);
    expect(rows.some((r) => r.kind === "work-toggle" || r.kind === "work")).toBe(true);
  });

  it("thread_created counts as a created thread and adds v1's thread cards row", () => {
    const { rows } = view(turn([fileSearch, threadCreated]));
    expect(rows.flatMap((r) => (r.kind === "work-toggle" ? [r.summary] : []))).toEqual(["Searched code 1 time and created 1 thread"]);
    expect(rows.some((r) => r.kind === "thread-cards")).toBe(true);
  });

  it("checkpoint draws no work row (v1 shows checkpoints through the turn's diff summary)", () => {
    const { entries } = view(turn([checkpoint]));
    expect(entries.map((e) => e.kind)).toEqual(["message", "message"]);
  });
});
