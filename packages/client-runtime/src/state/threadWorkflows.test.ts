import { describe, expect, it } from "vite-plus/test";
import { RunId, ThreadId, type OrchestrationV2ThreadProjection } from "@goat2/contracts";

import {
  canForkProjectedAssistantItem,
  deriveThreadQueueWorkflowState,
  getUserQueuedThreadRuns,
  resolveLatestMergeBackRun,
  runStopRequested,
  threadForkAvailability,
  threadCanSteer,
  threadSupportsProviderHandoff,
} from "./threadWorkflows.ts";

const capabilities = (input?: {
  readonly queued?: boolean;
  readonly steer?: boolean;
  readonly restartSteer?: boolean;
  readonly interrupt?: boolean;
  readonly nativeFork?: boolean;
  readonly portableFork?: boolean;
}) =>
  ({
    turns: {
      supportsQueuedMessages: input?.queued ?? false,
      supportsActiveSteering: input?.steer ?? false,
      supportsSteeringByInterruptRestart: input?.restartSteer ?? false,
      supportsInterrupt: input?.interrupt ?? false,
    },
    threads: {
      canForkThread: input?.nativeFork ?? false,
      canForkFromTurn: input?.nativeFork ?? false,
    },
    identity: { nativeThreadIds: input?.nativeFork ? "strong" : "none" },
    context: { supportsFullThreadHandoff: input?.portableFork ?? false },
  }) as never;

