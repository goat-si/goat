import { describe, expect, it, vi } from "vitest";
import type { MachineRef } from "@goat2/contracts-rs";
import { HostClient } from "./host/client.ts";
import { item as makeItem, line as makeLine } from "./host/fakeHost.ts";
import { memoryStorage } from "./host/outbox.ts";
import { threadKey } from "./host/threadIdentity.ts";
import type { ConnectionState, Transport } from "./host/transport.ts";
import type { ClientFrame, HostFrame, LogLine, ThreadCard, TurnItem } from "./host/wire.ts";
import type { ServerProviderEntry } from "./providers/wire.ts";
import {
  deriveChildInputShells,
  deriveComposerTasksPresentation,
  derivePendingBackgroundWorkTasks,
  deriveStopAgentsTargetsForChildren,
  isDirectOrDelegatedChild,
  pendingBackgroundWorkHoldsTurn,
} from "./composer/threadComposerBanners.ts";
import { cardShell, type Goat2SidebarCard } from "./sidebar/cardShell.ts";
import { openSubagent } from "./sidebar/subagentIndex.ts";
import { stopDelegatedChildThread } from "./sidebar/threadMenu.ts";
import { deriveHandoffTimelineRuns } from "./timeline/ThreadStatusLineBanner.tsx";

class SeamTestTransport implements Transport {
  state: ConnectionState = "open";
  sent: ClientFrame[] = [];
  private frameCbs = new Set<(f: HostFrame) => void>();
  private stateCbs = new Set<(s: ConnectionState) => void>();
  send(frame: ClientFrame) {
    this.sent.push(frame);
    if (frame.type === "stop_thread") {
      queueMicrotask(() => {
        for (const cb of this.frameCbs) {
          cb({ type: "command_result", reqId: frame.reqId, ok: true, value: {} } as HostFrame);
        }
      });
    }
  }
  onFrame(cb: (f: HostFrame) => void) {
    this.frameCbs.add(cb);
    return () => {
      this.frameCbs.delete(cb);
    };
  }
  onState(cb: (s: ConnectionState) => void) {
    this.stateCbs.add(cb);
    return () => {
      this.stateCbs.delete(cb);
    };
  }
  close() {}
}

const PROVIDERS: ServerProviderEntry[] = [
  {
    instanceId: "claudeAgent",
    label: "Claude Agent",
    driver: "claudeAgent",
    kind: "builtin",
    enabled: true,
    models: [{ id: "claude-opus-4-6", label: "Claude Opus 4.6", supportsReasoning: true, defaultReasoningEffort: "high" }],
    status: {
      instanceId: "claudeAgent",
      driver: "claudeAgent",
      label: "Claude Agent",
      state: "ready",
      auth: { status: "authenticated" },
      quota: null,
      checkedAt: "2026-12-01T00:00:00Z",
      models: [],
    },
  },
  {
    instanceId: "codex",
    label: "Codex",
    driver: "codex",
    kind: "builtin",
    enabled: true,
    models: [{ id: "gpt-5", label: "GPT-5", supportsReasoning: true, defaultReasoningEffort: "high" }],
    status: {
      instanceId: "codex",
      driver: "codex",
      label: "Codex",
      state: "ready",
      auth: { status: "authenticated" },
      quota: null,
      checkedAt: "2026-12-01T00:00:00Z",
      models: [],
    },
  },
] as unknown as ServerProviderEntry[];

function makeCard(id: string, patch: Partial<ThreadCard> = {}): ThreadCard {
  return {
    id,
    kind: "user",
    title: `Thread ${id}`,
    projectId: null,
    botId: null,
    parent: null,
    engine: {
      providerInstanceId: "codex",
      modelSelection: { instanceId: "codex", model: "gpt-5" },
      runtimeMode: "full-access",
      cwd: "/repo",
    },
    engineRef: null,
    status: "idle",
    needsYou: null,
    latestAnswerExcerpt: "",
    children: { running: 0, total: 0 },
    archivedAt: null,
    followUpMode: "steer",
    updatedAt: "2026-12-01T10:00:00.000Z",
    epoch: "e1",
    appliedSeq: 0,
    cardSeq: 1,
    ...patch,
  };
}

