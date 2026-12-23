import { survivingRestartNotice } from "./threadExecution.ts";
import {
  TurnItemId,
  RuntimeRequestId,
  NodeId,
  MessageId,
  ProviderInstanceId,
  ProviderThreadId,
  ProviderSessionId,
  ProviderDriverKind,
  RunId,
  ThreadId,
  type OrchestrationV2RunStatus,
  type OrchestrationV2RuntimeRequest,
} from "@goat2/contracts";
import * as DateTime from "effect/DateTime";
import { describe, expect, it } from "vitest";

import { v2Projection } from "./__tests__/orchestrationV2Fixtures.ts";
import {
  notificationChildThreadId,
  deriveProviderExtensionStatuses,
  presentPendingBackgroundWork,
  presentProviderGoal,
  presentRunStop,
} from "./threadExecution.ts";

const now = DateTime.makeUnsafe("2026-07-28T10:00:00.000Z");

function request(
  id: string,
  status: OrchestrationV2RuntimeRequest["status"],
): OrchestrationV2RuntimeRequest {
  return {
    id: RuntimeRequestId.make(id),
    nodeId: NodeId.make(`node-${id}`),
    providerTurnId: null,
    nativeRequestRef: null,
    kind: "command",
    status,
    responseCapability: { type: "not_resumable", reason: "Session ended." },
    createdAt: now,
    resolvedAt: status === "pending" ? null : now,
  };
}

function run(id: string, ordinal: number, status: OrchestrationV2RunStatus) {
  return {
    id: RunId.make(id),
    threadId: v2Projection.thread.id,
    ordinal,
    providerInstanceId: v2Projection.thread.providerInstanceId,
    modelSelection: v2Projection.thread.modelSelection,
    providerThreadId: null,
    userMessageId: MessageId.make(`message-${id}`),
    rootNodeId: null,
    activeAttemptId: null,
    status,
    requestedAt: now,
    startedAt: status === "queued" ? null : now,
    completedAt: null,
    checkpointId: null,
    contextHandoffId: null,
  };
}

describe("thread execution presentation", () => {
  it("shows extension statuses only from the selected provider's current live session", () => {
    const instanceId = v2Projection.thread.modelSelection.instanceId;
    const providerThreadId = ProviderThreadId.make("native-status-thread");
    const sessionId = ProviderSessionId.make("native-status-session");
    const statuses = [{ key: "watch", text: "Watching" }];
    const projection = {
      thread: { ...v2Projection.thread, activeProviderThreadId: providerThreadId },
      providerThreads: [
        { id: providerThreadId, providerSessionId: sessionId, providerInstanceId: instanceId },
      ],
      providerSessions: [
        {
          id: sessionId,
          providerInstanceId: instanceId,
          status: "ready" as const,
          extensionStatuses: statuses,
        },
      ],
    };
    expect(deriveProviderExtensionStatuses(projection)).toEqual(statuses);
    expect(
      deriveProviderExtensionStatuses({
        ...projection,
        providerSessions: [
          ...projection.providerSessions,
          {
            ...projection.providerSessions[0]!,
            id: ProviderSessionId.make("unrelated"),
            extensionStatuses: [{ key: "wrong", text: "Wrong session" }],
          },
        ],
      }),
    ).toEqual(statuses);
    expect(
      deriveProviderExtensionStatuses({
        ...projection,
        providerSessions: [{ ...projection.providerSessions[0]!, status: "stopped" }],
      }),
    ).toEqual([]);
    expect(
      deriveProviderExtensionStatuses({
        ...projection,
        providerSessions: [{ ...projection.providerSessions[0]!, status: "error" }],
      }),
    ).toEqual(statuses);
    expect(
      deriveProviderExtensionStatuses({
        ...projection,
        providerSessions: [
          { ...projection.providerSessions[0]!, status: "error", extensionStatuses: [] },
        ],
      }),
    ).toEqual([]);
    expect(
      deriveProviderExtensionStatuses({
        ...projection,
        providerSessions: [{ ...projection.providerSessions[0]!, extensionStatuses: undefined }],
      }),
    ).toEqual([]);
    expect(
      deriveProviderExtensionStatuses({
        ...projection,
        thread: {
          ...projection.thread,
          modelSelection: { instanceId: ProviderInstanceId.make("other"), model: "default" },
        },
      }),
    ).toEqual([]);
    expect(deriveProviderExtensionStatuses(null)).toEqual([]);
  });
  
  
  
  
  
  
  
    
  
  });

