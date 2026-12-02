import { describe, expect, it } from "vitest";
import { botTaskBucket, compareBotTasks, sortBotTasks, workerThreads } from "./cardSelectors.ts";
import { emptyState, type HostState } from "./store.ts";
import type { ThreadCard } from "./wire.ts";

function makeCard(id: string, patch: Partial<ThreadCard> = {}): ThreadCard {
  return {
    id,
    kind: "worker",
    title: `Task ${id}`,
    projectId: null,
    botId: "main",
    parent: null,
    engine: {
      providerInstanceId: "codex",
      modelSelection: { instanceId: "codex", model: "gpt-6.1-sol" },
      runtimeMode: "full-access",
      cwd: "/repo",
    },
    engineRef: null,
    status: "idle",
    needsYou: null,
    latestAnswerExcerpt: "",
    children: { running: 0, total: 0 },
    followUpMode: "steer",
    archivedAt: null,
    updatedAt: "2026-12-01T10:00:00Z",
    epoch: "e1",
    appliedSeq: 1,
    cardSeq: 1,
    ...patch,
  } as ThreadCard;
}

function stateWith(cards: ThreadCard[]): HostState {
  const map: Record<string, ThreadCard> = {};
  for (const c of cards) map[c.id] = c;
  return { ...emptyState(), cards: map };
}

describe("cardSelectors workerThreads & bot task priority", () => {
  it("includes both parent.threadId and launchedBy.threadId workers, deduplicates shared ownership, and excludes archived or self cards", () => {
    const botThreadId = "t-bot-main";
    const localSubagent = makeCard("t-sub", {
      parent: { threadId: botThreadId, byItemId: "item-1" },
      updatedAt: "2026-12-01T10:01:00Z",
    });
    const launchedWorker = makeCard("t-launched", {
      kind: "user",
      launchedBy: {
        kind: "launch",
        threadId: botThreadId,
        environmentId: null,
        environmentLabel: null,
        threadTitle: "Main Bot",
        via: "thread_launch",
      },
      updatedAt: "2026-12-01T10:02:00Z",
    });
    const remoteTaskCreate = makeCard("t-remote", {
      machine: { nodeId: "peer-1", name: "Studio Mac" },
      launchedBy: {
        kind: "launch",
        threadId: botThreadId,
        environmentId: "env-local",
        environmentLabel: "Laptop",
        threadTitle: "Main Bot",
        via: "delegate_task",
      },
      updatedAt: "2026-12-01T10:03:00Z",
    });
    const bothParentAndLauncher = makeCard("t-both", {
      parent: { threadId: botThreadId, byItemId: "item-2" },
      launchedBy: {
        kind: "launch",
        threadId: botThreadId,
        environmentId: null,
        environmentLabel: null,
        threadTitle: "Main Bot",
      },
      updatedAt: "2026-12-01T10:04:00Z",
    });
    const archivedLaunched = makeCard("t-archived", {
      archivedAt: "2026-12-01T10:05:00Z",
      launchedBy: {
        kind: "launch",
        threadId: botThreadId,
        environmentId: null,
        environmentLabel: null,
        threadTitle: "Main Bot",
      },
    });
    const selfRef = makeCard(botThreadId, {
      kind: "bot",
      launchedBy: {
        kind: "launch",
        threadId: botThreadId,
        environmentId: null,
        environmentLabel: null,
        threadTitle: "Main Bot",
      },
    });
    const unrelated = makeCard("t-other", {
      launchedBy: {
        kind: "launch",
        threadId: "t-other-bot",
        environmentId: null,
        environmentLabel: null,
        threadTitle: "Other Bot",
      },
    });

    const state = stateWith([
      localSubagent,
      launchedWorker,
      remoteTaskCreate,
      bothParentAndLauncher,
      archivedLaunched,
      selfRef,
      unrelated,
    ]);

    const workers = workerThreads(state, botThreadId);
    expect(workers.map((c) => c.id)).toEqual(["t-both", "t-remote", "t-launched", "t-sub"]);
    // WeakMap cache returns identical reference for repeated reads on unchanged cards.
    expect(workerThreads(state, botThreadId)).toBe(workers);
  });

  it("sorts flat Bot Home tasks by needs_you -> failed -> running -> done (newest first within each group)", () => {
    const botThreadId = "t-bot";
    const cards = [
      makeCard("done-old", { status: "idle", updatedAt: "2026-12-01T08:00:00Z", parent: { threadId: botThreadId, byItemId: "1" } }),
      makeCard("done-new", { status: "idle", updatedAt: "2026-12-01T12:00:00Z", parent: { threadId: botThreadId, byItemId: "2" } }),
      makeCard("run-old", { status: "running", updatedAt: "2026-12-01T09:00:00Z", parent: { threadId: botThreadId, byItemId: "3" } }),
      makeCard("queued-new", { status: "queued", updatedAt: "2026-12-01T11:30:00Z", parent: { threadId: botThreadId, byItemId: "4" } }),
      makeCard("prep-failed", {
        status: "queued",
        workspace: { preparation: "failed" } as unknown as NonNullable<ThreadCard["workspace"]>,
        updatedAt: "2026-12-01T11:00:00Z",
        launchedBy: { kind: "launch", threadId: botThreadId, environmentId: null, environmentLabel: null, threadTitle: null },
      }),
      makeCard("failed-new", { status: "failed", updatedAt: "2026-12-01T11:45:00Z", parent: { threadId: botThreadId, byItemId: "5" } }),
      makeCard("needs-old", { status: "needs_you", updatedAt: "2026-12-01T07:00:00Z", parent: { threadId: botThreadId, byItemId: "6" } }),
      makeCard("needs-new", {
        status: "needs_you",
        updatedAt: "2026-12-01T10:30:00Z",
        launchedBy: { kind: "launch", threadId: botThreadId, environmentId: null, environmentLabel: null, threadTitle: null },
      }),
    ];

    expect(botTaskBucket(cards[4]!)).toBe("failed");
    expect(botTaskBucket(cards[3]!)).toBe("running");

    const fromSelector = workerThreads(stateWith(cards), botThreadId);
    const expectedOrder = [
      "needs-new",
      "needs-old",
      "failed-new",
      "prep-failed",
      "queued-new",
      "run-old",
      "done-new",
      "done-old",
    ];
    expect(fromSelector.map((c) => c.id)).toEqual(expectedOrder);
    expect(sortBotTasks(cards).map((c) => c.id)).toEqual(expectedOrder);
    expect([...cards].sort(compareBotTasks).map((c) => c.id)).toEqual(expectedOrder);
  });
});
