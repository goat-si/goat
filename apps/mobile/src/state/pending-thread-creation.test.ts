import {
  CommandId,
  EnvironmentId,
  MessageId,
  ProjectId,
  ProviderInstanceId,
  RunId,
  ThreadId,
} from "@goat/contracts";
import { isThreadWorking } from "@goat/client-runtime/state/thread-inbox";
import { selectPendingAcknowledgedMessages } from "../features/threads/pending-thread-feed";
import { buildThreadFeed } from "../lib/threadActivity";
import {
  applyThreadEvent,
  emptyThreadState,
  projectGoat2Thread,
} from "../../../../packages/v1/client-runtime/src/goat2/threadProjection";
import { describe, expect, it } from "vite-plus/test";

import { appAtomRegistry } from "./atom-registry";
import {
  clearPendingThreadCreationOutcome,
  pendingThreadCreationOutcomesAtom,
  pendingThreadCreationMessage,
  pendingThreadCreationShell,
  recordPendingThreadCreationOutcome,
  resolvePendingThreadCreation,
  selectThreadCreationDetail,
  withLaunchingThreads,
  type PendingThreadCreation,
} from "./pending-thread-creation";
import type { QueuedThreadMessage } from "./thread-outbox-model";
import { isThreadMessageEchoed } from "./thread-message-confirmation";

const creation: QueuedThreadMessage = {
  environmentId: EnvironmentId.make("environment-1"),
  threadId: ThreadId.make("thread-1"),
  messageId: MessageId.make("message-1"),
  commandId: CommandId.make("command-1"),
  text: "Fix the flaky login test",
  attachments: [
    {
      id: "draft-image",
      type: "image",
      name: "screen.png",
      mimeType: "image/png",
      sizeBytes: 10,
      previewUri: "data:image/png;base64,AAAA",
    },
  ],
  modelSelection: { instanceId: ProviderInstanceId.make("codex"), model: "gpt-5.6-sol" },
  runtimeMode: "full-access",
  creation: {
    projectId: ProjectId.make("project-1"),
    workspaceMode: "worktree",
    branch: "main",
    worktreePath: null,
  },
  createdAt: "2026-08-24T12:00:00.000Z",
};

