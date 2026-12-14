// @vitest-environment jsdom
import { performance } from "node:perf_hooks";
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { describe, expect, it, vi } from "vite-plus/test";
import type { FeedRow, RowBatch, RowOp, TextLane, TextLaneName } from "../../../modules/goat-thread-feed";
import {
  applyRowBatch,
  emptyFeedState,
  type FeedState,
} from "../../../modules/goat-thread-feed/src/reducer.ts";
import { createMessageTimeFormatter } from "./messageTimestamp";
import type { PendingThreadFeedEntry, ThreadFeedRow } from "./pending-thread-feed";
import { useStableFeedRows } from "./thread-feed/useStableFeedRows";
import {
  createNativeFeedSender,
  mapThreadFeedRows,
  overlayLiveTexts,
  planRowBatch,
  type NativeRowMapperContext,
} from "./threadFeedNativeRowMapper";
import { createTurnArtifactsCache } from "./turnArtifactCards.logic";

const REF_LANES: Readonly<Record<FeedRow["kind"], ReadonlyArray<TextLaneName>>> = {
  user: ["text"],
  assistant: ["text"],
  reasoning: ["text"],
  tool: ["output"],
  diff: [],
  plan: [],
  approval: [],
  subagent: [],
  artifact: [],
  media: [],
  status: ["text"],
  separator: [],
  botActivity: [],
  htmlRender: [],
  mcpApp: [],
};
const REF_EMPTY_LANE: TextLane = { base: 0, value: "" };

function refWithoutLanes(row: FeedRow): Record<string, unknown> {
  const { text: _text, output: _output, ...rest } = row as FeedRow & { text?: unknown; output?: unknown };
  return rest;
}

function refStableJson(value: unknown): string {
  if (Array.isArray(value)) return "[" + value.map(refStableJson).join(",") + "]";
  if (value !== null && typeof value === "object") {
    const record = value as Record<string, unknown>;
    return (
      "{" +
      Object.keys(record)
        .filter((key) => record[key] !== undefined)
        .sort()
        .map((key) => JSON.stringify(key) + ":" + refStableJson(record[key]))
        .join(",") +
      "}"
    );
  }
  return JSON.stringify(value);
}

/** Reference specification of planRowBatch (with element-wise kept-ID comparison, free of NUL collisions). */
function referencePlanRowBatch(
  held: ReadonlyArray<FeedRow>,
  next: ReadonlyArray<FeedRow>,
  revision: number,
): RowBatch | null {
  const reset = (): RowBatch => ({
    fromRevision: revision,
    revision: revision + 1,
    hasMore: false,
    ops: [{ op: "resetWindow", rows: next }],
  });
  if (held.length === 0) return next.length === 0 ? null : reset();
  const heldById = new Map(held.map((row) => [row.id, row]));
  const nextIds = new Set(next.map((row) => row.id));
  const keptHeld = held.filter((row) => nextIds.has(row.id)).map((row) => row.id);
  const keptNext = next.filter((row) => heldById.has(row.id)).map((row) => row.id);
  if (keptHeld.length !== keptNext.length || keptHeld.some((id, i) => id !== keptNext[i])) {
    return reset();
  }
  const ops: Array<RowOp> = [];
  const textOps: Array<RowOp> = [];
  const updates: Array<RowOp> = [];
  const removed = held.filter((row) => !nextIds.has(row.id)).map((row) => row.id);
  if (removed.length > 0) ops.push({ op: "remove", ids: removed });

  let previousId: string | null = null;
  let run: Array<FeedRow> = [];
  let runAfter: string | null = null;
  const flush = () => {
    if (run.length > 0) ops.push({ op: "insert", afterId: runAfter, rows: run });
    run = [];
  };
  for (const row of next) {
    const old = heldById.get(row.id);
    if (old === undefined) {
      if (run.length === 0) runAfter = previousId;
      run.push(row);
      previousId = row.id;
      continue;
    }
    flush();
    previousId = row.id;
    if (old.kind !== row.kind) return reset();
    if (old === row) continue;
    if (refStableJson(refWithoutLanes(old)) !== refStableJson(refWithoutLanes(row))) {
      updates.push({ op: "updateItem", row: refWithoutLanes(row) as unknown as FeedRow });
    }
    for (const name of REF_LANES[row.kind]) {
      const before = old[name] ?? REF_EMPTY_LANE;
      const after = row[name];
      if (after === undefined) {
        if (old[name] !== undefined) return reset();
        continue;
      }
      if (old[name] !== undefined && before.base === after.base && before.value === after.value) continue;
      if (old[name] !== undefined && after.base === before.base && after.value.startsWith(before.value)) {
        textOps.push({
          op: "appendText",
          id: row.id,
          lane: name,
          offset: before.base + before.value.length,
          text: after.value.slice(before.value.length),
          base: after.base,
        });
      } else {
        textOps.push({ op: "replaceText", id: row.id, lane: name, base: after.base, text: after.value });
      }
    }
  }
  flush();
  ops.push(...updates, ...textOps);
  return ops.length === 0 ? null : { fromRevision: revision, revision: revision + 1, hasMore: false, ops };
}