describe("thread workflows", () => {
  it("detects when Stop has already reached the active run", () => {
    const activeRunId = RunId.make("active");
    const otherRunId = RunId.make("other");
    const projection = {
      turnItems: [{ runId: activeRunId, type: "run_interrupt_request" }],
    } as unknown as OrchestrationV2ThreadProjection;

    expect(runStopRequested(projection, activeRunId)).toBe(true);
    expect(runStopRequested(projection, otherRunId)).toBe(false);
    expect(runStopRequested(projection, null)).toBe(false);
    expect(runStopRequested(null, activeRunId)).toBe(false);
  });

  it.each([
    ["queue only", { queued: true }, false, false],
    ["session still attaching", undefined, false, true],
    ["native steering", { steer: true }, false, true],
    ["interrupt and restart", { interrupt: true, restartSteer: true }, false, true],
    ["restart without interrupt", { restartSteer: true }, false, false],
    ["explicit compaction", { steer: true }, true, false],
  ] as const)("gates composer steering for %s", (_, turns, compactCommandIsActive, expected) => {
    const projection = {
      thread: { id: "thread", activeProviderThreadId: "provider-thread" },
      runs: [{ id: "active", status: "running", providerThreadId: "provider-thread" }],
      providerThreads: [{ id: "provider-thread", providerSessionId: "session" }],
      providerSessions: [
        ...(turns === undefined
          ? []
          : [{ id: "session", status: "running", capabilities: capabilities(turns) }]),
        { id: "other", status: "ready", capabilities: capabilities({ steer: true }) },
      ],
      messages: [],
      turnItems: [],
    } as unknown as OrchestrationV2ThreadProjection;
    expect(
      threadCanSteer(projection, {
        compactCommandIsActive,
        compactionRunning: false,
        activeRunId: projection.runs[0]!.id,
      }),
    ).toBe(expected);
  });

  it("blocks steering once Stop has reached the active run", () => {
    const activeRunId = RunId.make("active");
    const projection = {
      thread: { id: "thread", activeProviderThreadId: "provider-thread" },
      runs: [{ id: activeRunId, status: "running", providerThreadId: "provider-thread" }],
      providerThreads: [{ id: "provider-thread", providerSessionId: "session" }],
      providerSessions: [
        { id: "session", status: "running", capabilities: capabilities({ steer: true }) },
      ],
      messages: [],
      turnItems: [{ runId: activeRunId, type: "run_interrupt_request" }],
    } as unknown as OrchestrationV2ThreadProjection;
    expect(
      threadCanSteer(projection, {
        compactCommandIsActive: false,
        compactionRunning: false,
        activeRunId,
      }),
    ).toBe(false);
  });

  it("skips message history classification when no runs are queued", () => {
    let metadataReads = 0;
    const message = {
      id: "message",
      get delegatedCompletion() {
        metadataReads++;
        return undefined;
      },
    };
    const projection = {
      runs: [{ id: "active", status: "running", userMessageId: "message", ordinal: 1 }],
      messages: [message],
    } as never;

    expect(getUserQueuedThreadRuns(projection)).toEqual([]);
    expect(metadataReads).toBe(0);
  });

  it("allows a completed thread to switch providers after its session detaches", () => {
    const projection = {
      thread: {
        id: "thread",
        activeProviderThreadId: "provider-thread",
        modelSelection: { instanceId: "cursor", model: "grok-4.7" },
      },
      runs: [{ id: "run", status: "completed" }],
      providerSessions: [],
      providerThreads: [
        {
          id: "provider-thread",
          appThreadId: "thread",
          providerInstanceId: "cursor",
          providerSessionId: "detached-session",
          nativeThreadRef: { driver: "cursor", nativeId: "agent-123", strength: "strong" },
        },
      ],
    } as unknown as OrchestrationV2ThreadProjection;

    expect(threadSupportsProviderHandoff(projection)).toBe(true);
    expect(
      threadSupportsProviderHandoff({
        ...projection,
        runs: [{ ...projection.runs[0]!, status: "running" }],
      }),
    ).toBe(false);
    expect(
      threadSupportsProviderHandoff({
        ...projection,
        providerThreads: [{ ...projection.providerThreads[0]!, nativeThreadRef: null }],
      }),
    ).toBe(false);
  });

  it("sorts queued messages and gates reorder and promotion from capabilities", () => {
    const state = deriveThreadQueueWorkflowState({
      thread: { id: "thread", activeProviderThreadId: "provider-thread" },
      runs: [
        {
          id: "active",
          status: "running",
          providerThreadId: "provider-thread",
          activeAttemptId: "attempt-active",
          ordinal: 1,
        },
        { id: "later", status: "queued", userMessageId: "message-later", ordinal: 3 },
        {
          id: "first",
          status: "queued",
          userMessageId: "message-first",
          ordinal: 2,
          queuePosition: 1,
        },
      ],
      messages: [
        {
          id: "message-first",
          text: "First",
          createdBy: "agent",
          senderThreadId: "sender",
          attachments: [
            {
              type: "image",
              id: "attachment-first",
              name: "first.png",
              mimeType: "image/png",
              sizeBytes: 64,
            },
          ],
        },
        { id: "message-later", text: "Later" },
      ],
      providerTurns: [
        {
          id: "provider-turn-active",
          runAttemptId: "attempt-active",
          status: "running",
        },
      ],
      providerThreads: [
        {
          id: "provider-thread",
          appThreadId: "thread",
          providerSessionId: "provider-session",
        },
      ],
      providerSessions: [
        {
          id: "provider-session",
          status: "running",
          capabilities: capabilities({ queued: true, interrupt: true, restartSteer: true }),
        },
      ],
    } as never);

    expect(state.queuedRuns.map(({ run, text }) => [run.id, text])).toEqual([
      ["first", "First"],
      ["later", "Later"],
    ]);
    expect(state.queuedRuns[0]).toMatchObject({
      message: { createdBy: "agent", senderThreadId: "sender" },
    });
    expect(state.queuedRuns.map(({ attachments }) => attachments.map(({ id }) => id))).toEqual([
      ["attachment-first"],
      [],
    ]);
    expect(state.activeRun?.id).toBe("active");
    expect(state.canReorder).toBe(true);
    expect(state.canPromoteToSteer).toBe(true);
    expect(state.canSendNow).toBe(false);
  });

  it.each(["preparing", "starting", "running", "waiting"])(
    "allows queued promotion past a %s compaction without a steerable provider turn",
    (status) => {
      const state = deriveThreadQueueWorkflowState({
        thread: { id: "thread", activeProviderThreadId: null },
        runs: [
          { id: "compact", status, userMessageId: "message-compact", ordinal: 1 },
          { id: "queued", status: "queued", userMessageId: "message-queued", ordinal: 2 },
        ],
        messages: [
          { id: "message-compact", role: "user", text: "/compact", attachments: [] },
          { id: "message-queued", role: "user", text: "Next", attachments: [] },
        ],
        providerThreads: [],
        providerTurns: [],
        providerSessions: [],
      } as never);

      expect(state.canPromoteToSteer).toBe(true);
      expect(state.canReorder).toBe(false);
      expect(state.canSendNow).toBe(false);
    },
  );

  it.each(["completed", "interrupted", "cancelled", "failed"])(
    "allows sending a held message after a %s turn without a live session",
    (status) => {
      const state = deriveThreadQueueWorkflowState({
        thread: { id: "thread", activeProviderThreadId: null },
        runs: [
          { id: "previous", status, ordinal: 1 },
          { id: "queued", status: "queued", userMessageId: "message", ordinal: 2, queueHeld: true },
        ],
        messages: [{ id: "message", text: "Send this" }],
        providerThreads: [],
        providerTurns: [],
        providerSessions: [],
      } as never);

      expect(state.canSendNow).toBe(true);
      expect(state.canPromoteToSteer).toBe(false);
      expect(state.isHeld).toBe(true);
    },
  );

  it.each(["preparing", "starting", "running", "waiting"])(
    "does not offer send now while a turn is %s",
    (status) => {
      const state = deriveThreadQueueWorkflowState({
        thread: { id: "thread", activeProviderThreadId: null },
        runs: [{ id: "active", status, ordinal: 1 }],
        messages: [],
        providerThreads: [],
        providerTurns: [],
        providerSessions: [],
      } as never);

      expect(state.canSendNow).toBe(false);
    },
  );

  it("keeps held messages visible and clears the hold when they leave the queue", () => {
    for (const status of ["queued", "cancelled", "starting"] as const) {
      const state = deriveThreadQueueWorkflowState({
        thread: { id: "thread", activeProviderThreadId: null },
        runs: [{ id: "held", status, userMessageId: "message", ordinal: 1, queueHeld: true }],
        messages: [{ id: "message", text: "Saved message" }],
        providerThreads: [],
        providerTurns: [],
        providerSessions: [],
      } as never);
      expect(state.isHeld).toBe(status === "queued");
      expect(state.queuedRuns.map(({ text }) => text)).toEqual(
        status === "queued" ? ["Saved message"] : [],
      );
    }
  });

  it("hides automatic completion delivery from the visible queue", () => {
    const state = deriveThreadQueueWorkflowState({
      thread: { id: "thread", activeProviderThreadId: null },
      runs: [
        {
          id: "provider-wake",
          status: "queued",
          userMessageId: "provider-wake",
          ordinal: 4,
          queuePosition: 3,
        },
        {
          id: "automatic",
          status: "queued",
          userMessageId: "message-automatic",
          ordinal: 2,
          queuePosition: 1,
        },
        {
          id: "visible",
          status: "queued",
          userMessageId: "message-visible",
          ordinal: 3,
          queuePosition: 2,
        },
      ],
      messages: [
        {
          id: "provider-wake",
          text: "Model-facing text",
          notification: {
            source: { kind: "monitor" },
            outcome: "updated",
            summary: "Monitor updated",
          },
        },
        {
          id: "message-automatic",
          text: "A delegated task reached a terminal state.",
          delegatedCompletion: {
            generation: 1,
            parentRunId: "run:parent",
            taskIds: ["task:child"],
          },
        },
        { id: "message-visible", text: "Visible queued message" },
      ],
      providerTurns: [],
      providerThreads: [],
      providerSessions: [],
    } as never);

    expect(state.queuedRuns.map(({ run, text }) => [run.id, text])).toEqual([
      ["visible", "Visible queued message"],
    ]);
  });

  it("removes only the promoted head from the visible queue", () => {
    const state = deriveThreadQueueWorkflowState({
      thread: { id: "thread", activeProviderThreadId: "provider-thread" },
      runs: [
        {
          id: "promoted",
          status: "starting",
          userMessageId: "message-promoted",
          providerThreadId: "provider-thread",
          ordinal: 2,
          queuePosition: null,
        },
        {
          id: "still-queued",
          status: "queued",
          userMessageId: "message-still-queued",
          providerThreadId: "provider-thread",
          ordinal: 3,
          queuePosition: 2,
        },
      ],
      messages: [
        { id: "message-promoted", text: "Run now" },
        { id: "message-still-queued", text: "Wait longer" },
      ],
      providerTurns: [],
      providerThreads: [],
      providerSessions: [],
    } as never);

    expect(state.activeRun?.id).toBe("promoted");
    expect(state.queuedRuns.map(({ run, text }) => [run.id, text])).toEqual([
      ["still-queued", "Wait longer"],
    ]);
  });

  it.each(["preparing", "starting", "waiting"] as const)(
    "defers steering during setup and blocks it while waiting (%s)",
    (status) => {
      const state = deriveThreadQueueWorkflowState({
        thread: { id: "thread", activeProviderThreadId: "provider-thread" },
        runs: [
          {
            id: "active",
            status,
            providerThreadId: "provider-thread",
            activeAttemptId: "attempt-active",
            ordinal: 1,
          },
          { id: "queued", status: "queued", userMessageId: "message", ordinal: 2 },
        ],
        messages: [{ id: "message", text: "Queued" }],
        providerTurns: [
          {
            id: "provider-turn-active",
            runAttemptId: "attempt-active",
            status: status === "waiting" ? "completed" : "starting",
          },
        ],
        providerThreads: [
          {
            id: "provider-thread",
            appThreadId: "thread",
            providerSessionId: "provider-session",
          },
        ],
        providerSessions: [
          {
            id: "provider-session",
            status: "running",
            capabilities: capabilities({ queued: true, steer: true }),
          },
        ],
      } as never);

      expect(state.canPromoteToSteer).toBe(false);
    },
  );

  it("allows native, portable, and capability-unknown exact-run forks", () => {
    const projectedItem = {
      item: { type: "assistant_message", runId: "run", status: "completed" },
    } as never;

    expect(
      canForkProjectedAssistantItem({
        projectedItem,
        capabilities: capabilities({ nativeFork: true }),
      }),
    ).toBe(true);
    expect(
      canForkProjectedAssistantItem({
        projectedItem,
        capabilities: capabilities({ portableFork: true }),
      }),
    ).toBe(true);
    expect(canForkProjectedAssistantItem({ projectedItem })).toBe(true);
    expect(
      canForkProjectedAssistantItem({
        projectedItem: {
          item: { type: "assistant_message", runId: "run", status: "running" },
        } as never,
      }),
    ).toBe(false);
  });

  it("merges the newest provider-finished run while checkpoint capture is pending", () => {
    const projection = {
      runs: [
        { id: "newest-queued", status: "queued", ordinal: 3 },
        { id: "older-completed", status: "completed", ordinal: 1 },
        { id: "newest-finished", status: "waiting", ordinal: 2 },
      ],
    } as never;

    expect(resolveLatestMergeBackRun(projection)?.id).toBe("newest-finished");
  });

  it.each(["preparing", "starting", "running"] as const)(
    "does not merge older history while a newer run is %s",
    (status) => {
      const projection = {
        runs: [
          { id: "older-completed", status: "completed", ordinal: 1 },
          { id: "newer-active", status, ordinal: 2 },
        ],
      } as never;

      expect(resolveLatestMergeBackRun(projection)).toBeNull();
    },
  );
});

