import { describe, expect, it } from "vitest";
import type { LogLine } from "@goat2/contracts-rs";
import { EMPTY_BRANCH_PROJECTION, projectThreadBranches } from "./branchTree.ts";
import { newestSeqGapBefore, recordResolvedGapBefore } from "./threadSync.ts";
import { planReadOlder } from "./threadCommands.ts";

const TS = "2026-12-16T00:00:00Z";

function makeTurn(startSeq: number, runId: string, inputId: string, text: string): LogLine[] {
  return [
    {
      v: 1,
      seq: startSeq,
      at: TS,
      type: "input.accepted",
      inputId,
      clientRequestId: `req_${inputId}`,
      from: { kind: "user" },
      text,
      mode: "steer",
      attachments: [],
      startsRun: true,
    },
    {
      v: 1,
      seq: startSeq + 1,
      at: TS,
      type: "run.started",
      runId,
      inputIds: [inputId],
      generation: 1,
      engineRef: null,
    },
    {
      v: 1,
      seq: startSeq + 2,
      at: TS,
      type: "input.delivered",
      inputId,
      runId,
      as: "turn",
      outcome: "accepted",
    },
    {
      v: 1,
      seq: startSeq + 3,
      at: TS,
      type: "run.finished",
      runId,
      outcome: "completed",
    },
  ];
}