describe("resolvePendingThreadCreation", () => {
  const threadKey = `${creation.environmentId}:${creation.threadId}`;
  const pending: PendingThreadCreation = { message: creation, outcome: null };
  const prompt = { id: creation.messageId };

  it("reconciles a host-assigned launch input id using the exact accepted command id", () => {
    const hostThreadId = ThreadId.make("host-launch-thread");
    const message = { ...creation, threadId: hostThreadId };
    let state = applyThreadEvent(emptyThreadState(hostThreadId), {
      type: "thread_event", subId: "subscription", threadId: hostThreadId,
      line: {
        v: 1, seq: 1, at: "2026-12-03T00:00:00Z", type: "input.accepted",
        inputId: "in-host-1", clientRequestId: message.commandId,
        from: { kind: "user" }, mode: "steer", text: message.text, startsRun: true,
      },
    });
    const early = projectGoat2Thread(state, { environmentId: message.environmentId });
    expect(early.messages.map((entry) => entry.id)).toEqual(["in-host-1"]);
    const delivered: PendingThreadCreation = {
      message,
      outcome: { kind: "delivered", message, resolvedThreadId: hostThreadId },
    };
    // The bubble is replaced as soon as the echo arrives, even before a run starts.
    expect(isThreadMessageEchoed(message, early.messages)).toBe(true);
    const feed = buildThreadFeed(early.visibleTurnItems, {
      anchoredMessages: isThreadMessageEchoed(message, early.messages)
        ? []
        : [pendingThreadCreationMessage(message)],
    });
    expect(feed.filter((entry) => entry.type === "message").map((entry) => entry.id)).toEqual([
      "in-host-1",
    ]);
    expect(resolvePendingThreadCreation({
      threadKey: `${message.environmentId}:${hostThreadId}`,
      pending: delivered,
      previous: null,
      detail: early,
    })).toBe(delivered);
    expect(isThreadMessageEchoed({ ...message, commandId: CommandId.make("another-command") }, early.messages)).toBe(false);
    expect(isThreadMessageEchoed({ ...message, threadId: ThreadId.make("another-thread") }, [{ id: "in-host-1" }])).toBe(false);
    state = applyThreadEvent(state, {
      type: "thread_event", subId: "subscription", threadId: hostThreadId,
      line: { v: 1, seq: 2, at: "2026-12-03T00:00:01Z", type: "run.started", runId: "run-1", inputIds: ["in-host-1"], generation: 1, engineRef: null },
    });
    state = applyThreadEvent(state, {
      type: "thread_event", subId: "subscription", threadId: hostThreadId,
      line: { v: 1, seq: 3, at: "2026-12-03T00:00:02Z", type: "run.finished", runId: "run-1", outcome: "completed" },
    });
    const detail = projectGoat2Thread(state, { environmentId: message.environmentId });
    expect(resolvePendingThreadCreation({
      threadKey: `${message.environmentId}:${hostThreadId}`,
      pending: delivered,
      previous: null,
      detail,
    })).toBeNull();
    expect(selectPendingAcknowledgedMessages([{ ...message, sequence: 100 }], {
      threadKey: `${message.environmentId}:${hostThreadId}`,
      queuedMessages: [],
      sequence: 1,
      projectedMessages: detail.messages,
    })).toEqual([]);
  });

  it("keeps setup visible through the prompt echo and shell cleanup until detail has a turn", () => {
    let previous = resolvePendingThreadCreation({
      threadKey,
      pending,
      previous: null,
      detail: null,
    });
    expect(previous).toBe(pending);

    previous = resolvePendingThreadCreation({
      threadKey,
      pending,
      previous,
      detail: { messages: [], latestTurn: null, session: null },
    });
    expect(previous).toBe(pending);

    previous = resolvePendingThreadCreation({
      threadKey,
      pending,
      previous,
      detail: { messages: [prompt], latestTurn: null, session: { status: "starting" } },
    });
    expect(previous).toBe(pending);

    previous = resolvePendingThreadCreation({
      threadKey,
      pending: null,
      previous,
      detail: { messages: [prompt], latestTurn: null, session: { status: "starting" } },
    });
    expect(previous).toBe(pending);

    expect(
      resolvePendingThreadCreation({
        threadKey,
        pending: null,
        previous,
        detail: {
          messages: [prompt],
          latestTurn: { turnId: "turn-1" },
          session: { status: "running" },
        },
      }),
    ).toBeNull();
  });

  it("keeps the prompt until both the turn and its message have arrived", () => {
    expect(
      resolvePendingThreadCreation({
        threadKey,
        pending,
        previous: null,
        detail: { messages: [], latestTurn: { turnId: "turn-1" }, session: { status: "running" } },
      }),
    ).toBe(pending);
  });

  it("preserves rejected task recovery", () => {
    const failed: PendingThreadCreation = {
      message: creation,
      outcome: { kind: "failed", message: creation, reason: "Checkout failed" },
    };
    expect(
      resolvePendingThreadCreation({
        threadKey,
        pending: failed,
        previous: pending,
        detail: { messages: [], latestTurn: null, session: { status: "error" } },
      }),
    ).toBe(failed);
  });

  it("does not carry setup into another thread or invent it for existing threads", () => {
    expect(
      resolvePendingThreadCreation({
        threadKey: "another-thread",
        pending: null,
        previous: pending,
        detail: null,
      }),
    ).toBeNull();
    expect(
      resolvePendingThreadCreation({
        threadKey,
        pending: null,
        previous: null,
        detail: null,
      }),
    ).toBeNull();
  });
});

describe("selectThreadCreationDetail", () => {
  const threadKey = `${creation.environmentId}:${creation.threadId}`;
  const threadRef = { environmentId: creation.environmentId, threadId: creation.threadId };

  it("withholds the detail ref until the creation is delivered", () => {
    const queued = selectThreadCreationDetail({
      threadRef,
      threadKey,
      queuedMessagesByThreadKey: { [threadKey]: [creation] },
      outcomes: {},
    });
    expect(queued).toEqual({
      pendingCreation: { message: creation, outcome: null },
      detailRef: null,
    });

    const failed = selectThreadCreationDetail({
      threadRef,
      threadKey,
      queuedMessagesByThreadKey: {},
      outcomes: { [threadKey]: { kind: "failed", message: creation, reason: "Checkout failed" } },
    });
    expect(failed.pendingCreation?.outcome?.kind).toBe("failed");
    expect(failed.detailRef).toBeNull();

    const delivered = selectThreadCreationDetail({
      threadRef,
      threadKey,
      queuedMessagesByThreadKey: {},
      outcomes: { [threadKey]: { kind: "delivered", message: creation } },
    });
    expect(delivered.pendingCreation?.outcome?.kind).toBe("delivered");
    expect(delivered.detailRef).toBe(threadRef);
  });

  it("does not hold back existing threads with only follow-ups queued", () => {
    const { creation: _creation, ...followUp } = creation;
    expect(
      selectThreadCreationDetail({
        threadRef,
        threadKey,
        queuedMessagesByThreadKey: { [threadKey]: [followUp] },
        outcomes: {},
      }),
    ).toEqual({ pendingCreation: null, detailRef: threadRef });
  });

  it("maps host-assigned resolvedThreadId to detailRef and stores outcomes under both local and resolved keys", () => {
    const hostThreadId = ThreadId.make("host-thread-42");
    const hostThreadKey = `${creation.environmentId}:${hostThreadId}`;
    appAtomRegistry.set(pendingThreadCreationOutcomesAtom, {});
    try {
      recordPendingThreadCreationOutcome({
        kind: "delivered",
        message: creation,
        resolvedThreadId: hostThreadId,
      });

      const outcomes = appAtomRegistry.get(pendingThreadCreationOutcomesAtom);
      expect(outcomes[threadKey]).toEqual({
        kind: "delivered",
        message: creation,
        resolvedThreadId: hostThreadId,
      });
      expect(outcomes[hostThreadKey]).toEqual({
        kind: "delivered",
        message: { ...creation, threadId: hostThreadId },
        resolvedThreadId: hostThreadId,
      });

      const localSelection = selectThreadCreationDetail({
        threadRef,
        threadKey,
        queuedMessagesByThreadKey: {},
        outcomes,
      });
      expect(localSelection.detailRef).toEqual({
        environmentId: creation.environmentId,
        threadId: hostThreadId,
      });
      expect(
        resolvePendingThreadCreation({
          threadKey,
          pending: localSelection.pendingCreation,
          previous: null,
          detail: {
            messages: [{ id: creation.messageId }],
            latestTurn: { turnId: "turn-1" },
            session: { status: "running" },
          },
        }),
      ).toEqual(localSelection.pendingCreation);

      const hostSelection = selectThreadCreationDetail({
        threadRef: { environmentId: creation.environmentId, threadId: hostThreadId },
        threadKey: hostThreadKey,
        queuedMessagesByThreadKey: {},
        outcomes,
      });
      expect(hostSelection.detailRef).toEqual({
        environmentId: creation.environmentId,
        threadId: hostThreadId,
      });
      expect(hostSelection.pendingCreation?.message.threadId).toBe(hostThreadId);
    } finally {
      clearPendingThreadCreationOutcome(threadKey);
      clearPendingThreadCreationOutcome(hostThreadKey);
    }
  });
});

