import { describe, expect, it } from "vitest";
import type { LogLine } from "@goat2/contracts-rs";
import { EMPTY_BRANCH_PROJECTION, projectThreadBranches } from "./branchTree.ts";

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
});
