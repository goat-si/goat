import { describe, expect, it } from "@effect/vitest";
import {
  type OrchestrationV2ProjectedTurnItem,
  type OrchestrationV2ThreadProjection,
} from "@goat/contracts";

import {
  buildBoundedThreadProjection,
  COMPACT_OLDER_THREAD_USER_TURN_LIMIT,
  COMPACT_THREAD_HISTORY_PAGE_POLICY,
  olderThreadHistoryBasePolicy,
  selectHistoryPageFromCursor,
  threadHistoryPagePolicy,
} from "./threadHistoryPaging.ts";
import { makeRow, makeTurnStart, NOW, THREAD } from "./threadHistoryPaging.testkit.ts";

function makeProjection(
  visibleTurnItems: ReadonlyArray<OrchestrationV2ProjectedTurnItem>,
): OrchestrationV2ThreadProjection {
  return {
    thread: {
      id: THREAD,
      projectId: "project-1",
      title: "Compact mobile pagination thread",
      createdAt: NOW,
      updatedAt: NOW,
      archivedAt: null,
      deletedAt: null,
      worktreePath: null,
      branch: null,
      providerInstanceId: null,
      modelSelection: null,
      runtimeMode: "full-access",
      interactionMode: "default",
      createdBy: "user",
      creationSource: "mobile",
      parentThreadId: null,
      forkedFrom: null,
      origin: null,
      lastVisitedAt: null,
      snoozedUntil: null,
      settledOverride: null,
      pinnedAt: null,
      goal: null,
      pullRequests: [],
    },
    runs: [],
    attempts: [],
    nodes: [],
    messages: [],
    turnItems: visibleTurnItems.map((row) => row.item),
    visibleTurnItems: [...visibleTurnItems],
    plans: [],
    checkpoints: [],
    contextHandoffs: [],
    runtimeRequests: [],
    providerThreads: [],
    providerSessions: [],
    providerTurns: [],
    subagents: [],
    updatedAt: NOW,
  } as unknown as OrchestrationV2ThreadProjection;
}

describe("compact mobile threadHistoryPaging", () => {
  it("caps compact mobile tail snapshots to fewer turns and bytes while keeping cursor paging intact", () => {
    const rows = Array.from({ length: 12 }, (_, turn) => [
      makeTurnStart(turn * 2, "user"),
      makeRow(turn * 2 + 1),
    ]).flat();
    const projection = makeProjection(rows);

    const bounded = buildBoundedThreadProjection({
      projection,
      snapshotSequence: 12,
      policy: threadHistoryPagePolicy(true),
    });

    expect(bounded.hasMoreHistory).toBe(true);
    expect(bounded.historyCursor).not.toBeNull();
    expect(bounded.projection.visibleTurnItems).toHaveLength(
      COMPACT_THREAD_HISTORY_PAGE_POLICY.maxUserTurns * 2,
    );
    expect(bounded.projection.visibleTurnItems[0]?.sourceItemId).toBe(
      rows[(12 - COMPACT_THREAD_HISTORY_PAGE_POLICY.maxUserTurns) * 2]?.sourceItemId,
    );

    const olderPage = selectHistoryPageFromCursor({
      items: rows,
      cursor: bounded.historyCursor!,
      snapshotSequence: 12,
      policy: olderThreadHistoryBasePolicy(true),
    });
    expect(olderPage.items).toHaveLength(COMPACT_OLDER_THREAD_USER_TURN_LIMIT * 2);
    expect(olderPage.hasMoreHistory).toBe(false);
  });
});