describe("GOAT 1 seam parity helpers", () => {
  it("scopes isDirectOrDelegatedChild and pending background work by machine identity", () => {
    const peerStudio: MachineRef = { nodeId: "peer-studio", name: "Studio" };
    const peerMini: MachineRef = { nodeId: "peer-mini", name: "Mini" };
    const localParent = makeCard("t-shared", { status: "idle" });
    const remoteStudioParent = makeCard("t-shared", { machine: peerStudio, status: "idle" });
    const collidingRemoteChildOnStudio = makeCard("child-studio", {
      kind: "worker",
      machine: peerStudio,
      parent: { threadId: "t-shared", byItemId: "item-1" },
      status: "running",
      activeRunId: "r-cs",
      updatedAt: "2026-12-01T10:02:00Z",
    });
    const remoteDelegatedFromLocal = makeCard("child-del-local", {
      kind: "worker",
      machine: peerStudio,
      parent: null,
      launchedBy: {
        kind: "launch",
        threadId: "t-shared",
        threadTitle: "Local",
        environmentId: "local-node-abc",
        environmentLabel: null,
        via: "delegate_task",
      },
      status: "running",
      activeRunId: "r-cdl",
      updatedAt: "2026-12-01T10:03:00Z",
    });
    const remoteDelegatedFromMini = makeCard("child-del-mini", {
      kind: "worker",
      machine: peerStudio,
      parent: null,
      launchedBy: {
        kind: "launch",
        threadId: "t-shared",
        threadTitle: "Mini",
        environmentId: "peer-mini",
        environmentLabel: null,
        via: "delegate_task",
      },
      status: "running",
      activeRunId: "r-cdm",
      updatedAt: "2026-12-01T10:04:00Z",
    });
    const miniOtherCard = makeCard("other-mini", { machine: peerMini });

    const cards: Record<string, ThreadCard> = {
      [threadKey(localParent.id, localParent.machine)]: localParent,
      [threadKey(remoteStudioParent.id, remoteStudioParent.machine)]: remoteStudioParent,
      [threadKey(collidingRemoteChildOnStudio.id, collidingRemoteChildOnStudio.machine)]: collidingRemoteChildOnStudio,
      [threadKey(remoteDelegatedFromLocal.id, remoteDelegatedFromLocal.machine)]: remoteDelegatedFromLocal,
      [threadKey(remoteDelegatedFromMini.id, remoteDelegatedFromMini.machine)]: remoteDelegatedFromMini,
      [threadKey(miniOtherCard.id, miniOtherCard.machine)]: miniOtherCard,
    };
    const studioKey = threadKey(remoteStudioParent.id, remoteStudioParent.machine);

    expect(isDirectOrDelegatedChild(remoteDelegatedFromLocal, localParent.id, cards, localParent)).toBe(true);
    expect(isDirectOrDelegatedChild(collidingRemoteChildOnStudio, localParent.id, cards, localParent)).toBe(false);
    expect(isDirectOrDelegatedChild(remoteDelegatedFromMini, localParent.id, cards, localParent)).toBe(false);
    expect(isDirectOrDelegatedChild(collidingRemoteChildOnStudio, studioKey, cards, remoteStudioParent)).toBe(true);

    expect(
      pendingBackgroundWorkHoldsTurn({
        parentThreadId: localParent.id,
        cards,
        agents: [],
        runningItems: null,
        isParentRunning: false,
        fenced: false,
        parentCard: localParent,
      }),
    ).toBe(true);

    const localTasks = derivePendingBackgroundWorkTasks({
      parentThreadId: localParent.id,
      cards,
      parentCard: localParent,
      agents: [],
      runningItems: null,
      isParentRunning: false,
      fenced: false,
    });
    expect(localTasks.map((t) => (t as { childThreadId?: string }).childThreadId)).toEqual([threadKey("child-del-local", peerStudio)]);

    const studioTasks = derivePendingBackgroundWorkTasks({
      parentThreadId: studioKey,
      cards,
      parentCard: remoteStudioParent,
      agents: [],
      runningItems: null,
      isParentRunning: false,
      fenced: false,
    });
    expect(studioTasks.map((t) => (t as { childThreadId?: string }).childThreadId)).toEqual([threadKey("child-studio", peerStudio)]);

    expect(deriveStopAgentsTargetsForChildren(localParent.id, cards, localParent)).toEqual([]);
    expect(deriveStopAgentsTargetsForChildren(studioKey, cards, remoteStudioParent)).toEqual([
      { kind: "thread", threadId: "child-studio", expectedRunId: "r-cs" },
    ]);

    const waitingStudioChild: ThreadCard = {
      ...collidingRemoteChildOnStudio,
      status: "needs_you",
      needsYou: { kind: "question", summary: "Pick one?" },
    };
    const waitingCards: Record<string, ThreadCard> = {
      ...cards,
      [threadKey(waitingStudioChild.id, waitingStudioChild.machine)]: waitingStudioChild,
    };
    expect(deriveChildInputShells({ parentThreadId: localParent.id, parentCard: localParent, cards: waitingCards })).toEqual([]);
    expect(deriveChildInputShells({ parentThreadId: studioKey, parentCard: remoteStudioParent, cards: waitingCards }).length).toBe(1);
  });

  it("scopes openSubagent by remote threadKey and forwards machine in stopDelegatedChildThread", async () => {
    const peerStudio: MachineRef = { nodeId: "peer-studio", name: "Studio" };
    const localParent = makeCard("p1", { title: "Local Colliding Parent" });
    const remoteGrand = makeCard("p1", { title: "Remote Studio Parent", machine: peerStudio });
    const remoteSelected = makeCard("sel-1", {
      title: "Remote Worker",
      machine: peerStudio,
      parent: { threadId: "p1", byItemId: "item-p1" },
    });
    const remoteChild = makeCard("child-1", {
      kind: "worker",
      title: "Grandchild Worker",
      machine: peerStudio,
      parent: { threadId: "sel-1", byItemId: "item-sel1" },
    });
    const collidingChild = makeCard("child-col", {
      kind: "worker",
      machine: { nodeId: "peer-other", name: "Other" },
      parent: { threadId: "p1", byItemId: "item-p1" },
    });

    const sidebarCards: Record<string, Goat2SidebarCard> = {
      [localParent.id]: { ...localParent, unread: false },
      [threadKey(remoteGrand.id, remoteGrand.machine)]: { ...remoteGrand, unread: false },
      [threadKey(remoteSelected.id, remoteSelected.machine)]: { ...remoteSelected, unread: false },
      [threadKey(remoteChild.id, remoteChild.machine)]: { ...remoteChild, unread: false },
    };
    const remoteChildKey = threadKey(remoteChild.id, peerStudio);
    const selectedKey = threadKey(remoteSelected.id, peerStudio);
    expect(openSubagent(sidebarCards, remoteChildKey)?.ownerId).toBe(selectedKey);
    expect(
      openSubagent(
        { ...sidebarCards, [threadKey(collidingChild.id, collidingChild.machine)]: collidingChild },
        threadKey(collidingChild.id, collidingChild.machine),
      ),
    ).toBeNull();

    const t = new SeamTestTransport();
    const client = new HostClient(t, { outbox: memoryStorage(), cache: null, demo: null });
    await stopDelegatedChildThread({ client, threadId: "del-run", machine: peerStudio });
    expect(t.sent.some((f) => f.type === "stop_thread" && f.threadId === "del-run" && f.machine?.nodeId === "peer-studio")).toBe(true);
  });

  it("persists settled unfinished todo_list across providers until superseded by a newer session or provider switch", () => {
    const t = "2026-12-01T10:00:00Z";
    const unfinishedTodo: TurnItem = makeItem("t-todo", "r1", "todo-1", t, {
      type: "todo_list",
      planId: "p-1",
      steps: [
        { id: "1", text: "Step A", status: "completed" },
        { id: "2", text: "Step B", status: "running" },
      ],
    });
    const baseLines: LogLine[] = [
      makeLine(1, t, {
        type: "run.started",
        runId: "r1",
        inputIds: [],
        generation: 1,
        engineRef: { driver: "claudeAgent", id: "sess-1" },
      }),
      makeLine(2, t, { type: "item.completed", runId: "r1", engineLocator: null, item: unfinishedTodo }),
      makeLine(3, t, { type: "run.finished", runId: "r1", outcome: "completed" }),
    ];

    expect(
      deriveComposerTasksPresentation(baseLines, {}, false, {
        providerDriver: "claudeAgent",
        currentProviderInstanceId: "claudeAgent",
        currentProviderThreadId: "sess-1",
        providers: PROVIDERS,
      })?.progress.step,
    ).toBe("Step B");

    const codexLines: LogLine[] = [
      makeLine(1, t, {
        type: "run.started",
        runId: "r1",
        inputIds: [],
        generation: 1,
        engineRef: { driver: "codex", id: "codex-1" },
      }),
      makeLine(2, t, { type: "item.completed", runId: "r1", engineLocator: null, item: unfinishedTodo }),
      makeLine(3, t, { type: "run.finished", runId: "r1", outcome: "completed" }),
    ];
    expect(
      deriveComposerTasksPresentation(codexLines, {}, false, {
        providerDriver: "codex",
        currentProviderInstanceId: "codex",
        currentProviderThreadId: "codex-1",
        providers: PROVIDERS,
      })?.progress.step,
    ).toBe("Step B");

    expect(
      deriveComposerTasksPresentation(codexLines.slice(0, 2), {}, true, {
        activeRunId: "r1",
        providerDriver: "codex",
        currentProviderInstanceId: "codex",
        currentProviderThreadId: "codex-1",
        providers: PROVIDERS,
      })?.progress.live,
    ).toBe(true);

    const switchedLines: LogLine[] = [
      ...baseLines,
      makeLine(4, t, { type: "thread.changed", modelSelection: { instanceId: "codex", model: "gpt-5" } }),
    ];
    expect(
      deriveComposerTasksPresentation(switchedLines, {}, false, {
        providerDriver: "codex",
        currentProviderInstanceId: "codex",
        providers: PROVIDERS,
      }),
    ).toBeNull();

    const newerSessionLines: LogLine[] = [
      ...baseLines,
      makeLine(4, t, {
        type: "run.started",
        runId: "r2",
        inputIds: [],
        generation: 1,
        engineRef: { driver: "claudeAgent", id: "sess-2" },
      }),
      makeLine(5, t, { type: "run.finished", runId: "r2", outcome: "completed" }),
    ];
    expect(
      deriveComposerTasksPresentation(newerSessionLines, {}, false, {
        providerDriver: "claudeAgent",
        currentProviderInstanceId: "claudeAgent",
        currentProviderThreadId: "sess-2",
        providers: PROVIDERS,
      }),
    ).toBeNull();
  });

  it("forwards needsYouAt, goal in cardShell and derives non-null HandoffTimelineRun entries", () => {
    const base = makeCard("g1", {
      status: "needs_you",
      needsYou: { kind: "question", summary: "Approve?" },
      needsYouAt: "2026-12-01T09:55:00.000Z",
      updatedAt: "2026-12-01T10:00:00.000Z",
    });
    const activeGoalCard = {
      ...makeCard("goal-active", { status: "running", activeRunId: "r-goal", updatedAt: "2026-12-01T10:00:00.000Z" }),
      goal: { objective: "Keep shipping", status: "active" },
    } as Goat2SidebarCard;
    const all = { [base.id]: base, [activeGoalCard.id]: activeGoalCard };

    expect(cardShell(base, all)?.pendingUserInputAt).toBe("2026-12-01T09:55:00.000Z");
    expect(cardShell(activeGoalCard, all)?.goal).toMatchObject({ objective: "Keep shipping", status: "active" });

    const derived = deriveHandoffTimelineRuns(
      [
        { runId: "r-1", startedAt: "2026-12-01T10:00:00Z", finishedAt: "2026-12-01T10:00:10Z", outcome: "completed" },
        { runId: "r-2", startedAt: "2026-12-01T10:01:00Z", finishedAt: null, outcome: null },
        { runId: "r-3", startedAt: "2026-12-01T10:02:00Z", finishedAt: null, outcome: null },
      ],
      [
        makeLine(1, "2026-12-01T10:00:00Z", {
          type: "run.started",
          runId: "r-1",
          inputIds: [],
          generation: 1,
          engineRef: { driver: "codex", id: "cx-1" },
        }),
        makeLine(2, "2026-12-01T10:00:50Z", {
          type: "provider.switched",
          contextHandoffId: "ch-1",
          providerInstanceId: "claudeAgent",
          modelSelection: { instanceId: "claudeAgent", model: "claude-opus-4-6" },
          fromProviderInstanceId: "codex",
          fromModelSelection: { instanceId: "codex", model: "gpt-5" },
          strategy: "replay",
        }),
        makeLine(3, "2026-12-01T10:01:00Z", {
          type: "run.started",
          runId: "r-2",
          inputIds: [],
          generation: 1,
          engineRef: { driver: "claudeAgent", id: "cl-1" },
        }),
        makeLine(4, "2026-12-01T10:02:00Z", {
          type: "run.started",
          runId: "r-3",
          inputIds: [],
          generation: 1,
          engineRef: null,
        }),
      ],
      base.engine,
    );
    expect(derived).toMatchObject([
      { ordinal: 0, providerInstanceId: "codex" },
      { ordinal: 1, providerInstanceId: "claudeAgent", modelSelection: { instanceId: "claudeAgent", model: "claude-opus-4-6" } },
      { ordinal: 2, modelSelection: { instanceId: "claudeAgent", model: "claude-opus-4-6" } },
    ]);
    // Ensure modelSelection is always defined even without fallbackEngine
    const noFallback = deriveHandoffTimelineRuns(
      [{ runId: "r-x", startedAt: "2026-12-01T10:00:00Z", finishedAt: null, outcome: null }],
      [makeLine(1, "2026-12-01T10:00:00Z", { type: "run.started", runId: "r-x", inputIds: [], generation: 1, engineRef: null })],
      null,
    );
    expect(noFallback[0]?.modelSelection.instanceId).toBe("unknown");
  });
});
