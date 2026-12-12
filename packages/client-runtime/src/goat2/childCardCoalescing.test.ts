import { describe, expect, it } from "vite-plus/test";
import type { ThreadCard } from "@goat2/contracts-rs";

import {
  clearGoat2ThreadCards,
  getGoat2ChildCards,
  onGoat2ChildCardsChange,
  recordGoat2ThreadCards,
} from "./threadRegistry.ts";
import { encodeRemoteMachineThreadId } from "./remoteThreadIdentity.ts";

function makeCard(id: string, parentId?: string, status: ThreadCard["status"] = "running"): ThreadCard {
  return {
    id,
    title: id,
    kind: "user",
    status,
    createdAt: "2026-12-12T00:00:00.000Z",
    updatedAt: "2026-12-12T00:00:00.000Z",
    projectId: "proj-1",
    botId: null,
    parent: parentId ? { threadId: parentId, runId: "run-1" } : null,
    launchedBy: null,
    sideChatOf: null,
    forkedFrom: null,
    activeRunId: status === "running" ? `run-${id}` : null,
    activeRunStartedAt: status === "running" ? "2026-12-12T00:00:00.000Z" : null,
    latestRunCompletedAt: status === "idle" ? "2026-12-12T00:01:00.000Z" : null,
    latestRunOutcome: status === "idle" ? "completed" : null,
    latestAnswerExcerpt: null,
    unreadCount: 0,
    openAsks: 0,
    needsYou: null,
    archivedAt: null,
    pinnedAt: null,
    settledAt: null,
    snoozedUntil: null,
    fenced: null,
    appliedSeq: 1,
    cardSeq: 1,
    followUpMode: "steer",
    engine: {
      providerInstanceId: "codex",
      modelSelection: { instanceId: "codex", model: "gpt-6.1-terra", options: [] },
      runtimeMode: "full-access",
      cwd: "/repo",
    },
    engineRef: null,
    workspace: null,
    machine: null,
    pullRequest: null,
    startHold: null,
    runStop: null,
    botWorkKind: null,
  } as unknown as ThreadCard;
}

describe("recordGoat2ThreadCards batching", () => {
  it("notifies parent childCardListeners once per cards_changed batch instead of once per child", () => {
    const wire = {} as Parameters<typeof recordGoat2ThreadCards>[0];
    let notifications = 0;
    const stop = onGoat2ChildCardsChange(wire, "thr_parent", () => {
      notifications += 1;
    });

    try {
      const batch = Array.from({ length: 12 }, (_, idx) =>
        makeCard(`thr_child_${idx}`, "thr_parent", idx % 2 === 0 ? "running" : "idle"),
      );
      recordGoat2ThreadCards(wire, batch);
      expect(notifications).toBe(1);

      // Pure running-child excerpt updates stay silent across a batch.
      const excerptOnly = batch
        .filter((card) => card.status === "running")
        .map((card) => ({ ...card, latestAnswerExcerpt: "streaming token update" }));
      recordGoat2ThreadCards(wire, excerptOnly);
      expect(notifications).toBe(1);
    } finally {
      stop();
      clearGoat2ThreadCards(wire);
    }
  });

  it("batches a remote coordinator's children the same way and leaves its child list as it was on excerpt-only ticks", () => {
    const wire = {} as Parameters<typeof recordGoat2ThreadCards>[0];
    const lidge = { nodeId: "uuid-lidge", name: "lidge" } as NonNullable<ThreadCard["machine"]>;
    const remoteParent = encodeRemoteMachineThreadId("uuid-lidge", "thr_parent");
    let remoteNotifications = 0;
    let localNotifications = 0;
    const stopRemote = onGoat2ChildCardsChange(wire, remoteParent, () => {
      remoteNotifications += 1;
    });
    // A local thread with the same id is a different parent.
    const stopLocal = onGoat2ChildCardsChange(wire, "thr_parent", () => {
      localNotifications += 1;
    });

    try {
      const batch = Array.from({ length: 47 }, (_, idx) => ({
        ...makeCard(`thr_child_${idx}`, "thr_parent", "running"),
        machine: lidge,
      }));
      recordGoat2ThreadCards(wire, batch);
      expect(remoteNotifications).toBe(1);
      const listed = getGoat2ChildCards(wire, remoteParent);
      expect(listed.map((card) => card.id)).toEqual(batch.map((card) => card.id));
      expect(getGoat2ChildCards(wire, "thr_parent")).toEqual([]);

      recordGoat2ThreadCards(
        wire,
        batch.map((card) => ({ ...card, latestAnswerExcerpt: "streaming token update" })),
      );
      expect(remoteNotifications).toBe(1);
      expect(getGoat2ChildCards(wire, remoteParent)[0]?.latestAnswerExcerpt).toBe("streaming token update");

      recordGoat2ThreadCards(
        wire,
        batch.map((card) => ({ ...card, status: "idle", activeRunId: null }) as unknown as ThreadCard),
      );
      expect(remoteNotifications).toBe(2);
      expect(localNotifications).toBe(0);
    } finally {
      stopRemote();
      stopLocal();
      clearGoat2ThreadCards(wire);
    }
  });
});