describe("projectThreadBranches", () => {
  it("returns EMPTY_BRANCH_PROJECTION singleton with zero work for linear threads", () => {
    const lines: LogLine[] = [...makeTurn(2, "run_1", "in_1", "Hello"), ...makeTurn(6, "run_2", "in_2", "Next")];
    const result = projectThreadBranches(lines);
    expect(result).toBe(EMPTY_BRANCH_PROJECTION);
    expect(result.hasBranches).toBe(false);
    expect(result.visibleLineSeqs).toBeNull();
  });

  it("tracks sibling < 1/2 > switchers, nested MRU leaves, and active-branch line masking", () => {
    const lines: LogLine[] = [
      ...makeTurn(2, "run_1", "in_1", "Build X"),
      ...makeTurn(6, "run_2", "in_2", "Use SQLite"),
      ...makeTurn(10, "run_3", "in_3", "Add index"),
      {
        v: 5,
        seq: 14,
        at: TS,
        type: "branch.switched",
        activeHeadRunId: "run_1",
        previousHeadRunId: "run_3",
        rewoundBeforeRunId: "run_2",
        executionMode: "context_carryover",
      },
      ...makeTurn(15, "run_4", "in_4", "Use Postgres"),
    ];

    const onBranch2 = projectThreadBranches(lines);
    expect(onBranch2.hasBranches).toBe(true);
    expect(onBranch2.activeHeadRunId).toBe("run_4");
    expect([...onBranch2.activeRunIds]).toEqual(["run_4", "run_1"]);
    expect(onBranch2.rejoinRunId).toBeNull();

    const switcher = onBranch2.siblingsByRunId.get("run_4");
    expect(switcher).toEqual({
      runId: "run_4",
      index: 2,
      total: 2,
      siblings: ["run_2", "run_4"],
      prevRunId: "run_2",
      nextRunId: null,
    });
    expect(onBranch2.siblingsByRunId.has("run_1")).toBe(false);
    // Branch 1 lines (seq 6..13) are hidden; Branch 2 lines (seq 15..18) and shared prefix (seq 2..5) are visible.
    expect(onBranch2.visibleLineSeqs?.has(2)).toBe(true);
    expect(onBranch2.visibleLineSeqs?.has(6)).toBe(false);
    expect(onBranch2.visibleLineSeqs?.has(10)).toBe(false);
    expect(onBranch2.visibleLineSeqs?.has(15)).toBe(true);

    // Rewound-without-sending state offers rejoinRunId pointing at MRU leaf (run_4).
    const rewoundLines: LogLine[] = [
      ...lines,
      {
        v: 5,
        seq: 19,
        at: TS,
        type: "branch.switched",
        activeHeadRunId: "run_1",
        previousHeadRunId: "run_4",
        rewoundBeforeRunId: "run_4",
        executionMode: "context_carryover",
      },
    ];
    const rewound = projectThreadBranches(rewoundLines);
    expect(rewound.activeHeadRunId).toBe("run_1");
    expect(rewound.rejoinRunId).toBe("run_4");
    expect(rewound.rewoundBeforeRunId).toBe("run_4");
  });

  it("handles rewind to root, accepted steer delivery, and nested MRU selection", () => {
    const lines: LogLine[] = [
      ...makeTurn(2, "r1", "in1", "First root prompt"),
      {
        v: 1,
        seq: 6,
        at: TS,
        type: "input.accepted",
        inputId: "in1_steer",
        from: { kind: "user" },
        mode: "steer",
        text: "Mid-run steer",
        clientRequestId: "c-steer",
      },
      {
        v: 1,
        seq: 7,
        at: TS,
        type: "input.delivered",
        inputId: "in1_steer",
        runId: "r1",
        as: "steer",
        outcome: "accepted",
      },
      {
        v: 5,
        seq: 8,
        at: TS,
        type: "branch.switched",
        activeHeadRunId: null,
        previousHeadRunId: "r1",
        rewoundBeforeRunId: "r1",
        executionMode: "fresh_root",
      },
    ];
    const atRoot = projectThreadBranches(lines);
    expect(atRoot.hasBranches).toBe(true);
    expect(atRoot.activeHeadRunId).toBeNull();
    expect(atRoot.activeRunIds.size).toBe(0);
    expect(atRoot.rejoinRunId).toBe("r1");

    const withBranch2: LogLine[] = [
      ...lines,
      ...makeTurn(9, "r2", "in2", "Second root prompt"),
      ...makeTurn(13, "r3", "in3", "Follow-up on root 2"),
      {
        v: 5,
        seq: 17,
        at: TS,
        type: "branch.switched",
        activeHeadRunId: "r1",
        previousHeadRunId: "r3",
        executionMode: "context_carryover",
      },
    ];
    const backToR1 = projectThreadBranches(withBranch2);
    expect(backToR1.activeHeadRunId).toBe("r1");
    expect(backToR1.activeRunIds).toEqual(new Set(["r1"]));
    expect(backToR1.visibleLineSeqs?.has(6)).toBe(true);
    expect(backToR1.siblingsByRunId.get("r1")).toEqual({
      runId: "r1",
      index: 1,
      total: 2,
      siblings: ["r1", "r2"],
      prevRunId: null,
      nextRunId: "r2",
    });
  });

  it("keeps sparse branched replays pageable past seq 1 while ignoring linear folded-turn gaps", () => {
    // Sparse branched replay includes seq 1 (ThreadCreated) + seq 2..4 (branch A) + seq 50 (branch.switched).
    const sparse = [
      { seq: 1, type: "thread.created" },
      { seq: 2, type: "input.accepted" },
      { seq: 3, type: "run.started" },
      { seq: 4, type: "run.finished" },
      { seq: 50, type: "branch.switched" },
    ];
    expect(newestSeqGapBefore(sparse)).toBe(50);
    const plan = planReadOlder({
      thread: { hasOlder: true, childHasOlder: true, pageReqId: null, lines: sparse },
      threadId: "t1",
      machine: undefined,
      reqId: "p1",
      limit: 100,
    });
    expect(plan).toEqual({
      kind: "send",
      cursor: undefined,
      frame: { type: "read_page", reqId: "p1", threadId: "t1", before: 50, limit: 100, includeInherited: true },
    });
    // Linear threads (including folded settled turns) are unaffected by internal seq gaps.
    expect(newestSeqGapBefore([{ seq: 1 }, { seq: 2 }, { seq: 10 }], [{ fromSeq: 3, toSeq: 9 }])).toBeNull();

    // Skipped unknown event tags inside a gap: once `read_page(before: 50)` returns without seq 49,
    // `recordResolvedGapBefore` records 50 so pagination advances monotonically instead of looping.
    const afterSkippedPage = [
      { seq: 1, type: "thread.created" },
      { seq: 2, type: "input.accepted" },
      { seq: 3, type: "run.started" },
      { seq: 4, type: "run.finished" },
      { seq: 20, type: "run.finished" },
      { seq: 50, type: "branch.switched" },
    ];
    const cleared1 = recordResolvedGapBefore(afterSkippedPage, 50, undefined);
    expect(cleared1).toEqual([50]);
    expect(newestSeqGapBefore(afterSkippedPage, undefined, cleared1)).toBe(20);
    const cleared2 = recordResolvedGapBefore(afterSkippedPage, 20, cleared1);
    expect(cleared2).toEqual([50, 20]);
    expect(newestSeqGapBefore(afterSkippedPage, undefined, cleared2)).toBeNull();

    // When the oldest seq (e.g. 500) was already cleared after an all-skipped page, planReadOlder
    // stops cleanly instead of falling back to 500 or 1.
    expect(
      planReadOlder({
        thread: {
          hasOlder: true,
          childHasOlder: true,
          pageReqId: null,
          lines: [{ seq: 500, type: "branch.switched" }],
          clearedGapBefores: [500],
        },
        threadId: "t1",
        machine: undefined,
        reqId: "p-stop",
        limit: 100,
      }),
    ).toBeNull();

    // Forked thread with all local lines loaded (no local gap) and inherited.status === "pending"
    // must still plan `before: 1, includeInherited: true` to load the first inherited page.
    expect(
      planReadOlder({
        thread: {
          hasOlder: true,
          childHasOlder: true,
          pageReqId: null,
          lines: [
            { seq: 1, type: "thread.created" },
            { seq: 2, type: "branch.switched" },
          ],
          inherited: { status: "pending" },
        },
        threadId: "t1",
        machine: undefined,
        reqId: "p-inh",
        limit: 100,
      }),
    ).toEqual({
      kind: "send",
      cursor: undefined,
      frame: { type: "read_page", reqId: "p-inh", threadId: "t1", before: 1, limit: 100, includeInherited: true },
    });
  });
});