describe("withLaunchingThreads", () => {
  it("replaces both local and resolved launches with the host card when it arrives", () => {
    const hostThreadId = ThreadId.make("host-thread-42");
    const hostMessage = { ...creation, threadId: hostThreadId };
    const outcomes = {
      [`${creation.environmentId}:${creation.threadId}`]: {
        kind: "delivered" as const, message: creation, resolvedThreadId: hostThreadId,
      },
      [`${creation.environmentId}:${hostThreadId}`]: {
        kind: "delivered" as const, message: hostMessage, resolvedThreadId: hostThreadId,
      },
    };
    const hostCard = {
      ...pendingThreadCreationShell(hostMessage)!,
      title: "Host title",
    };
    const launches = [creation, ...Object.values(outcomes).map((outcome) => outcome.message)];
    const before = withLaunchingThreads({ threads: [], launches, outcomes });
    expect(before.some((thread) => thread.id === creation.threadId)).toBe(true);

    const after = withLaunchingThreads({ threads: [hostCard], launches, outcomes });
    expect(after).toEqual([hostCard]);
    expect(after[0]).toBe(hostCard);
    expect(isThreadWorking(after[0]!)).toBe(false);

    const otherEnvironment = { ...hostCard, environmentId: EnvironmentId.make("other") };
    const unrelated = withLaunchingThreads({ threads: [otherEnvironment], launches, outcomes });
    expect(unrelated.some((thread) => thread.id === creation.threadId)).toBe(true);
  });

  it("uses an acknowledged same-id host card's own status", () => {
    const hostCard = { ...pendingThreadCreationShell(creation)!, title: "Host title" };
    const outcomes = {
      [`${creation.environmentId}:${creation.threadId}`]: {
        kind: "delivered" as const, message: creation, resolvedThreadId: creation.threadId,
      },
    };
    expect(withLaunchingThreads({ threads: [hostCard], launches: [creation], outcomes })[0]).toBe(hostCard);
  });

  it("shows a local launch until the host shell arrives", () => {
    const launch = (threads: Parameters<typeof withLaunchingThreads>[0]["threads"]) =>
      withLaunchingThreads({ threads, launches: [creation] });
    // Before the shell arrives, the local row is working; afterwards use the host card.
    const created = { ...pendingThreadCreationShell(creation)!, title: "Server title" };
    expect(launch([])).toHaveLength(1);
    expect(isThreadWorking(launch([])[0]!)).toBe(true);
    expect(launch([created])).toEqual([created]);
    expect(launch([created])[0]).toBe(created);

    const started = {
      ...created,
      latestRun: {
        runId: RunId.make("run-1"),
        status: "completed" as const,
        requestedAt: null,
        startedAt: null,
        completedAt: null,
        assistantMessageId: null,
      },
    };
    expect(launch([started])[0]).toBe(started);
  });

  it("keeps an attachment-only task's unsent title while it launches", () => {
    const [launching] = withLaunchingThreads({
      threads: [],
      launches: [{ ...creation, text: "" }],
    });
    expect(launching!.title).toBe("1 attachment");
  });
});
