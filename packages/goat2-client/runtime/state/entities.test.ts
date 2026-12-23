import { EnvironmentId, ProviderThreadId, RunId, RuntimeRequestId } from "@goat2/contracts";
import * as DateTime from "effect/DateTime";
import { describe, expect, it } from "vitest";

import { presentThreadShell } from "./models.ts";
import { v2ThreadShell } from "./__tests__/orchestrationV2Fixtures.ts";
import { isThreadWorking } from "./threadInbox.ts";
import { canSnooze, effectiveSnoozed } from "./threadSettled.ts";

const environmentId = EnvironmentId.make("environment-v2");

describe("V2 client presentation", () => {
  it("keeps async questions in Working until the run completes", () => {
    const runId = RunId.make("run-async-question");
    const running = {
      ...v2ThreadShell,
      snoozedAt: DateTime.makeUnsafe("2026-06-19T23:59:00.000Z"),
      snoozedUntil: DateTime.makeUnsafe("2026-06-20T01:00:00.000Z"),
      latestRunId: runId,
      activeRunId: runId,
      status: "running" as const,
      pendingRuntimeRequest: {
        id: RuntimeRequestId.make("request-async-question"),
        kind: "user_input" as const,
        createdAt: v2ThreadShell.updatedAt,
        blocking: false,
      },
    };
    const active = presentThreadShell(environmentId, running);
    expect(active.hasPendingUserInput).toBe(false);
    expect(isThreadWorking(active)).toBe(true);
    expect(canSnooze(active, { now: "2026-06-20T00:05:00.000Z" })).toBe(true);

    const completed = presentThreadShell(environmentId, {
      ...running,
      activeRunId: null,
      status: "completed",
    });
    expect(completed.hasPendingUserInput).toBe(true);
    expect(isThreadWorking(completed)).toBe(false);
    expect(effectiveSnoozed(active, { now: "2026-06-20T00:05:00.000Z" })).toBe(false);
  });

  it("keeps blocking and legacy questions out of Working", () => {
    for (const capability of [{ blocking: true }, {}]) {
      const shell = presentThreadShell(environmentId, {
        ...v2ThreadShell,
        latestRunId: RunId.make("run-blocking-question"),
        activeRunId: RunId.make("run-blocking-question"),
        status: "running",
        pendingRuntimeRequest: {
          id: RuntimeRequestId.make("request-blocking-question"),
          kind: "user_input",
          createdAt: v2ThreadShell.updatedAt,
          ...capability,
        },
      });
      expect(shell.hasPendingUserInput).toBe(true);
      expect(isThreadWorking(shell)).toBe(false);
    }
  });

  it("parks a thread that never ran at idle while a pull request watch holds it", () => {
    const watch = {
      taskId: "pull-request-watch:github.com/acme/app#1",
      kind: "monitor" as const,
      awaited: true as const,
    };
    const watched = presentThreadShell(environmentId, {
      ...v2ThreadShell,
      latestRunId: null,
      activeProviderThreadId: null,
      activeRunId: null,
      status: "idle",
      pendingBackgroundTasks: [watch],
    });
    expect(watched.runtime).toMatchObject({ status: "idle", activeRunId: null });
    expect(
      presentThreadShell(environmentId, {
        ...v2ThreadShell,
        latestRunId: null,
        activeProviderThreadId: null,
        status: "idle",
        pendingBackgroundTasks: [],
      }).runtime,
    ).toBeNull();
  });

  it("keeps an imported thread that never ran out of Working", () => {
    const imported = presentThreadShell(environmentId, {
      ...v2ThreadShell,
      historyOrigin: "v1_import",
      activeProviderThreadId: ProviderThreadId.make("provider-thread-imported"),
      latestRunId: null,
      activeRunId: null,
      status: "idle",
      pendingBackgroundTasks: [],
    });
    expect(isThreadWorking(imported)).toBe(false);
  });

  it.each([
    { kinds: ["command"], expected: "completed" },
    { kinds: ["command", "subagent"], expected: "idle" },
    { kinds: ["background_task"], expected: "idle" },
  ] as const)("presents a completed shell with $kinds as $expected", ({ kinds, expected }) => {
    const pendingBackgroundTasks = kinds.map((kind, index) => ({
      taskId: `bg-${index}`,
      kind,
    }));
    const shell = presentThreadShell(environmentId, {
      ...v2ThreadShell,
      latestRunId: RunId.make("run-completed"),
      activeRunId: null,
      status: "completed",
      pendingBackgroundTasks,
    });

    expect(shell.latestRun?.status).toBe("completed");
    expect(shell.runtime).toMatchObject({ status: expected, activeRunId: null });
    expect(shell.pendingBackgroundTasks).toEqual(pendingBackgroundTasks);
  });

  it.each(["running", "waiting"] as const)(
    "preserves shell %s while only commands remain in the roster",
    (status) => {
      const runId = RunId.make("run-command");
      const shell = presentThreadShell(environmentId, {
        ...v2ThreadShell,
        latestRunId: runId,
        activeRunId: runId,
        status,
        pendingBackgroundTasks: [{ taskId: "dev-server", kind: "command" }],
      });

      expect(shell.latestRun?.status).toBe(status);
      expect(shell.runtime).toMatchObject({ status, activeRunId: runId });
      expect(shell.pendingBackgroundTasks).toEqual([{ taskId: "dev-server", kind: "command" }]);
    },
  );

  it("keeps a failed latest run failed while background tasks are still pending", () => {
    const shell = presentThreadShell(environmentId, {
      ...v2ThreadShell,
      latestRunId: RunId.make("run-failed"),
      activeRunId: null,
      status: "failed",
      lastError: "Provider turn failed",
      pendingBackgroundTasks: [
        { taskId: "bg-1", description: "Watch build", kind: "monitor", awaited: true },
      ],
    });

    expect(shell.runtime).toMatchObject({ status: "failed", lastError: "Provider turn failed" });
    expect(shell.pendingBackgroundTasks).toHaveLength(1);
  });

  it("keeps an older active run visible over a newer cancelled run", () => {
    const activeRunId = RunId.make("run-active");
    const cancelledRunId = RunId.make("run-cancelled");
    const shell = presentThreadShell(environmentId, {
      ...v2ThreadShell,
      latestRunId: cancelledRunId,
      latestRunStartedAt: null,
      latestRunCompletedAt: DateTime.makeUnsafe("2026-06-20T01:05:00.000Z"),
      activeRunId,
      activityRunStatus: "running",
      status: "cancelled",
      pendingBackgroundTasks: [],
    });

    expect(shell.latestRun).toMatchObject({ runId: cancelledRunId, status: "cancelled" });
    expect(shell.runtime).toMatchObject({
      status: "running",
      activeRunId,
    });
  });

  it("keeps a post-settlement background roster ahead of activity status", () => {
    const activeRunId = RunId.make("run-active");
    const shell = presentThreadShell(environmentId, {
      ...v2ThreadShell,
      latestRunId: RunId.make("run-cancelled"),
      activeRunId,
      activityRunStatus: "running",
      status: "cancelled",
      pendingBackgroundTasks: [
        { taskId: "bg-activity", description: "background work", kind: "background_task" },
      ],
    });

    expect(shell.runtime).toMatchObject({ status: "idle", activeRunId });
  });

  it("parks runtime idle over stale shell running when the roster is nonempty", () => {
    const runId = RunId.make("run-stale-running");
    const shell = presentThreadShell(environmentId, {
      ...v2ThreadShell,
      latestRunId: runId,
      activeRunId: runId,
      status: "running",
      pendingBackgroundTasks: [
        { taskId: "bg-1", description: "Watch build", kind: "monitor", awaited: true },
      ],
    });

    expect(shell.latestRun).toMatchObject({ runId, status: "running" });
    expect(shell.runtime).toMatchObject({
      status: "idle",
      activeRunId: runId,
    });
    expect(shell.pendingBackgroundTasks).toEqual([
      { taskId: "bg-1", description: "Watch build", kind: "monitor", awaited: true },
    ]);
  });
  
    
  });