function makePresentedRows(count: number): ThreadFeedRow[] {
  const rows: ThreadFeedRow[] = [];
  let turn = 0;
  while (rows.length < count - 1) {
    const runId = `run_${turn}`;
    const ts = new Date(Date.UTC(2026, 11, 10) + turn * 60_000).toISOString();
    const uId = `u_${turn}`;
    rows.push({
      type: "message",
      id: uId,
      createdAt: ts,
      message: {
        id: uId,
        role: "user",
        text: `User prompt ${turn} checking long thread stream`,
        attachments: [],
        runId,
        streaming: false,
        createdAt: ts,
        updatedAt: ts,
      },
    } as unknown as ThreadFeedRow);
    if (rows.length >= count - 1) break;
    if (turn % 2 === 0) {
      rows.push({
        type: "work-toggle",
        id: `wt_${turn}`,
        groupId: `g_${turn}`,
        createdAt: ts,
        runId,
        hiddenCount: 3,
        expanded: false,
        summary: "Ran 3 commands",
        hasFailure: false,
        live: false,
        lineCounts: { additions: 12, deletions: 4 },
      } as unknown as ThreadFeedRow);
    } else {
      rows.push({
        type: "run-fold",
        id: `rf_${turn}`,
        createdAt: ts,
        runId,
        label: "Worked for 14s",
        expanded: false,
      } as unknown as ThreadFeedRow);
    }
    if (rows.length >= count - 1) break;
    const aId = `a_${turn}`;
    rows.push({
      type: "message",
      id: aId,
      createdAt: ts,
      message: {
        id: aId,
        role: "assistant",
        text: `Assistant answer ${turn} with markdown and tool summary.`,
        attachments: [],
        runId,
        streaming: false,
        createdAt: ts,
        updatedAt: ts,
      },
      ...(turn % 4 === 0
        ? {
            checkpointSummary: {
              runId,
              status: "ready",
              files: [
                { path: "src/a.ts", kind: "modified", additions: 10, deletions: 2 },
                { path: "src/b.ts", kind: "modified", additions: 5, deletions: 1 },
              ],
            },
          }
        : {}),
    } as unknown as ThreadFeedRow);
    turn += 1;
  }
  rows.push({
    type: "message",
    id: "a_stream_tail",
    createdAt: "2026-12-14T11:00:00.000Z",
    message: {
      id: "a_stream_tail",
      role: "assistant",
      text: "",
      attachments: [],
      runId: "run_live",
      streaming: true,
      createdAt: "2026-12-14T11:00:00.000Z",
      updatedAt: "2026-12-14T11:00:00.000Z",
    },
  } as unknown as ThreadFeedRow);
  return rows;
}

function makeContext(presented: ReadonlyArray<ThreadFeedRow>): NativeRowMapperContext {
  const terminalAssistantIds = new Set<string>();
  for (const row of presented) {
    if (row.type === "message" && row.message.role === "assistant") {
      terminalAssistantIds.add(row.message.id);
    }
  }
  const formatTime = createMessageTimeFormatter(true, "en-US");
  return {
    labels: { thinking: "Thinking", changedFiles: (c) => `${c} files` },
    expandedWorkRows: {},
    footers: {
      formatTime,
      terminalAssistantIds,
      unsettledRunId: "run_live",
      failedRunIds: new Set(),
      turnCopyTextByTerminalId: new Map(),
      forkableIds: terminalAssistantIds,
      editableIds: new Set(),
      statusBadge: () => null,
      labels: { copy: "Copy", read: "Read", edit: "Edit", fork: "Fork", pending: "Pending" },
    },
  };
}

