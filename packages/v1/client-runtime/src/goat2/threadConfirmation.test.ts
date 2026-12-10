import { describe, expect, it } from "@effect/vitest";
import type { LogLine, NativeAgentSummary, ThreadCard, TurnItem } from "@goat2/contracts-rs";
import {
  clearGoat2ConfirmedClientRequestIdsForTests,
  getGoat2ProjectionFollowUpMode,
  hasGoat2ConfirmedClientRequestId,
  recordGoat2ProjectionClientRequestIds,
  recordGoat2ProjectionFollowUpMode,
} from "@goat2/client/thread-confirmation";
import { applyItemStarted, applyThreadCaughtUp, applyThreadEvents, emptyThreadState, projectGoat2Thread } from "./threadProjection.ts";

describe("threadConfirmation adapter (WeakMap + independent LRU)", () => {
  it("resolves via projection/messages WeakMaps and evicts clientRequestId and followUpMode LRUs independently", () => {
    clearGoat2ConfirmedClientRequestIdsForTests();

    const p1 = { messages: { tag: 1 } };
    const p2 = { messages: { tag: 2 } };
    recordGoat2ProjectionClientRequestIds(p1, p1.messages, new Set(["weak-only"]));
    expect(
      hasGoat2ConfirmedClientRequestId({
        environmentId: "env-a",
        threadId: "t-missing",
        projection: p1,
        clientRequestId: "weak-only",
      }),
    ).toBe(true);
    expect(
      hasGoat2ConfirmedClientRequestId({
        environmentId: "env-a",
        threadId: "t-missing",
        projection: { messages: p1.messages },
        clientRequestId: "weak-only",
      }),
    ).toBe(true);

    // Fill 129 distinct threads in clientRequestIds -> oldest thread (t-0) evicted, t-1..t-128 kept
    for (let i = 0; i < 129; i++) {
      recordGoat2ProjectionClientRequestIds({}, null, new Set([`req-${i}`]), {
        environmentId: "env-lru",
        threadId: `t-${i}`,
      });
    }
    expect(
      hasGoat2ConfirmedClientRequestId({
        environmentId: "env-lru",
        threadId: "t-0",
        clientRequestId: "req-0",
      }),
    ).toBe(false);
    expect(
      hasGoat2ConfirmedClientRequestId({
        environmentId: "env-lru",
        threadId: "t-1",
        clientRequestId: "req-1",
      }),
    ).toBe(true);

    // Fill 129 distinct threads in followUpModes -> evicts oldest follow-up mode only, leaving clientRequestIds intact
    for (let i = 0; i < 129; i++) {
      recordGoat2ProjectionFollowUpMode({}, i % 2 === 0 ? "steer" : "followup", "env-lru", `f-${i}`);
    }
    expect(getGoat2ProjectionFollowUpMode(null, "env-lru", "f-0")).toBeUndefined();
    expect(getGoat2ProjectionFollowUpMode(null, "env-lru", "f-1")).toBe("followup");
    expect(
      hasGoat2ConfirmedClientRequestId({
        environmentId: "env-lru",
        threadId: "t-1",
        clientRequestId: "req-1",
      }),
    ).toBe(true);

    // Projection WeakMap still wins over thread fallback
    recordGoat2ProjectionFollowUpMode(p2, "steer", "env-lru", "f-1");
    expect(getGoat2ProjectionFollowUpMode(p2, "env-lru", "f-1")).toBe("steer");

    clearGoat2ConfirmedClientRequestIdsForTests();
    expect(
      hasGoat2ConfirmedClientRequestId({
        environmentId: "env-lru",
        threadId: "t-1",
        clientRequestId: "req-1",
      }),
    ).toBe(false);
  });
});

