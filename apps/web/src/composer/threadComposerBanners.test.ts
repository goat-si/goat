import { describe, expect, it } from "vitest";
import type { LogLine, ThreadCard, TurnItem } from "@goat2/contracts-rs";
import { blankCard, item } from "../host/fakeHost.ts";
import { threadKey } from "../host/threadIdentity.ts";
import {
  branchMismatchKey,
  clearDismissedBranchMismatchesForTests,
  deriveChildInputShells,
  deriveComposerTasksPresentation,
  derivePendingBackgroundWorkTasks,
  deriveStopAgentsTargetsForChildren,
  dismissBranchMismatchForSession,
  extractThreadGoal,
  extractThreadStartHold,
  hasBlockingOpenRequest,
  isBranchMismatchDismissedForSession,
  shouldShowBranchMismatchBanner,
  stopParentBackgroundWork,
} from "./threadComposerBanners.ts";

const T = "2026-12-03T08:00:00.000Z";

function makeCard(id: string, patch: Partial<ThreadCard> = {}): ThreadCard {
  return {
    ...blankCard(id, "user", `Thread ${id}`, T, {
      botId: null,
      parent: null,
      model: "gpt-6-astra",
      cwd: "/tmp/repo",
    }),
    ...patch,
  };
}

describe("threadComposerBanners pure derivations", () => {
  it("derives GOAT 1 ComposerTasksProgress from latest todo_list, keeps durationMs, ignores proposed_plan, and hides completed idle list", () => {
    const planItem: TurnItem = item("t1", "r1", "plan-1", T, {
      type: "proposed_plan",
      planId: "p-md",
      markdown: "- [ ] ignored",
      streaming: false,
    });
    expect(deriveComposerTasksPresentation([], { "plan-1": planItem }, true)).toBeNull();

    const todo: TurnItem = item("t1", "r1", "todo-1", T, {
      type: "todo_list",
      planId: "p-1",
      steps: [
        { id: "1", text: "Step A", status: "completed", durationMs: 4200 },
        { id: "2", text: "Step B", status: "running" },
        { id: "3", text: "Step C", status: "pending" },
      ],
    });
    const lines: LogLine[] = [{ type: "item.completed", seq: 1, at: T, runId: "r1", item: todo } as unknown as LogLine];
    const active = deriveComposerTasksPresentation(lines, {}, true);
    expect(active).toEqual({
      progress: { step: "Step B", completedSteps: 1, totalSteps: 3, live: true },
      steps: [
        { step: "Step A", status: "completed", durationMs: 4200 },
        { step: "Step B", status: "inProgress" },
        { step: "Step C", status: "pending" },
      ],
    });

    const allDone: TurnItem = item("t1", "r1", "todo-2", T, {
      type: "todo_list",
      planId: "p-1",
      steps: [{ id: "1", text: "Step A", status: "completed" }],
    });
    const doneLines: LogLine[] = [{ type: "item.completed", seq: 2, at: T, runId: "r1", item: allDone } as unknown as LogLine];
    expect(deriveComposerTasksPresentation(doneLines, {}, false)).toBeNull();
    expect(deriveComposerTasksPresentation(doneLines, {}, true)?.progress.completedSteps).toBe(1);
  });

  it("drops a todo_list the agent emptied or removed, and shows the one written after it", () => {
    const list = (planId: string, steps: ReadonlyArray<string>): TurnItem =>
      item("t1", "r1", planId, T, {
        type: "todo_list",
        planId,
        steps: steps.map((text) => ({ id: text, text, status: "pending" as const })),
      });
    const lines = (...items: ReadonlyArray<TurnItem>): LogLine[] =>
      items.map((todo, seq) => ({ type: "item.completed", seq, at: T, runId: "r1", item: todo }) as unknown as LogLine);
    const step = (stored: LogLine[], running: Readonly<Record<string, TurnItem>> = {}, isRunning = true) =>
      deriveComposerTasksPresentation(stored, running, isRunning)?.progress.step ?? null;
    const [a, b, noA, noB] = [list("a", ["A"]), list("b", ["B"]), list("a", []), list("b", [])];

    expect(step(lines(a, b))).toBe("B");
    expect(step(lines(a, b, noB))).toBeNull();
    expect(step(lines(a, b, noB), {}, false)).toBeNull();
    expect(step(lines(a, b, noA))).toBe("B");
    expect(step(lines(a, b, noB, a))).toBe("A");
    expect(step(lines(a), { a: noA })).toBeNull();
    expect(step(lines(b), { a: noA })).toBe("B");
  });

  it("persists settled unfinished todo_lists across turns for all providers until completed, switched, or superseded", () => {
    const unfinishedTodo: TurnItem = item("t-multi", "r1", "todo-1", T, {
      type: "todo_list",
      planId: "p-1",
      steps: [
        { id: "1", text: "Step A", status: "completed" },
        { id: "2", text: "Step B", status: "pending" },
      ],
    });
    const providers = [
      { instanceId: "codex", driver: "codex" },
      { instanceId: "antigravity", driver: "antigravity" },
      { instanceId: "aside", driver: "aside" },
      { instanceId: "acp:goose", driver: "acpRegistry" },
      { instanceId: "acp:kimi", driver: "acpRegistry" },
    ] as const;

    const cases = [
      { instanceId: "codex", providerDriver: "codex", engineDriver: "codex", sessionId: "sess-codex" },
      { instanceId: "antigravity", providerDriver: "antigravity", engineDriver: "antigravity", sessionId: "sess-ag" },
      { instanceId: "aside", providerDriver: "aside", engineDriver: "aside", sessionId: "sess-aside" },
      { instanceId: "acp:goose", providerDriver: "acpRegistry", engineDriver: { acpRegistry: { agentId: "goose" } }, sessionId: "sess-goose" },
    ] as const;

    for (const c of cases) {
      const lines: LogLine[] = [
        {
          type: "run.started",
          seq: 1,
          at: T,
          runId: "r1",
          inputIds: [],
          generation: 1,
          engineRef: { driver: c.engineDriver, id: c.sessionId },
        } as unknown as LogLine,
        { type: "item.completed", seq: 2, at: T, runId: "r1", item: unfinishedTodo } as unknown as LogLine,
        { type: "run.finished", seq: 3, at: T, runId: "r1", outcome: "completed" } as unknown as LogLine,
      ];

      expect(
        deriveComposerTasksPresentation(lines, {}, false, {
          providerDriver: c.providerDriver,
          currentProviderInstanceId: c.instanceId,
          currentProviderThreadId: c.sessionId,
          providers,
        }),
      ).toEqual({
        progress: { step: "Step B", completedSteps: 1, totalSteps: 2, live: false },
        steps: [
          { step: "Step A", status: "completed" },
          { step: "Step B", status: "pending" },
        ],
      });
    }

    // Switching from one ACP registry agent to another invalidates the previous agent's settled todo_list.
    const acpSwitchLines: LogLine[] = [
      { type: "thread.created", seq: 1, at: T, engine: { providerInstanceId: "acp:goose" } } as unknown as LogLine,
      {
        type: "run.started",
        seq: 2,
        at: T,
        runId: "r1",
        inputIds: [],
        generation: 1,
        engineRef: { driver: { acpRegistry: { agentId: "goose" } }, id: "sess-goose" },
      } as unknown as LogLine,
      { type: "item.completed", seq: 3, at: T, runId: "r1", item: unfinishedTodo } as unknown as LogLine,
      { type: "run.finished", seq: 4, at: T, runId: "r1", outcome: "completed" } as unknown as LogLine,
    ];
    expect(
      deriveComposerTasksPresentation(acpSwitchLines, {}, false, {
        providerDriver: "acpRegistry",
        currentProviderInstanceId: "acp:kimi",
        currentProviderThreadId: "sess-kimi",
        providers,
      }),
    ).toBeNull();
  });

  it("derives pending background work only when parent is idle and unfenced, and builds stop_agents targets", () => {
    const cards: Record<string, ThreadCard> = {
      parent: makeCard("parent"),
      childA: makeCard("childA", {
        title: "Review PR",
        parent: { threadId: "parent", byItemId: "i1" },
        status: "running",
        activeRunId: "run-a",
        activeRunStartedAt: T,
      }),
      childDone: makeCard("childDone", {
        title: "Finished worker",
        parent: { threadId: "parent", byItemId: "i2" },
        status: "idle",
        activeRunId: null as unknown as string,
      }),
    };

    expect(
      derivePendingBackgroundWorkTasks({
        parentThreadId: "parent",
        cards,
        isParentRunning: true,
        fenced: false,
      }),
    ).toEqual([]);

    const idleTasks = derivePendingBackgroundWorkTasks({
      parentThreadId: "parent",
      cards,
      isParentRunning: false,
      fenced: false,
    });
    expect(idleTasks).toHaveLength(1);
    expect(idleTasks[0]).toMatchObject({
      taskId: "childA",
      kind: "subagent",
      description: "Review PR",
      childThreadId: "childA",
      startedAt: T,
    });

    expect(deriveStopAgentsTargetsForChildren("parent", cards)).toEqual([
      { kind: "thread", threadId: "childA", expectedRunId: "run-a" },
    ]);
  });

  it("stops a remote parent's children on its machine, never a local child of a same-id local parent", () => {
    const studio = { nodeId: "studio", name: "Mac Studio" };
    const child = (id: string, machine?: typeof studio) => makeCard(id, {
      parent: { threadId: "parent", byItemId: "i1" }, status: "running", activeRunId: `run-${id}`,
      ...(machine ? { machine } : {}),
    } as Partial<ThreadCard>);
    const cards: Record<string, ThreadCard> = {
      parent: makeCard("parent"),
      localChild: child("localChild"),
      [`:remote:["studio","remoteChild"]`]: child("remoteChild", studio),
    };
    expect(deriveStopAgentsTargetsForChildren("parent", cards, studio)).toEqual([
      { kind: "thread", threadId: "remoteChild", expectedRunId: "run-remoteChild" },
    ]);
    expect(deriveStopAgentsTargetsForChildren("parent", cards)).toEqual([
      { kind: "thread", threadId: "localChild", expectedRunId: "run-localChild" },
    ]);
  });

  it("marks a child that waits for a secret, under the child's own title", () => {
    const cards = {
      child: makeCard("child", {
        title: "Publish build",
        parent: { threadId: "parent", byItemId: "i1" },
        status: "needs_you",
        needsYou: { kind: "secret", summary: "Deploy key" },
      }),
    };
    const shells = deriveChildInputShells({ parentThreadId: "parent", cards });
    expect(shells).toMatchObject([{ title: "Publish build", needsSecret: true }]);
    const fromAgent = deriveChildInputShells({
      parentThreadId: "parent",
      cards: { child: { ...cards.child, parent: null } },
      agents: [{ childThreadId: "child", title: "Publish build", needsYou: true }],
    });
    expect(fromAgent).toMatchObject([{ title: "Publish build", needsSecret: true }]);
  });

  it("derives child input shells for approval vs question and handles remote cards", () => {
    const cards: Record<string, ThreadCard> = {
      parent: makeCard("parent"),
      c1: makeCard("c1", {
        title: "Approval child",
        parent: { threadId: "parent", byItemId: "i1" },
        status: "needs_you",
        needsYou: { kind: "approval", summary: "Run cmd?" },
        updatedAt: "2026-12-03T08:01:00.000Z",
      }),
      c2: makeCard("c2", {
        title: "Question child",
        launchedBy: {
          kind: "launch",
          threadId: "parent",
          environmentId: null,
          environmentLabel: null,
          threadTitle: "Parent",
          via: "delegate_task",
        },
        status: "needs_you",
        needsYou: { kind: "question", summary: "Which target?" },
        updatedAt: "2026-12-03T08:02:00.000Z",
      }),
    };
    const shells = deriveChildInputShells({ parentThreadId: "parent", cards });
    expect(shells.map((s) => ({ id: String(s.id), title: s.title, approval: s.hasPendingApprovals }))).toEqual([
      { id: "c1", title: "Approval child", approval: true },
      { id: "c2", title: "Question child", approval: false },
    ]);
  });

  it("derives no child input shells when no child needs input, and skips archived children", () => {
    const cards: Record<string, ThreadCard> = {
      parent: makeCard("parent"),
      childOk: makeCard("childOk", { parent: { threadId: "parent", byItemId: "i1" }, status: "running" }),
      archivedChild: makeCard("archivedChild", {
        parent: { threadId: "parent", byItemId: "i2" },
        status: "needs_you",
        archivedAt: T,
      }),
    };
    expect(deriveChildInputShells({ parentThreadId: "parent", cards })).toEqual([]);
  });

  it("adds an agent-only waiting child after the waiting child cards, titled from the agent", () => {
    const cards: Record<string, ThreadCard> = {
      parent: makeCard("parent"),
      childA: makeCard("childA", {
        title: "Database migration worker",
        parent: { threadId: "parent", byItemId: "i1" },
        status: "needs_you",
        openAsks: 1,
        needsYou: { kind: "approval", summary: "Run schema migration?" },
      }),
    };
    const shells = deriveChildInputShells({
      parentThreadId: "parent",
      cards,
      agents: [
        { childThreadId: "childB", title: "Docs agent", needsYou: true },
        { childThreadId: "childC", title: "Idle agent", needsYou: false },
      ],
    });
    expect(shells.map((s) => ({ id: String(s.id), title: s.title, approval: s.hasPendingApprovals }))).toEqual([
      { id: "childA", title: "Database migration worker", approval: true },
      // No card to read a kind from: the banner treats it as an approval, as the legacy component did.
      { id: "childB", title: "Docs agent", approval: true },
    ]);
  });

  it("includes remote and launched children once each, deduplicating dual links and their agent entries", () => {
    const studio = { nodeId: "peer-b", name: "Mac Studio" };
    const remoteKey = threadKey("remoteTask", studio);
    const cards: Record<string, ThreadCard> = {
      parent: makeCard("parent"),
      [remoteKey]: makeCard("remoteTask", {
        title: "Remote build worker",
        machine: studio,
        // Launched on the Mac Studio by this (origin) machine's parent: the launch names the origin's node id.
        launchedBy: {
          kind: "launch",
          threadId: "parent",
          environmentId: "peer-a",
          environmentLabel: "Origin Host",
          threadTitle: "Parent",
          via: "delegate_task",
        },
        status: "needs_you",
        openAsks: 1,
        needsYou: { kind: "approval", summary: "Approve remote deploy?" },
        updatedAt: "2026-12-03T08:01:00.000Z",
      }),
      launchedLane: makeCard("launchedLane", {
        title: "Launched feature lane",
        launchedBy: {
          kind: "launch",
          threadId: "parent",
          environmentId: null,
          environmentLabel: null,
          threadTitle: "Parent",
          via: "thread_launch",
        },
        status: "needs_you",
        needsYou: { kind: "question", summary: "Which branch target?" },
        updatedAt: "2026-12-03T08:02:00.000Z",
      }),
      bothLinks: makeCard("bothLinks", {
        title: "Dual-linked worker",
        parent: { threadId: "parent", byItemId: "i-both" },
        launchedBy: {
          kind: "launch",
          threadId: "parent",
          environmentId: null,
          environmentLabel: null,
          threadTitle: "Parent",
          via: "delegate_task",
        },
        status: "needs_you",
        needsYou: { kind: "decision", summary: "Pick migration path" },
        updatedAt: "2026-12-03T08:03:00.000Z",
      }),
    };
    const shells = deriveChildInputShells({
      parentThreadId: "parent",
      cards,
      agents: [
        { childThreadId: "remoteTask", viewThreadId: remoteKey, title: "Remote build worker", needsYou: true },
        { childThreadId: "bothLinks", title: "Dual-linked worker", needsYou: true },
      ],
    });
    expect(shells.map((s) => ({ id: String(s.id), title: s.title, approval: s.hasPendingApprovals }))).toEqual([
      { id: remoteKey, title: "Remote build worker", approval: true },
      { id: "launchedLane", title: "Launched feature lane", approval: false },
      { id: "bothLinks", title: "Dual-linked worker", approval: false },
    ]);
  });

  it("parses optional provider goal safely and tracks branch mismatch dismissal per session", () => {
    expect(extractThreadGoal(makeCard("p"))).toBeNull();
    const withGoal = {
      ...makeCard("p"),
      goal: { objective: "Ship banners", status: "active", tokensUsed: 1000, checks: 2 },
    } as ThreadCard;
    expect(extractThreadGoal(withGoal)).toEqual({
      objective: "Ship banners",
      status: "active",
      tokensUsed: 1000,
      checks: 2,
    });

    clearDismissedBranchMismatchesForTests();
    const key = branchMismatchKey("t1", { threadBranch: "feat/a", currentBranch: "main" });
    expect(key).toBe("t1:feat/a:main");
    expect(
      shouldShowBranchMismatchBanner({
        hasMismatch: true,
        isDismissed: isBranchMismatchDismissedForSession(key),
        composerHasContent: false,
        wasShownForCurrentMismatch: false,
      }),
    ).toBe(false);
    expect(
      shouldShowBranchMismatchBanner({
        hasMismatch: true,
        isDismissed: isBranchMismatchDismissedForSession(key),
        composerHasContent: true,
        wasShownForCurrentMismatch: false,
      }),
    ).toBe(true);
    dismissBranchMismatchForSession(key!);
    expect(isBranchMismatchDismissedForSession(key)).toBe(true);
    expect(
      shouldShowBranchMismatchBanner({
        hasMismatch: true,
        isDismissed: isBranchMismatchDismissedForSession(key),
        composerHasContent: true,
        wasShownForCurrentMismatch: true,
      }),
    ).toBe(false);
  });

  it("maps GOAT 2 ThreadCard.startHold into GOAT 1 copy when unfenced and matching activeRunId", () => {
    expect(extractThreadStartHold(makeCard("p"))).toBeNull();

    const unowned = makeCard("p", {
      status: "running",
      activeRunId: "run-1",
      startHold: {
        runId: "run-1",
        reason: "unowned_turn",
        nativeTurnId: "native-9",
      },
    });
    expect(extractThreadStartHold(unowned)).toEqual({
      runId: "run-1",
      reason: "unowned_turn",
      nativeTurnId: "native-9",
      title: "Waiting for another Codex turn",
      description:
        "Codex is working on turn native-9 that no message here started, such as a goal continuation. This message starts when it ends.",
    });

    const survivor = makeCard("p", {
      status: "running",
      activeRunId: "run-2",
      startHold: {
        runId: "run-2",
        reason: "restart_survivor",
      },
    });
    expect(extractThreadStartHold(survivor)).toEqual({
      runId: "run-2",
      reason: "restart_survivor",
      nativeTurnId: undefined,
      title: "Waiting for an earlier Codex turn",
      description:
        "Codex is still working on a turn, which an earlier run of this thread started. This message starts when it ends.",
    });

    // Fenced or mismatched runId is suppressed.
    expect(
      extractThreadStartHold({
        ...unowned,
        fenced: { at: T, reason: "log_write_failed" },
      }),
    ).toBeNull();
    expect(
      extractThreadStartHold({
        ...unowned,
        activeRunId: "run-other",
      }),
    ).toBeNull();
  });
});