function percentileStats(values: ReadonlyArray<number>) {
  const sorted = [...values].sort((a, b) => a - b);
  return {
    p50: Number(sorted[Math.floor(sorted.length * 0.5)]!.toFixed(3)),
    p95: Number(sorted[Math.min(sorted.length - 1, Math.floor(sorted.length * 0.95))]!.toFixed(3)),
    max: Number(sorted[sorted.length - 1]!.toFixed(3)),
  };
}

describe("native feed long-thread equivalence, regressions and benchmarks", () => {
  it("matches referencePlanRowBatch across edge cases including duplicates, fast-path bailouts and JSON field semantics", () => {
    const u1: FeedRow = { id: "u1", kind: "user", text: { base: 0, value: "hi" } };
    const a1: FeedRow = { id: "a1", kind: "assistant", text: { base: 0, value: "hello" }, streaming: true };
    const a1Grow: FeedRow = { id: "a1", kind: "assistant", text: { base: 0, value: "hello world" }, streaming: true };
    const a1Shift: FeedRow = { id: "a1", kind: "assistant", text: { base: 2, value: "llo world" }, streaming: true };
    const a1Bare = { id: "a1", kind: "assistant", streaming: true } as FeedRow;
    const a1UndefAction: FeedRow = {
      id: "a1",
      kind: "assistant",
      text: { base: 0, value: "hello" },
      actions: [{ id: "copy", label: "Copy", symbol: undefined }],
    };
    const a1NoSymAction: FeedRow = {
      id: "a1",
      kind: "assistant",
      text: { base: 0, value: "hello" },
      actions: [{ id: "copy", label: "Copy" }],
    };
    const diffNegZero: FeedRow = { id: "d1", kind: "diff", path: "a.ts", additions: -0, deletions: 0 };
    const diffPosZero: FeedRow = { id: "d1", kind: "diff", path: "a.ts", additions: 0, deletions: 0 };
    const dupU1: FeedRow = { id: "u1", kind: "user", text: { base: 0, value: "dup" } };
    const extra1: FeedRow = { id: "e1", kind: "separator", label: "Earlier" };
    const extra2: FeedRow = { id: "e2", kind: "separator", label: "Later" };
    const extra1Dup: FeedRow = { id: "e1", kind: "separator", label: "Earlier 2" };
    const planA: FeedRow = { id: "p1", kind: "plan", title: "Plan", items: [{ text: "One", state: "pending" }] };
    const planB: FeedRow = { id: "p1", kind: "plan", title: "Plan", items: [{ text: "Two", state: "pending" }] };

    const cases: ReadonlyArray<readonly [string, ReadonlyArray<FeedRow>, ReadonlyArray<FeedRow>]> = [
      ["empty -> empty", [], []],
      ["empty -> non-empty", [], [u1, a1]],
      ["non-empty -> empty (remove all)", [u1, a1], []],
      ["same reference", [u1, a1], [u1, a1]],
      ["same-order appendText", [u1, a1], [u1, a1Grow]],
      ["same-order base shift -> replaceText", [u1, a1], [u1, a1Shift]],
      ["same-order lane disappears -> resetWindow", [u1, a1], [u1, a1Bare]],
      ["same-order lane appears -> replaceText", [u1, a1Bare], [u1, a1]],
      ["undefined nested property matches omitted key", [a1UndefAction], [a1NoSymAction]],
      ["-0 matches 0", [diffNegZero], [diffPosZero]],
      ["nested PlanRow.items[i].text diff", [planA], [planB]],
      ["pure tail append (1 row)", [u1, a1], [u1, a1, extra2]],
      ["pure tail append (2 rows + tail grow)", [u1, a1], [u1, a1Grow, extra1, extra2]],
      ["tail append duplicate of kept row sharing identity -> resetWindow", [u1, a1], [u1, a1, dupU1]],
      ["tail append internal duplicate -> generic fallback parity", [u1, a1], [u1, a1, extra1, extra1Dup]],
      ["pure head prepend (1 row)", [u1, a1], [extra1, u1, a1]],
      ["pure head prepend (2 rows + tail grow)", [u1, a1], [extra1, extra2, u1, a1Grow]],
      ["head prepend duplicate of kept row sharing identity -> resetWindow", [u1, a1], [dupU1, u1, a1]],
      ["head prepend internal duplicate -> generic fallback parity", [u1, a1], [extra1, extra1Dup, u1, a1]],
      ["pure tail removal (1 row)", [u1, a1, extra2], [u1, a1]],
      ["pure tail removal + text update", [u1, a1, extra2], [u1, a1Grow]],
      ["pure tail removal with duplicate in removed tail -> fallback", [u1, extra1, extra1Dup], [u1]],
      ["same-length swap -> resetWindow", [u1, a1], [a1, u1]],
      ["same-length replace one ID -> remove + insert", [u1, a1], [u1, extra2]],
      ["mid-list insert", [u1, a1], [u1, extra1, a1]],
      ["mid-list remove", [u1, extra1, a1], [u1, a1]],
    ];

    for (const [label, held, next] of cases) {
      expect(planRowBatch(held, next, 5), label).toEqual(referencePlanRowBatch(held, next, 5));
    }
  });

  it("matches referencePlanRowBatch and applyRowBatch across 500 randomized streaming, prepend, append and edit steps", () => {
    let seed = 20261214;
    const rand = () => {
      seed = (seed * 1103515245 + 12345) % 2147483648;
      return seed / 2147483648;
    };
    const pick = <T,>(items: ReadonlyArray<T>): T => items[Math.floor(rand() * items.length)]!;
    const makeRow = (id: string): FeedRow => {
      switch (pick(["user", "assistant", "tool", "diff", "plan", "status", "separator"] as const)) {
        case "user":
          return { id, kind: "user", text: { base: 0, value: "prompt " + id } };
        case "assistant":
          return {
            id,
            kind: "assistant",
            text: { base: 0, value: "reply " + id },
            streaming: rand() < 0.4,
            ...(rand() < 0.5 ? { meta: "10:00", actions: [{ id: "copy", label: "Copy" }] } : {}),
          };
        case "tool":
          return {
            id,
            kind: "tool",
            title: pick(["Read", "Test"]),
            status: pick(["running", "done", "failed"] as const),
            collapsed: rand() < 0.5,
            output: { base: 0, value: "out" },
          };
        case "diff":
          return { id, kind: "diff", path: "file.ts", additions: Math.floor(rand() * 10), deletions: Math.floor(rand() * 5) };
        case "plan":
          return {
            id,
            kind: "plan",
            title: "Plan",
            items: [{ text: pick(["Step 1", "Step 2"]), state: pick(["pending", "active", "done"] as const) }],
          };
        case "status":
          return { id, kind: "status", tone: "info", text: { base: 0, value: "ok" } };
        case "separator":
          return { id, kind: "separator", label: pick(["Today", "Yesterday"]) };
      }
    };

    let state: FeedState = emptyFeedState();
    let held: ReadonlyArray<FeedRow> = [];
    let current: FeedRow[] = [];
    let counter = 0;

    for (let step = 0; step < 500; step += 1) {
      const action = rand();
      if (current.length === 0 || action < 0.18) {
        // Pure tail append (1-3 rows)
        const count = 1 + Math.floor(rand() * 3);
        for (let k = 0; k < count; k += 1) current.push(makeRow("r" + counter++));
      } else if (action < 0.28) {
        // Pure head prepend (1-4 rows)
        const count = 1 + Math.floor(rand() * 4);
        const prefix: FeedRow[] = [];
        for (let k = 0; k < count; k += 1) prefix.push(makeRow("p" + counter++));
        current = [...prefix, ...current];
      } else if (action < 0.36) {
        // Pure tail remove
        current.pop();
      } else if (action < 0.68) {
        // Same-order text grow on tail or random row
        const idx = rand() < 0.7 ? current.length - 1 : Math.floor(rand() * current.length);
        const row = current[idx]!;
        const lane = row.kind === "tool" ? "output" : row.kind === "assistant" || row.kind === "user" || row.kind === "status" ? "text" : null;
        if (lane !== null && row[lane] !== undefined) {
          current[idx] = { ...row, [lane]: { base: row[lane]!.base, value: row[lane]!.value + " +Δ" } } as FeedRow;
        }
      } else if (action < 0.8) {
        // Field or kind mutation in place
        const idx = Math.floor(rand() * current.length);
        current[idx] = makeRow(current[idx]!.id);
      } else if (action < 0.9) {
        // Mid-list insert/remove
        const idx = Math.floor(rand() * current.length);
        if (rand() < 0.5) current.splice(idx, 0, makeRow("m" + counter++));
        else current.splice(idx, 1);
      } else if (current.length > 1) {
        // Reorder
        current.reverse();
      }

      const target = [...current];
      const expected = referencePlanRowBatch(held, target, state.revision);
      const actual = planRowBatch(held, target, state.revision);
      expect(actual, `step ${step}`).toEqual(expected);
      if (actual !== null) {
        const outcome = applyRowBatch(state, actual);
        expect(outcome.result).toMatchObject({ accepted: true });
        state = outcome.state;
      }
      expect(state.rows).toEqual(target);
      held = target;
    }
  });

  it("useStableFeedRows retains array reference when rows are unchanged", async () => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    const container = document.createElement("div");
    const root = createRoot(container);
    const observed: Array<ReadonlyArray<PendingThreadFeedEntry>> = [];
    const baseEntries = makePresentedRows(20) as unknown as ReadonlyArray<PendingThreadFeedEntry>;

    function Probe(props: { readonly rows: ReadonlyArray<PendingThreadFeedEntry> }) {
      observed.push(useStableFeedRows(props.rows));
      return null;
    }

    try {
      await act(async () => root.render(createElement(Probe, { rows: baseEntries })));
      // Same reference -> exact same output array reference.
      await act(async () => root.render(createElement(Probe, { rows: baseEntries })));
      // Shallow copy with identical elements -> exact same output array reference.
      await act(async () => root.render(createElement(Probe, { rows: [...baseEntries] })));
      expect(observed[1]).toBe(observed[0]);
      expect(observed[2]).toBe(observed[0]);
    } finally {
      await act(async () => root.unmount());
    }
  });

  it("createTurnArtifactsCache skips rescanning when feed reference is unchanged", () => {
    const cache = createTurnArtifactsCache();
    let reads = 0;
    const group = {
      type: "activity-group",
      id: "g-1",
      get activities() {
        reads += 1;
        return [];
      },
    };
    const feed = [group] as unknown as Parameters<typeof cache>[0];
    const first = cache(feed);
    const second = cache(feed);
    expect(second).toBe(first);
    expect(reads).toBe(1);
  });

  it("benchmarks real sender, mapper and diffing paths at 220, 1,000 and 10,000 rows", async () => {
    const perfMode = process.env.GOAT2_NATIVE_FEED_PERF === "1";
    const sizes = perfMode ? [220, 1_000, 10_000] : [220];
    const repeats = perfMode ? 9 : 1;
    const warmup = perfMode ? 2 : 0;
    const textDeltas = perfMode ? 60 : 15;
    const results: Array<Record<string, unknown>> = [];

    for (const size of sizes) {
      const presented = makePresentedRows(size);
      const ctx = makeContext(presented);
      const baseRows = mapThreadFeedRows(presented, ctx);

      const senderTextSamples: number[] = [];
      const planTextSamples: number[] = [];
      const mapAndPlanSamples: number[] = [];
      const tailAppendSamples: number[] = [];
      const headPrependSamples: number[] = [];
      let totalBatchesSent = 0;
      let idsChangedFalseCount = 0;

      // 1. Real sender path (overlayLiveTexts + createNativeFeedSender + planRowBatch)
      for (let r = 0; r < warmup + repeats; r += 1) {
        let rev = 0;
        let batches = 0;
        let nonStructuralAccepts = 0;
        const sender = createNativeFeedSender({
          apply: async (batch) => {
            batches += 1;
            rev = batch.revision;
            return { accepted: true, revision: rev };
          },
          onFallback: (reason) => {
            throw new Error("unexpected fallback: " + reason);
          },
          onAccepted: (_held, idsChanged) => {
            if (idsChanged === false) nonStructuralAccepts += 1;
          },
        });
        sender.submit(baseRows);
        await Promise.resolve();
        await Promise.resolve();

        let live = "";
        const t0 = performance.now();
        for (let d = 0; d < textDeltas; d += 1) {
          live += ` token_${d} payload.`;
          const next = overlayLiveTexts(baseRows, new Map([["a_stream_tail", live]]));
          sender.submit(next);
          await Promise.resolve();
          await Promise.resolve();
        }
        const elapsed = performance.now() - t0;
        sender.dispose();
        if (r >= warmup) {
          senderTextSamples.push(elapsed);
          totalBatchesSent = batches;
          idsChangedFalseCount = nonStructuralAccepts;
        }
      }

      // 2. overlayLiveTexts + planRowBatch alone (stable-order text deltas)
      for (let r = 0; r < warmup + repeats; r += 1) {
        let held: ReadonlyArray<FeedRow> = baseRows;
        let live = "";
        const t0 = performance.now();
        for (let d = 0; d < textDeltas; d += 1) {
          live += ` token_${d} payload.`;
          const next = overlayLiveTexts(baseRows, new Map([["a_stream_tail", live]]));
          const batch = planRowBatch(held, next, d + 1);
          expect(batch?.ops).toHaveLength(1);
          expect(batch?.ops[0]?.op).toBe("appendText");
          held = next;
        }
        const elapsed = performance.now() - t0;
        if (r >= warmup) planTextSamples.push(elapsed);
      }

      // 3. mapThreadFeedRows (real Intl timestamp formatter) + overlayLiveTexts + planRowBatch (20 updates)
      const mapUpdates = perfMode ? 20 : 5;
      for (let r = 0; r < warmup + repeats; r += 1) {
        let held: ReadonlyArray<FeedRow> = mapThreadFeedRows(presented, ctx);
        let live = "";
        const t0 = performance.now();
        for (let d = 0; d < mapUpdates; d += 1) {
          live += ` tool_${d}`;
          const mapped = mapThreadFeedRows(presented, ctx);
          const next = overlayLiveTexts(mapped, new Map([["a_stream_tail", live]]));
          planRowBatch(held, next, d + 1);
          held = next;
        }
        const elapsed = performance.now() - t0;
        if (r >= warmup) mapAndPlanSamples.push(elapsed);
      }

      // 4. Pure tail append (15 tool completions appended at end)
      for (let r = 0; r < warmup + repeats; r += 1) {
        let held: ReadonlyArray<FeedRow> = baseRows;
        const t0 = performance.now();
        for (let d = 0; d < 15; d += 1) {
          const next: FeedRow[] = [
            ...held,
            {
              id: `appended_tool_${d}`,
              kind: "tool",
              title: `Command ${d}`,
              status: "done",
              collapsed: true,
              output: { base: 0, value: "" },
            },
          ];
          const batch = planRowBatch(held, next, d + 1);
          expect(batch?.ops).toHaveLength(1);
          expect(batch?.ops[0]?.op).toBe("insert");
          held = next;
        }
        const elapsed = performance.now() - t0;
        if (r >= warmup) tailAppendSamples.push(elapsed);
      }

      // 5. Pure head prepend (history paging: 50 older rows prepended)
      const pageRows: FeedRow[] = Array.from({ length: 50 }, (_, idx) => ({
        id: `hist_page_${idx}`,
        kind: "assistant",
        text: { base: 0, value: `Historical row ${idx}` },
      }));
      const prepended = [...pageRows, ...baseRows];
      for (let r = 0; r < warmup + repeats; r += 1) {
        const t0 = performance.now();
        const batch = planRowBatch(baseRows, prepended, 10);
        const elapsed = performance.now() - t0;
        expect(batch?.ops).toHaveLength(1);
        expect(batch?.ops[0]?.op).toBe("insert");
        if (r >= warmup) headPrependSamples.push(elapsed);
      }

      expect(totalBatchesSent).toBe(textDeltas + 1);
      if (perfMode) {
        results.push({
          size,
          mappedRows: baseRows.length,
          textDeltas,
          batchesSent: totalBatchesSent,
          idsChangedFalseCount,
          senderTextMs: percentileStats(senderTextSamples),
          planTextMs: percentileStats(planTextSamples),
          mapAndPlanMs: percentileStats(mapAndPlanSamples),
          tailAppend15Ms: percentileStats(tailAppendSamples),
          headPrepend50Ms: percentileStats(headPrependSamples),
        });
      }
    }

    if (perfMode) {
      console.log("NATIVE_FEED_PERF=" + JSON.stringify(results));
    }
  }, 60_000);
});
