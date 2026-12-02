import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";
// P3-R for P3-A (owner exception 2026-11-30, PROVENANCE "adapted" row): v1's lifted MessagesTimeline.tsx takes one
// optional rowsFilter prop, applied once after deriveMessagesTimelineRows. These tests pin that it is the only change
// and that filtering rows (unlike filtering items) keeps v1's work summary.
import { line, item } from "../../../../host/fakeHost.ts";
import type { LogLine } from "../../../../host/wire.ts";
import { projectGoat2Thread } from "./projectThread.ts";
import { deriveTimelineEntriesFromVisibleTurnItems } from "../../../session-logic.ts";
import { deriveMessagesTimelineRows, type MessagesTimelineRow } from "../../../components/chat/MessagesTimeline.logic.ts";

// SHA-256 of v1 apps/web/src/components/chat/MessagesTimeline.tsx at the pin 916b5ccc1b2 (lane F's verbatim lift).
const V1_SHA256 = "ce0023ca35ce1f7a93010e895cf8acd673fb44c308d5b5857f545f18d14b2dc6";
const LIFTED = fileURLToPath(new URL("../../../components/chat/MessagesTimeline.tsx", import.meta.url));

function withoutAdaptation(source: string): string {
  const cut = (s: string, from: string, to: string) => {
    if (!s.includes(from)) throw new Error("adaptation hunk not found: " + from.slice(0, 60));
    return s.replace(from, to);
  };
  let s = cut(source, "  useLayoutEffect,\n  useMemo,\n", "  useLayoutEffect,\n");
  s = cut(s, "  footer?: ReactNode;\n  /**\n   * GOAT 2 adaptation (P3-R for P3-A, recorded in scripts/v1-lift.d/timeline_render.txt): hides rows another GOAT 2\n   * surface already shows, after deriveMessagesTimelineRows and before row stabilization. Keep it a stable reference.\n   */\n  rowsFilter?: (rows: MessagesTimelineRow[]) => MessagesTimelineRow[];\n  /** GOAT 2 adaptation (recorded in scripts/v1-lift.d/timeline_render.txt): size-bucketed itemType for LegendList pooling and per-bucket size averages. */\n  getRowItemType?: (row: MessagesTimelineRow, index: number) => string;\n  /** GOAT 2 adaptation (recorded in scripts/v1-lift.d/timeline_render.txt): outlier-resistant fallback estimatedItemSize computed from visible rows. */\n  resolveEstimatedItemSize?: (rows: ReadonlyArray<MessagesTimelineRow>) => number;\n", "  footer?: ReactNode;\n");
  s = cut(s, "  footer = null,\n  rowsFilter,\n  getRowItemType,\n  resolveEstimatedItemSize,\n", "  footer = null,\n");
  s = cut(s, "  const filteredRows = useMemo(() => (rowsFilter ? rowsFilter(rawRows) : rawRows), [rawRows, rowsFilter]);\n  const rows = useStableRows(filteredRows, listIdentityKey);\n", "  const rows = useStableRows(rawRows, listIdentityKey);\n");
  s = cut(s, "              getItemType={getRowItemType ?? getItemType}\n              renderItem={renderItem}\n              estimatedItemSize={resolveEstimatedItemSize ? resolveEstimatedItemSize(rows) : 90}\n", "              getItemType={getItemType}\n              renderItem={renderItem}\n              estimatedItemSize={90}\n");
  return s;
}

describe("rowsFilter on v1 MessagesTimeline (recorded adaptation)", () => {
  it("is the only change to the lifted file: without it the file is v1's byte for byte", () => {
    const stripped = withoutAdaptation(readFileSync(LIFTED, "utf8"));
    expect(createHash("sha256").update(stripped).digest("hex")).toBe(V1_SHA256);
  });

  it("hiding the thread cards row after derivation keeps v1's 'created 1 thread' work summary", () => {
    const T = "2026-11-28T01:00:00.000Z";
    const at = (s: number) => new Date(Date.parse(T) + s * 1000).toISOString();
    const done = (seq: number, id: string, body: Record<string, unknown> & { type: string }): LogLine =>
      line(seq, at(seq), { type: "item.completed", runId: "r1", engineLocator: null, item: item("t", "r1", id, at(seq), body as never) });
    const lines: LogLine[] = [
      line(1, at(1), { type: "input.accepted", inputId: "i1", from: { kind: "user" }, mode: "followup", text: "go", clientRequestId: "c1" }),
      line(2, at(2), { type: "run.started", runId: "r1", inputIds: ["i1"], generation: 1, engineRef: null }),
      done(3, "fs", { type: "file_search", pattern: "Sidebar", results: [] }),
      done(4, "tc", { type: "thread_created", targetThreadId: "t2", targetRunId: null, targetProviderInstanceId: "codex", targetModel: "gpt-6.1-sol" }),
      done(90, "a1", { type: "assistant_message", messageId: "m-a1", text: "done", streaming: false }),
      line(91, at(91), { type: "run.finished", runId: "r1", outcome: "completed" }),
    ];
    const p = projectGoat2Thread({ threadId: "t", lines, streaming: {} });
    const entries = deriveTimelineEntriesFromVisibleTurnItems({ visibleTurnItems: p.visibleTurnItems, optimisticMessages: [] });
    const rows = deriveMessagesTimelineRows({ timelineEntries: entries, isWorking: false, turnDiffSummaries: [], supportsConversationRollback: false, expandedRunIds: new Set(["r1" as never]) });
    const filter = (r: MessagesTimelineRow[]) => r.filter((row) => row.kind !== "thread-cards");
    const shown = filter(rows);
    expect(rows.some((r) => r.kind === "thread-cards")).toBe(true);
    expect(shown.some((r) => r.kind === "thread-cards")).toBe(false);
    expect(shown.flatMap((r) => (r.kind === "work-toggle" ? [r.summary] : []))).toEqual(["Searched code 1 time and created 1 thread"]);
  });
});