describe("banner rows hand ThreadMode store keys (opened as they are)", () => {
  const peer = { nodeId: "peer-studio", name: "Studio" };
  // A remote parent whose provider-native agent names its child by a raw id this machine also holds.
  const remoteParent = makeCard("parent", { machine: peer });
  const cards: Record<string, ThreadCard> = { [threadKey("parent", peer)]: remoteParent, "native-child": makeCard("native-child") };
  const parentKey = threadKey("parent", peer);

  it("places a native agent's raw child id on the remote parent's machine, never the same-id local thread", () => {
    const shells = deriveChildInputShells({ parentThreadId: parentKey, cards, parentCard: remoteParent, agents: [{ childThreadId: "native-child", title: "Native", needsYou: true }] });
    expect(shells.map((s) => String(s.id))).toEqual([threadKey("native-child", peer)]);
    const tasks = derivePendingBackgroundWorkTasks({ parentThreadId: parentKey, cards, parentCard: remoteParent, isParentRunning: false, fenced: false,
      agents: [{ key: "native:1", lifecycle: "running", childThreadId: "native-child", title: "Native", createdAt: null } as never] });
    expect(tasks.map((task) => (task as { childThreadId?: string }).childThreadId)).toEqual([threadKey("native-child", peer)]);
  });

  it("keeps a local parent's agent child on this machine", () => {
    const local = { parent: makeCard("parent"), "native-child": makeCard("native-child") };
    const shells = deriveChildInputShells({ parentThreadId: "parent", cards: local, agents: [{ childThreadId: "native-child", title: "Native", needsYou: true }] });
    expect(shells.map((s) => String(s.id))).toEqual(["native-child"]);
  });
});