describe("presentRunStop", () => {
  const signal = (type: "run_interrupt_request" | "run_interrupt_result", runId: RunId) => ({
    id: TurnItemId.make(`${type}:${runId}`),
    threadId: v2Projection.thread.id,
    runId,
    nodeId: null,
    providerThreadId: null,
    providerTurnId: null,
    nativeItemRef: null,
    parentItemId: null,
    ordinal: 1,
    status: type === "run_interrupt_result" ? ("interrupted" as const) : ("completed" as const),
    title: "Interrupt",
    startedAt: now,
    completedAt: now,
    updatedAt: now,
    type,
    message: "Stopped by user",
  });
  const running = run("run-stopping", 1, "running");
  const request = signal("run_interrupt_request", running.id);

  it.each([
    { name: "no Stop", runs: [running], turnItems: [], state: null },
    {
      name: "a Stop the agent is winding down",
      runs: [running],
      turnItems: [request],
      state: "stopping",
    },
    {
      name: "a Stop the provider never confirmed",
      runs: [running],
      turnItems: [{ ...request, unresponsiveAt: now }],
      state: "unresponsive",
    },
    {
      name: "a Stop that ended the run",
      runs: [running],
      turnItems: [request, signal("run_interrupt_result", running.id)],
      state: null,
    },
    {
      name: "a settled run's background work still stopping",
      runs: [{ ...running, status: "completed" as const, completedAt: now }],
      turnItems: [request],
      state: null,
    },
    {
      name: "a settled run whose background work ignored Stop",
      runs: [{ ...running, status: "completed" as const, completedAt: now }],
      turnItems: [{ ...request, unresponsiveAt: now }],
      state: "unresponsive",
    },
    {
      name: "a settled run whose background work ignored Stop, with a queued follow-up",
      runs: [
        { ...running, status: "completed" as const, completedAt: now },
        run("run-queued", 2, "queued"),
      ],
      turnItems: [{ ...request, unresponsiveAt: now }],
      state: "unresponsive",
    },
  ])("presents $name", ({ runs, turnItems, state }) => {
    expect(presentRunStop({ runs, turnItems, providerThreads: [] })?.state ?? null).toBe(state);
  });

  it("marks a cloud run's Stop so clients never offer Force stop", () => {
    const providerThreadId = ProviderThreadId.make("provider-thread-cloud");
    const providerThreads = [{ id: providerThreadId, cloudTask: {} }] as unknown as Parameters<
      typeof presentRunStop
    >[0]["providerThreads"];
    expect(
      presentRunStop({
        runs: [{ ...running, providerThreadId }],
        turnItems: [{ ...request, unresponsiveAt: now }],
        providerThreads,
      }),
    ).toMatchObject({ state: "unresponsive", cloud: true });
  });

  it.each([false, undefined, true])(
    "keeps OpenCode Stop visible with process ownership %s",
    (ownsProcess) => {
      const providerThreadId = ProviderThreadId.make("provider-thread-opencode");
      const providerSessionId = ProviderSessionId.make("provider-session-opencode");
      const driver = ProviderDriverKind.make("opencode");
      const projection = {
        runs: [{ ...running, providerThreadId }],
        turnItems: [{ ...request, unresponsiveAt: now }],
        providerThreads: [
          { id: providerThreadId, driver, providerSessionId },
        ] as unknown as typeof v2Projection.providerThreads,
        providerSessions: [
          {
            id: providerSessionId,
            status: "running",
            capabilities: { sessions: { ownsProcess } },
          },
        ] as unknown as typeof v2Projection.providerSessions,
      };
      expect(presentRunStop(projection)).toMatchObject({
        state: "unresponsive",
        forceStopSupported: ownsProcess === true,
      });
    },
  );
});

it("question notifications do not masquerade as child-thread navigation", () => {
  const childThreadId = ThreadId.make("child");
  expect(
    notificationChildThreadId({
      kind: "question",
      threadId: childThreadId,
      requestId: RuntimeRequestId.make("question"),
      humanRequired: false,
    }),
  ).toBeUndefined();
  expect(notificationChildThreadId({ kind: "subagent", childThreadId })).toBe(childThreadId);
  expect(notificationChildThreadId({ kind: "delegated_task", taskIds: [], childThreadId })).toBe(
    childThreadId,
  );
});

describe("presentProviderGoal", () => {
  it("rolls token counts that round to 1000k over to 1m", () => {
    const usage = (tokensUsed: number) =>
      presentProviderGoal(
        { objective: "Ship the feature", status: "active", tokensUsed, tokenBudget: 2_000_000 },
        true,
      ).usage;
    expect(usage(999_499)).toBe("999k / 2m tokens");
    expect(usage(999_500)).toBe("1m / 2m tokens");
    expect(usage(999_999)).toBe("1m / 2m tokens");
    expect(usage(1_000_000)).toBe("1m / 2m tokens");
    expect(
      presentProviderGoal(
        {
          objective: "Ship the feature",
          status: "paused",
          tokensUsed: 999_500,
          tokenBudget: 999_500,
        },
        false,
      ).usage,
    ).toBe("1m / 1m tokens");
  });
});

describe("presentPendingBackgroundWork", () => {
  it("clarifies named waiting monitors and running commands (#28969)", () => {
    expect(
      presentPendingBackgroundWork([
        { taskId: "1", kind: "monitor", description: "Check build", awaited: true },
      ])?.title,
    ).toBe("Waiting · Check build");
    expect(
      presentPendingBackgroundWork([{ taskId: "2", kind: "command", description: "git status" }])
        ?.title,
    ).toBe("Running · git status");
  });
  it("names a command by its script rather than its shell (#28446)", () => {
    const presentation = presentPendingBackgroundWork([
      {
        taskId: "call_1",
        kind: "command",
        description: `/bin/zsh -lc "mv a.ts b.ts\ncat > b.ts <<'EOF'\nexport {};\nEOF"`,
      },
    ]);
    expect(presentation?.items[0]?.label).toBe("mv a.ts b.ts\ncat > b.ts <<'EOF'\nexport {};\nEOF");
  });
});

it("shows restart waiting only for the active surviving provider turn", () => {
  const turn = {
    runAttemptId: "attempt",
    ordinal: 1,
    status: "running",
    survivingRestart: { nativeStartedAt: null },
  } as const;
  const run = { activeAttemptId: "attempt", status: "running" } as const;
  expect(survivingRestartNotice(run, [turn])).toBe(
    "Running since before the server restarted. Progress shows when this turn finishes.",
  );
  expect(survivingRestartNotice({ ...run, status: "completed" }, [turn])).toBeNull();
  expect(survivingRestartNotice(run, [{ ...turn, status: "completed" }])).toBeNull();
  expect(survivingRestartNotice(run, [{ ...turn, survivingRestart: undefined }])).toBeNull();
});
