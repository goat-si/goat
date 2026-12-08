import { describe, expect, it } from "vitest";
// ART-UX (owner 2026-12-08): a turn's artifact.create / update / promote calls become one chip row after its answer,
// one chip per artifact with its newest version, through the GOAT 2 projection and v1's row logic as a person sees them.
import { line, item } from "../../../../host/fakeHost.ts";
import type { LogLine } from "../../../../host/wire.ts";
import { projectGoat2Thread } from "../../goat2/timeline/projectThread.ts";
import { deriveTimelineEntriesFromVisibleTurnItems } from "../../../session-logic.ts";
import { deriveMessagesTimelineRows } from "../../../components/chat/MessagesTimeline.logic.ts";
import { artifactCallTarget, artifactOfResult } from "./turnArtifactTargets.ts";
import { artifactChipWinners } from "./TurnArtifactCards.tsx";

const T = "2026-11-28T01:00:00.000Z";
const at = (s: number) => new Date(Date.parse(T) + s * 1000).toISOString();
const A = "art_" + "a1".repeat(16);
const B = "art_" + "b2".repeat(16);
const tool = (seq: number, id: string, toolName: string, input: unknown, meta: Record<string, unknown> | null, extra: Record<string, unknown> = {}): LogLine =>
  line(seq, at(seq), { type: "item.completed", runId: "r1", engineLocator: null,
    item: item("t", "r1", id, at(seq), { type: "dynamic_tool", toolName, input, outputOmitted: true, ...(meta ? { outputMeta: meta } : {}), ...extra } as never) });
const turn = (tools: LogLine[]): LogLine[] => [
  line(1, at(1), { type: "input.accepted", inputId: "i1", from: { kind: "user" }, mode: "followup", text: "make a page", clientRequestId: "c1" }),
  line(2, at(2), { type: "run.started", runId: "r1", inputIds: ["i1"], generation: 1, engineRef: null }),
  ...tools,
  line(90, at(90), { type: "item.completed", runId: "r1", engineLocator: null, item: item("t", "r1", "a1", at(90), { type: "assistant_message", messageId: "m-a1", text: "done", streaming: false } as never) }),
  line(91, at(91), { type: "run.finished", runId: "r1", outcome: "completed" }),
];

function chips(lines: LogLine[]) {
  const p = projectGoat2Thread({ threadId: "t", lines, streaming: {} });
  const entries = deriveTimelineEntriesFromVisibleTurnItems({ visibleTurnItems: p.visibleTurnItems, optimisticMessages: [] });
  const rows = deriveMessagesTimelineRows({ timelineEntries: entries, isWorking: false, turnDiffSummaries: [], supportsConversationRollback: false, expandedRunIds: new Set(["r1" as never]) });
  const kinds = rows.map((r) => r.kind);
  const row = rows.find((r) => r.kind === "artifact-cards");
  return { kinds, targets: row?.kind === "artifact-cards" ? row.targets.map(({ result, ...t }) => ({ ...t, unresolved: result !== undefined })) : null };
}

const meta = (id: string, version: number, title = "Report") => ({ artifact: { artifactId: id, version, kind: "html", title } });