describe("host-managed background processes and non-blocking asks", () => {
  it("projects activeBackgroundProcesses into awaited command and monitor tasks", () => {
    const parent = makeCard("parent", {
      activeBackgroundProcesses: [
        { processId: "proc_1", label: "Run workspace tests", mode: "completion", startedAt: T },
        { processId: "proc_2", label: "Watch deploy log", mode: "monitor", startedAt: T },
      ],
    });
    const tasks = derivePendingBackgroundWorkTasks({
      parentThreadId: "parent",
      cards: { parent },
      parentCard: parent,
      isParentRunning: false,
      fenced: false,
    });
    expect(tasks).toEqual([
      { taskId: "proc_1", kind: "command", description: "Run workspace tests", startedAt: T, awaited: true },
      { taskId: "proc_2", kind: "monitor", description: "Watch deploy log", startedAt: T, awaited: true },
    ]);
  });

  it("ignores non-blocking async asks and usage_limit when computing blocking awaitingUser state", () => {
    expect(hasBlockingOpenRequest([])).toBe(false);
    expect(hasBlockingOpenRequest([{ kind: "usage_limit" }])).toBe(false);
    expect(hasBlockingOpenRequest([{ kind: "question", responseMode: "async" }])).toBe(false);
    expect(hasBlockingOpenRequest([{ kind: "decision", responseMode: "async" }])).toBe(false);
    expect(hasBlockingOpenRequest([{ kind: "question" }])).toBe(true);
    expect(hasBlockingOpenRequest([{ kind: "question", responseMode: "message" }])).toBe(true);
    expect(hasBlockingOpenRequest([{ kind: "approval" }])).toBe(true);
  });

  it("stops both active children and parent background processes on mixed background work", async () => {
    const parent = makeCard("parent", {
      status: "idle",
      activeBackgroundProcesses: [
        { processId: "proc_mix", label: "Build watcher", mode: "monitor", startedAt: T },
      ],
    });
    const child = makeCard("child", {
      status: "running",
      activeRunId: "run_child",
      parent: { threadId: "parent", byItemId: "i-mix" },
    });
    const frames: Array<Record<string, unknown>> = [];
    await stopParentBackgroundWork({
      parentCard: parent,
      cards: { parent, child },
      run: async (frame) => {
        frames.push(frame as Record<string, unknown>);
      },
    });
    expect(frames).toEqual([
      {
        type: "stop_agents",
        threadId: "parent",
        targets: [{ kind: "thread", threadId: "child", expectedRunId: "run_child" }],
      },
      {
        type: "stop_thread",
        threadId: "parent",
      },
    ]);
  });
});
