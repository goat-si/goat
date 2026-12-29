import { describe, expect, it } from "vitest";
import { newestSeqGapBefore, recordResolvedGapBefore } from "./threadSync.ts";
import { planReadOlder } from "./threadCommands.ts";

describe("projectThreadBranches", () => {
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
    const read = { threadId: "t1", machine: undefined, limit: 100 };
    const thread = { hasOlder: true, childHasOlder: true, pageReqId: null };
    const plan = planReadOlder({ ...read, reqId: "p1", thread: { ...thread, lines: sparse } });
    expect(plan).toEqual({
      kind: "send",
      cursor: undefined,
      frame: { type: "read_page", reqId: "p1", threadId: "t1", before: 50, limit: 100, includeInherited: true },
    });
    // Linear threads (including folded settled turns) are unaffected by internal seq gaps.
    expect(newestSeqGapBefore([{ seq: 1 }, { seq: 2 }, { seq: 10 }], [{ fromSeq: 3, toSeq: 9 }])).toBeNull();

    // Skipped unknown event tags inside a gap: once `read_page(before: 50)` returns without seq 49,
    // `recordResolvedGapBefore` records 50 so pagination advances monotonically instead of looping.
    const afterSkippedPage = [...sparse.slice(0, 4), { seq: 20, type: "run.finished" }, ...sparse.slice(4)];
    const cleared1 = recordResolvedGapBefore(afterSkippedPage, 50, undefined);
    expect(cleared1).toEqual([50]);
    expect(newestSeqGapBefore(afterSkippedPage, undefined, cleared1)).toBe(20);
    const cleared2 = recordResolvedGapBefore(afterSkippedPage, 20, cleared1);
    expect(cleared2).toEqual([50, 20]);
    expect(newestSeqGapBefore(afterSkippedPage, undefined, cleared2)).toBeNull();

    // When the oldest seq (e.g. 500) was already cleared after an all-skipped page, planReadOlder
    // stops cleanly instead of falling back to 500 or 1.
    expect(planReadOlder({
      ...read, reqId: "p-stop",
      thread: { ...thread, lines: [{ seq: 500, type: "branch.switched" }], clearedGapBefores: [500] },
    })).toBeNull();

    // Forked thread with all local lines loaded (no local gap) and inherited.status === "pending"
    // must still plan `before: 1, includeInherited: true` to load the first inherited page.
    expect(planReadOlder({
      ...read, reqId: "p-inh",
      thread: {
        ...thread, lines: [{ seq: 1, type: "thread.created" }, { seq: 2, type: "branch.switched" }],
        inherited: { status: "pending" },
      },
    })).toEqual({
      kind: "send",
      cursor: undefined,
      frame: { type: "read_page", reqId: "p-inh", threadId: "t1", before: 1, limit: 100, includeInherited: true },
    });
  });
});