describe("runtime child wake timing and map-lifecycle invariants", () => {
  const AT = (s: number) => `2026-12-08T00:00:${String(s).padStart(2, "0")}.000Z`;
  const makeLine = <T extends LogLine["type"]>(
    seq: number,
    body: Extract<LogLine, { type: T }>,
  ): LogLine => ({ ...body, v: 1, seq, at: body.at ?? AT(seq) });

  const created = makeLine(1, {
    type: "thread.created",
    kind: "human",
    title: "Parent",
    projectId: "proj-1",
    botId: null,
    parent: null,
    engine: {
      providerInstanceId: "codex",
      modelSelection: { instanceId: "codex", model: "gpt-5" },
      runtimeMode: "full-access",
      cwd: "/repo",
    },
    followUpMode: "steer",
    v: 1,
    seq: 1,
    at: AT(1),
  });

  it("classifies report-before-accept as notification, keeps report-after-accept as user_message, and clears report map on child restart", () => {
    // 1. Report AFTER input.accepted (without wake header): runtime captures status at accept time -> stays user_message
    const afterAcceptState = applyThreadEvents(emptyThreadState("p1"), "p1", [
      created,
      makeLine(2, {
        type: "input.accepted",
        inputId: "w-after",
        from: { kind: "child", threadId: "c1" },
        mode: "followup",
        text: "plain follow-up",
        clientRequestId: "cr-1",
        v: 1,
        seq: 2,
        at: AT(2),
      }),
      makeLine(3, {
        type: "child.reported",
        childThreadId: "c1",
        childRunId: "rc1",
        status: "completed",
        summary: "ok",
        childCursor: { epoch: "ep-1", seq: 1 },
        v: 1,
        seq: 3,
        at: AT(3),
      }),
      makeLine(4, {
        type: "run.started",
        runId: "r1",
        inputIds: ["w-after"],
        generation: 1,
        engineRef: null,
        v: 1,
        seq: 4,
        at: AT(4),
      }),
    ]);
    const afterAcceptProj = projectGoat2Thread(afterAcceptState);
    expect(afterAcceptProj.turnItems.some((item) => item.type === "notification")).toBe(false);
    expect(
      afterAcceptProj.turnItems.some((item) => item.type === "user_message" && item.text === "plain follow-up"),
    ).toBe(true);

    // 2. Restart (newer child.started) clears prior child.reported so a subsequent non-header child input stays user_message
    const restartState = applyThreadEvents(emptyThreadState("p1"), "p1", [
      created,
      makeLine(2, {
        type: "child.started",
        childThreadId: "c1",
        task: "round 1",
        byItemId: "mcp:r0:t1",
        v: 1,
        seq: 2,
        at: AT(2),
      }),
      makeLine(3, {
        type: "child.reported",
        childThreadId: "c1",
        childRunId: "rc1",
        status: "completed",
        summary: "ok",
        childCursor: { epoch: "ep-1", seq: 1 },
        v: 1,
        seq: 3,
        at: AT(3),
      }),
      makeLine(4, {
        type: "child.started",
        childThreadId: "c1",
        task: "round 2",
        byItemId: "mcp:r0:t2",
        v: 1,
        seq: 4,
        at: AT(4),
      }),
      makeLine(5, {
        type: "input.accepted",
        inputId: "w-post-restart",
        from: { kind: "child", threadId: "c1" },
        mode: "followup",
        text: "progress note",
        clientRequestId: "cr-2",
        v: 1,
        seq: 5,
        at: AT(5),
      }),
      makeLine(6, {
        type: "run.started",
        runId: "r2",
        inputIds: ["w-post-restart"],
        generation: 1,
        engineRef: null,
        v: 1,
        seq: 6,
        at: AT(6),
      }),
    ]);
    const restartProj = projectGoat2Thread(restartState);
    expect(restartProj.turnItems.some((item) => item.type === "notification")).toBe(false);
    expect(
      restartProj.turnItems.some((item) => item.type === "user_message" && item.text === "progress note"),
    ).toBe(true);
  });

  it("matches deterministic expected outputs across child restart, remote-scoped IDs, equal-timestamp tie-breaks, and live native reopening", () => {
    const remoteParentId = "goat2-remote:peer-studio:p1";
    const remoteChildCard: ThreadCard = {
      id: "c-remote",
      kind: "worker",
      title: "Remote Worker",
      projectId: "proj-1",
      botId: null,
      parent: { threadId: "p1", byItemId: "mcp:r1:t1" },
      machine: { nodeId: "peer-studio", name: "Mac Studio" },
      engine: {
        providerInstanceId: "codex",
        modelSelection: { instanceId: "codex", model: "gpt-5" },
        runtimeMode: "full-access",
        cwd: "/repo",
      },
      engineRef: null,
      status: "idle",
      needsYou: null,
      latestRunOutcome: "completed",
      latestRunCompletedAt: AT(3),
      latestAnswerExcerpt: "old summary",
      children: { total: 0, running: 0, needsYou: 0 },
      followUpMode: "steer",
      archivedAt: null,
      updatedAt: AT(3),
      epoch: "ep-1",
      appliedSeq: 3,
      cardSeq: 3,
    };

    const nativeRunningSummary: NativeAgentSummary = {
      driver: "codex",
      subagentId: "nat-tie",
      runId: "r1",
      status: "running",
      title: "Tie Agent",
      task: "check tie",
      model: "gpt-5",
      firstSeq: 5,
      lastSeq: 5,
      firstAt: AT(5),
      lastAt: AT(6),
    };
    const nativeCompletedItem: TurnItem = {
      id: "item-nat-tie",
      threadId: "p1",
      runId: "r1",
      providerThreadId: null,
      providerTurnId: null,
      nativeItemRef: null,
      parentItemId: null,
      ordinal: 1,
      status: "completed",
      title: null,
      startedAt: AT(5),
      completedAt: AT(6),
      updatedAt: AT(6),
      type: "subagent",
      origin: "provider_native",
      subagentId: "nat-tie",
      driver: "codex",
      providerInstanceId: "codex",
      childThreadId: null,
      prompt: "",
      result: "tie winner",
    };
    const reopenedBaseItem: Extract<TurnItem, { type: "subagent" }> = {
      id: "item-nat-reopen",
      threadId: "p1",
      runId: "r1",
      providerThreadId: null,
      providerTurnId: null,
      nativeItemRef: null,
      parentItemId: null,
      ordinal: 2,
      status: "completed",
      title: "Reopenable",
      startedAt: AT(2),
      completedAt: AT(4),
      updatedAt: AT(4),
      type: "subagent",
      origin: "provider_native",
      subagentId: "nat-reopen",
      driver: "codex",
      providerInstanceId: "codex",
      childThreadId: null,
      prompt: "initial prompt",
      result: "done once",
    };
    const liveReopenItem: TurnItem = {
      ...reopenedBaseItem,
      status: "running",
      title: null,
      prompt: "",
      result: null,
      startedAt: AT(8),
      completedAt: null,
      updatedAt: AT(9),
    };

    let state = applyThreadEvents(emptyThreadState(remoteParentId), remoteParentId, [
      created,
      makeLine(2, {
        type: "child.started",
        childThreadId: "c-remote",
        task: "round 1",
        byItemId: "mcp:r1:t1",
        v: 1,
        seq: 2,
        at: AT(2),
      }),
      makeLine(3, {
        type: "child.reported",
        childThreadId: "c-remote",
        childRunId: "rc-1",
        status: "completed",
        summary: "round 1 done",
        childCursor: { epoch: "ep-1", seq: 2 },
        v: 1,
        seq: 3,
        at: AT(3),
      }),
      // Checkpoint wake for round 1 (must resolve remote-scoped childThreadId in notification source)
      makeLine(4, {
        type: "input.accepted",
        inputId: "in-wake-remote",
        from: { kind: "child", threadId: "c-remote" },
        mode: "followup",
        text: '[child thread c-remote "Remote Worker" finished: completed]\nround 1 done',
        clientRequestId: "cr-wake-remote",
        v: 1,
        seq: 4,
        at: AT(4),
      }),
      // Equal seq=5 and equal timestamp AT(6): terminal item.completed beats non-terminal summary
      makeLine(5, {
        type: "item.completed",
        runId: "r1",
        engineLocator: null,
        item: nativeCompletedItem,
        v: 1,
        seq: 5,
        at: AT(6),
      }),
      makeLine(6, {
        type: "item.completed",
        runId: "r1",
        engineLocator: null,
        item: reopenedBaseItem,
        v: 1,
        seq: 6,
        at: AT(6),
      }),
      // Newer child.started at AT(7) after stale card completion AT(3) -> keeps running
      makeLine(7, {
        type: "child.started",
        childThreadId: "c-remote",
        task: "round 2",
        byItemId: "mcp:r2:t2",
        v: 1,
        seq: 7,
        at: AT(7),
      }),
      // Duplicate older seq child.started must be ignored
      makeLine(2, {
        type: "child.started",
        childThreadId: "c-remote",
        task: "stale dup",
        byItemId: "mcp:r1:t1",
        v: 1,
        seq: 2,
        at: AT(2),
      }),
    ]);
    state = applyThreadCaughtUp(state, {
      type: "thread_caught_up",
      subId: "s1",
      threadId: remoteParentId,
      cursor: { epoch: "ep-1", seq: 7 },
      nativeAgents: [nativeRunningSummary],
    });
    state = applyItemStarted(state, {
      type: "item_started",
      subId: "s1",
      threadId: remoteParentId,
      item: liveReopenItem,
    });

    const proj = projectGoat2Thread(state, { childCards: [remoteChildCard] });
    const scopedChildId = "goat2-remote:peer-studio:c-remote";

    // 1. Restarted child stays running despite stale completed card at AT(3), with scoped remote ID
    const childSubagent = proj.subagents.find((s) => String(s.id) === scopedChildId);
    expect(childSubagent).toMatchObject({
      id: scopedChildId,
      childThreadId: scopedChildId,
      status: "running",
      prompt: "round 2",
      title: "Remote Worker",
    });

    // 2. Notification carries remote-scoped childThreadId and taskIds
    const wakeNotice = proj.turnItems.find((item) => item.type === "notification");
    expect(wakeNotice).toMatchObject({
      type: "notification",
      outcome: "completed",
      summary: 'Delegated task "Remote Worker" finished',
      source: {
        kind: "delegated_task",
        taskIds: [scopedChildId],
        childThreadId: scopedChildId,
      },
    });

    // 3. Equal-seq & equal-timestamp tie-break: completed wins over running, keeping metadata from summary
    const tieAgent = proj.subagents.find((s) => String(s.id) === "nat-tie");
    expect(tieAgent).toMatchObject({
      id: "nat-tie",
      status: "completed",
      title: "Tie Agent",
      prompt: "check tie",
      model: "gpt-5",
      result: "tie winner",
    });

    // 4. Live reopening: newer live item reopens completed -> running, retaining title/prompt and earliest startedAt
    const reopenedAgent = proj.subagents.find((s) => String(s.id) === "nat-reopen");
    expect(reopenedAgent).toMatchObject({
      id: "nat-reopen",
      status: "running",
      title: "Reopenable",
      prompt: "initial prompt",
    });
    expect(String(reopenedAgent?.startedAt)).toContain("2026-12-08T00:00:02");
    expect(String(reopenedAgent?.updatedAt)).toContain("2026-12-08T00:00:09");
  });
});
