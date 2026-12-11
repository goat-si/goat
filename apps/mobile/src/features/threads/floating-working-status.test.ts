import {
  EnvironmentId,
  ThreadId,
  type OrchestrationV2PendingBackgroundTask,
  type OrchestrationV2ProviderGoal,
} from "@goat2/contracts";
import { describe, expect, it, vi } from "vite-plus/test";

vi.mock("../../components/ui/Dialog", () => ({ alert: vi.fn(), confirm: vi.fn() }));
vi.mock("../../state/threads", () => ({
  environmentThreadDetails: { runStopAtom: vi.fn(), startHoldAtom: vi.fn() },
}));
vi.mock("../../state/orchestration", () => ({
  orchestrationEnvironment: { stopHeldTurn: { permissionAtom: vi.fn() } },
}));
vi.mock("../../state/use-atom-command", () => ({ useAtomCommand: () => vi.fn() }));

import {
  backgroundStopThreadIds,
  canFitBackgroundWorkInCapsule,
  goalFloatingStatus,
  piExtensionForControl,
  resolveComposerBackgroundPlacement,
  stopBackgroundWorkTargets,
} from "./floating-working-status";

describe("goalFloatingStatus", () => {
  it("reports Pursuing goal with usage while working and Goal set while idle", () => {
    const goal: OrchestrationV2ProviderGoal = {
      objective: "Align mobile composer status",
      status: "active",
      tokensUsed: 12_000,
      tokenBudget: 50_000,
      timeUsedSeconds: 180,
      checks: 2,
    };
    const active = (goalFloatingStatus as (g: OrchestrationV2ProviderGoal, working?: boolean) => ReturnType<typeof goalFloatingStatus>)(
      goal,
      true,
    );
    expect(active).toEqual({
      kind: "goal",
      label: "Pursuing goal · 12k / 50k tokens · 3m 0s · 2 checks",
      accessibilityLabel:
        "Pursuing goal · 12k / 50k tokens · 3m 0s · 2 checks: Align mobile composer status",
    });

    const idle = goalFloatingStatus(goal);
    expect(idle).toEqual({
      kind: "goal",
      label: "Goal set · 12k / 50k tokens · 3m 0s · 2 checks",
      accessibilityLabel:
        "Goal set · 12k / 50k tokens · 3m 0s · 2 checks: Align mobile composer status",
    });
  });
});

describe("resolveComposerBackgroundPlacement", () => {
  it("shortens a standalone PR watch label and avoids duplicating background work behind higher-priority statuses", () => {
    const prTask: OrchestrationV2PendingBackgroundTask = {
      taskId: "pull-request-watch:github.com/acme/app#42",
      kind: "monitor",
      description: "Watching pull request #42",
      awaited: true,
    };
    const inCapsule = resolveComposerBackgroundPlacement({
      baseStatus: null,
      suppressed: false,
      pendingBackgroundTasks: [prTask],
      activeThreadBusy: false,
      canOperateThread: true,
      stopping: false,
      availableWidth: 390,
      showScrollToEnd: false,
      agents: null,
      queuedCount: 0,
      devicePreviewCount: 0,
      browserTabCount: 0,
      onOpenBackgroundWork: vi.fn(),
      onStopBackgroundWork: vi.fn(),
    });
    expect(inCapsule.floatingStatus).toMatchObject({
      kind: "background",
      label: "Waiting · PR #42",
      icon: "eye",
    });
    expect(inCapsule.cardBackgroundTasks).toEqual([]);

    const behindChildInput = resolveComposerBackgroundPlacement({
      baseStatus: {
        kind: "child-input",
        label: "Subagent needs approval",
        accessibilityLabel: "Open approval",
        onPress: vi.fn(),
      },
      suppressed: false,
      pendingBackgroundTasks: [prTask],
      activeThreadBusy: false,
      canOperateThread: true,
      stopping: false,
      availableWidth: 390,
      showScrollToEnd: false,
      agents: { label: "1/1", accessibilityLabel: "1 of 1 agents working" },
      queuedCount: 0,
      devicePreviewCount: 0,
      browserTabCount: 0,
      onOpenBackgroundWork: vi.fn(),
      onStopBackgroundWork: vi.fn(),
    });
    expect(behindChildInput.floatingStatus?.kind).toBe("child-input");
    expect(behindChildInput.cardBackgroundTasks).toEqual([]);
  });

  it("fits on a standard 390pt phone with agents and queue, and overflows only when width is genuinely too narrow", () => {
    expect(
      canFitBackgroundWorkInCapsule({
        availableWidth: 390,
        showScrollToEnd: false,
        agents: { label: "1/1", accessibilityLabel: "1 of 1 agents working" },
        queuedCount: 1,
        devicePreviewCount: 0,
        browserTabCount: 0,
        stopping: false,
      }),
    ).toBe(true);

    expect(
      canFitBackgroundWorkInCapsule({
        availableWidth: 260,
        showScrollToEnd: true,
        agents: { label: "1/1", accessibilityLabel: "1 of 1 agents working" },
        queuedCount: 1,
        devicePreviewCount: 1,
        browserTabCount: 1,
        stopping: false,
      }),
    ).toBe(false);

    // Extension status stays visible as its own segment alongside background status and counts toward width.
    const ext = { label: "Pi · ready", onPress: vi.fn() };
    const withExtension = resolveComposerBackgroundPlacement({
      baseStatus: { kind: "extension", ...ext },
      suppressed: false,
      pendingBackgroundTasks: [
        { taskId: "child-1", kind: "subagent", description: "Audit UX", childThreadId: ThreadId.make("child-1") },
      ],
      activeThreadBusy: false,
      canOperateThread: true,
      stopping: false,
      availableWidth: 390,
      showScrollToEnd: false,
      agents: { label: "1/1", accessibilityLabel: "1 of 1 agents working" },
      queuedCount: 0,
      devicePreviewCount: 0,
      browserTabCount: 0,
      extensionLabel: ext.label,
      onOpenBackgroundWork: vi.fn(),
      onStopBackgroundWork: vi.fn(),
    });
    expect(withExtension.floatingStatus?.kind).toBe("background");
    expect(piExtensionForControl(withExtension.floatingStatus, ext)).toBe(ext);
  });
});