describe("thread fork availability", () => {
  type AvailabilityInput = Parameters<typeof threadForkAvailability>[0];
  type AvailabilityOverrides = {
    readonly thread?: Partial<AvailabilityInput["thread"]>;
    readonly capabilities?: AvailabilityInput["capabilities"];
    readonly project?: AvailabilityInput["project"];
    readonly cloud?: boolean;
    readonly viaHubProxy?: boolean;
  };
  const availability = (overrides?: AvailabilityOverrides): AvailabilityInput => ({
    thread: {
      latestRunId: RunId.make("run"),
      worktreePath: null,
      ...overrides?.thread,
    },
    capabilities: overrides?.capabilities ?? { threadForkWorkspace: true },
    project: overrides?.project ?? { isGitRepository: true, isScratch: false },
    cloud: overrides?.cloud ?? false,
    viaHubProxy: overrides?.viaHubProxy ?? false,
  });

  it.each([
    [
      "a side chat cannot be forked",
      { thread: { sideChatOf: ThreadId.make("parent") } },
      { canFork: false, canForkIntoWorktree: false, reason: "A side chat cannot be forked." },
    ],
    [
      "a thread with no finished turn cannot be forked",
      { thread: { latestRunId: null } },
      {
        canFork: false,
        canForkIntoWorktree: false,
        reason: "This thread has no turn to fork from yet.",
      },
    ],
    [
      "a server that forks offers both the checkout and a new worktree",
      {},
      { canFork: true, canForkIntoWorktree: true, inWorktree: false, reason: null },
    ],
    [
      "a server without fork support offers only the same checkout",
      { capabilities: {} },
      { canFork: true, canForkIntoWorktree: false, inWorktree: false, reason: null },
    ],
    [
      "a hub-proxied server without fork support asks for an update",
      { capabilities: {}, viaHubProxy: true },
      {
        canFork: false,
        canForkIntoWorktree: false,
        reason: "Update this server to fork from here.",
      },
    ],
    [
      "a cloud thread cannot fork into a worktree",
      { cloud: true },
      { canFork: true, canForkIntoWorktree: false, reason: null },
    ],
    [
      "a scratch project cannot fork into a worktree",
      { project: { isGitRepository: true, isScratch: true } },
      { canFork: true, canForkIntoWorktree: false, reason: null },
    ],
    [
      "a non-git project cannot fork into a worktree",
      { project: { isGitRepository: false, isScratch: false } },
      { canFork: true, canForkIntoWorktree: false, reason: null },
    ],
    [
      "an unknown project still offers a worktree fork",
      { project: null },
      { canFork: true, canForkIntoWorktree: true, reason: null },
    ],
    [
      "a thread already in a worktree reports it",
      { thread: { worktreePath: "/workspace/fork" } },
      { canFork: true, canForkIntoWorktree: true, inWorktree: true, reason: null },
    ],
  ] as const)("reports what the fork entry offers when %s", (_label, overrides, expected) => {
    expect(threadForkAvailability(availability(overrides))).toMatchObject(expected);
  });
});
