import { describe, expect, it } from "vitest";
// P3-R seam tests: GOAT 2 log lines -> v1 projection (projectThread.ts) -> v1 row logic (MessagesTimeline.logic.ts,
// lifted verbatim) for the tool-call visibility modes (MessagesTimeline.toolCallVisibility.ts:105-120) and v1's
// "Explored" group summary (work-log/presentation.ts:735-750, 812-870 @916b5ccc1b2).
import { DEFAULT_CLIENT_SETTINGS, type ToolCallVisibility } from "@goat2/contracts/settings";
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
// Codex reads and searches carry commandActions (goat2-engine-codex items.rs command_actions).
const codexRead = (seq: number, id: string, path: string) =>
  done(seq, id, { type: "command_execution", input: "cat " + path, commandActions: [{ type: "read", command: "cat " + path, name: path, path }], exitCode: 0, outputOmitted: true });
const codexSearch = (seq: number, id: string, query: string) =>
  done(seq, id, { type: "command_execution", input: "rg " + query, commandActions: [{ type: "search", command: "rg " + query, query }], exitCode: 0, outputOmitted: true });
// Claude's Read / Grep tools arrive as dynamic tools (goat2-engine-claude items.rs tool_body).
const claudeTool = (seq: number, id: string, toolName: string, input: Record<string, unknown>) =>
  done(seq, id, { type: "dynamic_tool", toolName, input, outputOmitted: true });
const failedCommand = done(60, "c-fail", { type: "command_execution", input: "pnpm test", exitCode: 1, outputIndicatesFailure: true, outputOmitted: true });

function rows(lines: LogLine[], toolCallVisibility?: ToolCallVisibility) {
  const p = projectGoat2Thread({ threadId: "t", lines, streaming: {} });
  expect(p.undecodable).toEqual([]);
  const timelineEntries = deriveTimelineEntriesFromVisibleTurnItems({ visibleTurnItems: p.visibleTurnItems, optimisticMessages: [] });
  return deriveMessagesTimelineRows({
    timelineEntries, isWorking: false, turnDiffSummaries: [], supportsConversationRollback: false,
    expandedRunIds: new Set(["r1" as never]), ...(toolCallVisibility ? { toolCallVisibility } : {}),
  });
}
const summaries = (r: ReturnType<typeof rows>) => r.flatMap((row) => (row.kind === "work-toggle" ? [row.summary] : []));
const shape = (r: ReturnType<typeof rows>) => r.map((row) => row.kind);

describe("GOAT 2 tool calls in v1's timeline (P3-R)", () => {
  it("anchors turn memory to the expanded work fold", () => {
    const result = rows(turn([codexRead(3, "c1", "a.ts")]));
    const fold = result.find((row) => row.kind === "turn-fold");
    expect(fold?.kind === "turn-fold" && fold.expanded).toBe(true);
    expect(fold?.kind === "turn-fold" && fold.memoryUserRow?.message.text).toBe("look");
    expect(result.find((row) => row.kind === "message" && row.message.role === "user" && row.showMemoryWork)).toBeUndefined();
  });

  it("defaults to showAll", () => {
    expect(DEFAULT_CLIENT_SETTINGS.toolCallVisibility).toBe("showAll");
    const lines = turn([codexRead(3, "c1", "a.ts"), failedCommand]);
    expect(rows(lines)).toEqual(rows(lines, "showAll"));
  });

  it("sums Codex and Claude reads and searches into one Explored phrase; commands keep their own count", () => {
    expect(summaries(rows(turn([codexRead(3, "c1", "a.ts"), codexRead(4, "c2", "b.ts"), codexSearch(5, "c3", "foo")])))).toEqual([
      "Explored 2 files, 1 search",
    ]);
    expect(summaries(rows(turn([
      codexRead(3, "c1", "a.ts"), codexRead(4, "c2", "b.ts"), codexSearch(5, "c3", "foo"),
      claudeTool(6, "d1", "Read", { file_path: "c.ts" }), claudeTool(7, "d2", "Grep", { pattern: "bar" }), failedCommand,
    ])))).toEqual(["Explored 3 files, 2 searches and ran 1 command"]);
  });

  it("applies the four modes: hideSuccessful keeps the failure, hideAll and zen keep only the conversation", () => {
    const lines = turn([codexRead(3, "c1", "a.ts"), codexSearch(4, "c2", "foo"), failedCommand]);
    expect(shape(rows(lines, "showAll"))).toEqual(["message", "turn-fold", "work-toggle", "message"]);
    const kept = rows(lines, "hideSuccessful").filter((row) => row.kind === "work");
    expect(kept.map((row) => row.groupedEntries.map((e) => e.id))).toEqual([["c-fail"]]);
    expect(shape(rows(lines, "hideAll"))).toEqual(["message", "message"]);
    expect(shape(rows(lines, "zen"))).toEqual(["message", "message"]);
  });
});