describe("backgroundStopThreadIds and stopBackgroundWorkTargets", () => {
  const envId = EnvironmentId.make("env-local");
  const parentId = ThreadId.make("parent-1");
  const child1 = ThreadId.make("child-1");
  const child2 = ThreadId.make("child-2");

  it("targets running child threads AND the idle parent so children stop and the parent queue is held", () => {
    expect(
      backgroundStopThreadIds(
        parentId,
        [
          { taskId: "child-1", kind: "subagent", description: "Worker 1", childThreadId: child1 },
          { taskId: "child-1-dup", kind: "subagent", description: "Worker 1", childThreadId: child1 },
          { taskId: "child-2", kind: "subagent", description: "Worker 2", childThreadId: child2 },
        ],
        false,
      ),
    ).toEqual([child1, child2, parentId]);
  });

  it("dispatches interruptTurn to every active child and the idle parent, and surfaces non-interrupted failures", async () => {
    const calls: Array<{ environmentId: EnvironmentId; threadId: ThreadId }> = [];
    const interrupt = vi.fn(
      async (target: {
        readonly environmentId: EnvironmentId;
        readonly input: { readonly threadId: ThreadId };
      }) => {
        calls.push({ environmentId: target.environmentId, threadId: target.input.threadId });
        if (target.input.threadId === child2) {
          return { _tag: "Failure" as const, reason: "boom" };
        }
        return { _tag: "Success" as const };
      },
    );

    const outcome = await stopBackgroundWorkTargets({
      environmentId: envId,
      parentThreadId: parentId,
      tasks: [
        { taskId: "child-1", kind: "subagent", description: "Worker 1", childThreadId: child1 },
        { taskId: "child-2", kind: "subagent", description: "Worker 2", childThreadId: child2 },
      ],
      activeThreadBusy: false,
      interruptThreadTurn: interrupt,
      isInterrupted: () => false,
    });

    expect(calls).toEqual([
      { environmentId: envId, threadId: child1 },
      { environmentId: envId, threadId: child2 },
      { environmentId: envId, threadId: parentId },
    ]);
    expect(outcome).toEqual({
      _tag: "Failure",
      reason: "boom",
      targetSummary: "Stopped 2 of 3; could not stop Worker 2",
    });
  });

  it("targets only the parent when the parent itself is busy or has only non-subagent tasks", () => {
    expect(
      backgroundStopThreadIds(
        parentId,
        [{ taskId: "cmd-1", kind: "command", description: "pnpm test" }],
        false,
      ),
    ).toEqual([parentId]);
    expect(
      backgroundStopThreadIds(
        parentId,
        [{ taskId: "child-1", kind: "subagent", description: "Worker 1", childThreadId: child1 }],
        true,
      ),
    ).toEqual([parentId]);
  });
});