describe("artifact chips under a turn (ART-UX)", () => {
  it("a create then two updates of one artifact are one chip with the newest version, after the answer", () => {
    const { kinds, targets } = chips(turn([
      tool(3, "c", "mcp__goat__goat_artifact_create", { title: "Report", kind: "html" }, meta(A, 1)),
      tool(4, "u1", "goat.goat_call", { path: "artifact.update", args: { artifactId: A, expectedVersion: 1 } }, meta(A, 2)),
      tool(5, "u2", "goat_artifact_update", { artifactId: A, expectedVersion: 2 }, meta(A, 3)),
    ]));
    expect(targets).toEqual([{ key: A, artifactId: A, version: 3, title: "Report", kind: "html", change: "created", unresolved: false }]);
    expect(kinds.indexOf("artifact-cards")).toBe(kinds.lastIndexOf("message") + 1);
  });

  it("two artifacts are two chips; an update alone says updated; a failed or refused call has no chip", () => {
    const { targets } = chips(turn([
      tool(3, "u", "mcp__goat__goat_artifact_update", { artifactId: B, expectedVersion: 4 }, meta(B, 5, "Plan")),
      tool(4, "c", "mcp__goat__goat_artifact_create", { title: "Page", kind: "markdown" }, meta(A, 1, "Page")),
      tool(5, "bad", "mcp__goat__goat_artifact_create", { title: "X", kind: "html" }, { isError: true }),
      tool(6, "fail", "mcp__goat__goat_artifact_update", { artifactId: A, expectedVersion: 1 }, meta(A, 2), { status: "failed" }),
      tool(7, "read", "mcp__goat__goat_artifact_read", { artifactId: A }, meta(A, 1)),
    ]));
    expect(targets?.map((t) => [t.artifactId, t.version, t.change])).toEqual([[B, 5, "updated"], [A, 1, "created"]]);
  });

  it("rows logged before the host kept the artifact: an update by its arguments, a create waits for its kept output", () => {
    const { targets } = chips(turn([
      tool(3, "old-c", "mcp__goat__goat_artifact_create", { title: "Old", kind: "svg" }, null),
      tool(4, "old-u", "mcp__goat__goat_artifact_update", { artifactId: B, expectedVersion: 2 }, null),
    ]));
    expect(targets).toEqual([
      { key: "item:old-c", artifactId: null, version: null, title: "Old", kind: "svg", change: "created", unresolved: true },
      { key: B, artifactId: B, version: 3, title: null, kind: null, change: "updated", unresolved: false },
    ]);
  });

  it("a turn with no artifact call has no chip row", () => {
    expect(chips(turn([tool(3, "x", "mcp__goat__goat_thread_list", {}, null)])).targets).toBeNull();
  });

  it("reads the artifact from a whole answer in every envelope a provider uses", () => {
    const answer = { artifact: { artifactId: A, title: "T", kind: "html", latestVersion: 4 }, version: { version: 4 }, replayed: false };
    expect(artifactOfResult(answer)?.version).toBe(4);
    expect(artifactOfResult(JSON.stringify(answer))?.artifactId).toBe(A);
    expect(artifactOfResult({ content: [{ type: "text", text: JSON.stringify(answer) }] })?.artifactId).toBe(A);
    expect(artifactOfResult({ status: "ok", value: answer })?.title).toBe("T");
    expect(artifactOfResult({ artifact: { artifactId: "nope" } })).toBeNull();
    expect(artifactCallTarget("mcp__other__goat_artifact_createx", {})).toBeNull();
    expect(artifactCallTarget("goat-1234_goat_artifact_promote", { path: "a.html" })?.kind).toBe("promote");
  });
});

describe("one chip per artifact once kept outputs are read (review r1)", () => {
  const target = (key: string, artifactId: string | null, version: number | null) =>
    ({ key, artifactId, version, title: null, kind: null, change: "created" as const });
  it("the newest version wins, the row's own chip on a tie", () => {
    const targets = [target("item:old-c", null, null), target(B, B, 3), target("item:old-p", null, null)];
    expect([...artifactChipWinners(targets, {})]).toEqual([[B, B]]);
    // Both old creates name A: the newer one shows; one names B at v4, newer than the row's v3: it shows instead.
    const winners = artifactChipWinners(targets, { "item:old-c": { artifactId: B, version: 4 }, "item:old-p": { artifactId: A, version: 1 } });
    expect(winners.get(B)).toBe("item:old-c");
    expect(winners.get(A)).toBe("item:old-p");
    expect(artifactChipWinners(targets, { "item:old-c": { artifactId: B, version: 3 } }).get(B)).toBe(B);
  });
});
