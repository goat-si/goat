// Shared vectors with the phones: crates/goat2-client-wire/tests/priority_rows_golden.rs runs the same file through
// place_priority_rows.
import { describe, expect, it } from "vitest";
import { holdThreadPriorityRank, resolveThreadPriorityRank, type ThreadPriorityRank } from "@goat2/client/runtime/state/threadListPriority";
import { liftedPriorityRank } from "@goat2/client/runtime/state/launchFold";
import { sortByRankThenPrompt } from "@goat2/client/thread-sort";
import vectors from "../../../../crates/goat2-client-wire/tests/fixtures/priority-rows.json";

interface Row {
  readonly key: string;
  readonly promptedAtMs: number;
  readonly needsPerson?: boolean;
  readonly isRunning?: boolean;
  readonly isUnread?: boolean;
  readonly isFailed?: boolean;
  readonly isRemoteTask?: boolean;
  readonly isSettled?: boolean;
  readonly launchLift?: "approval" | "input" | "working" | "unseen";
}
interface Step { readonly released?: readonly string[]; readonly rows: readonly Row[]; readonly shown: readonly string[] }

const at = (ms: number) => new Date(ms).toISOString();

function rankOf(row: Row): ThreadPriorityRank | null {
  const status = row.isRunning ? "running" : row.isFailed ? "failed" : "completed";
  const thread = {
    runtime: { status },
    latestRun: { completedAt: at(2_000), status },
    lastVisitedAt: at(row.isUnread ? 1_999 : 2_000),
    ...(row.isRemoteTask ? { lineage: { relationshipToParent: null }, source: { launchedBy: { kind: "launch", via: "delegate_task", threadId: "p", environmentId: "other" } } } : {}),
  };
  return resolveThreadPriorityRank({ thread: thread as never, wokeAt: null, hasChildAttention: row.needsPerson === true });
}

describe("the rows of Priority, as the phones have them", () => {
  it.each(vectors.cases as unknown as ReadonlyArray<{ name: string; steps: readonly Step[] }>)("$name", ({ steps }) => {
    let holds = new Map<string, "settled" | null>();
    for (const { rows, shown, released = [] } of steps) {
      const ranks = new Map(rows.flatMap((row) => {
        const settledOverride = row.isSettled ? "settled" as const : null;
        const lifted = liftedPriorityRank(rankOf(row), row.launchLift);
        const rank = holdThreadPriorityRank({ rank: lifted, key: row.key, settledOverride, holds, released: released.includes(row.key) });
        return rank === null ? [] : [[row.key, rank] as const];
      }));
      const listed = rows.filter((row) => ranks.has(row.key)).map((row) => ({ ...row, createdAt: at(row.promptedAtMs) }));
      const sorted = sortByRankThenPrompt(listed, (row) => ranks.get(row.key) ?? 2, (row) => row.key);
      expect(sorted.map((row) => row.key)).toEqual(shown);
      holds = new Map(sorted.map((row) => [row.key, row.isSettled ? "settled" : null]));
    }
  });
});
