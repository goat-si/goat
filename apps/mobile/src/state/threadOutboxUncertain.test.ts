import {
  CommandId,
  EnvironmentId,
  MessageId,
  ProjectId,
  ThreadId,
} from "@goat/contracts";
import { AsyncResult, Atom } from "effect/reactivity";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";

const harness = vi.hoisted(() => ({
  queues: {} as Record<string, ReadonlyArray<Record<string, unknown>>>,
  detailMessages: [] as ReadonlyArray<{ readonly id: string }>,
  shells: [] as ReadonlyArray<{ readonly environmentId: string; readonly id: string }>,
  refreshCalls: [] as Array<unknown>,
  removedMessages: [] as Array<unknown>,
  retriedIds: [] as Array<string>,
}));

vi.mock("./atom-registry", async () => {
  const { AtomRegistry } = await import("effect/reactivity");
  const registry = AtomRegistry.make();
  const origRefresh = registry.refresh.bind(registry);
  return {
    appAtomRegistry: {
      ...registry,
      get: registry.get.bind(registry),
      set: registry.set.bind(registry),
      subscribe: registry.subscribe.bind(registry),
      refresh: (atom: unknown) => {
        harness.refreshCalls.push(atom);
        return origRefresh(atom as never);
      },
    },
  };
});
vi.mock("./thread-outbox", () => ({
  threadOutboxManager: {
    queuedMessagesByThreadKeyAtom: Atom.make<Record<string, ReadonlyArray<Record<string, unknown>>>>({}),
  },
}));
vi.mock("./thread-outbox-removal", () => ({
  removeThreadOutboxMessage: vi.fn(async (msg: unknown) => {
    harness.removedMessages.push(msg);
    return true;
  }),
}));
vi.mock("./threadOutboxRetryRequests", () => ({
  retryQueuedMessage: (messageId: string) => {
    harness.retriedIds.push(messageId);
  },
}));
vi.mock("./threads", () => {
  const detailAtom = Atom.make<{
    readonly projection: {
      readonly messages: ReadonlyArray<{
        readonly id: string;
        readonly role?: string;
        readonly text?: string;
        readonly attachments?: ReadonlyArray<{ readonly name?: string; readonly mimeType?: string }>;
        readonly createdAt?: string | { readonly epochMillis: number };
      }>;
    };
  }>({ projection: { messages: [] } });
  const shellsAtom = Atom.make<
    ReadonlyArray<{ readonly environmentId: string; readonly id: string }>
  >([]);
  const stateAtom = Atom.make<unknown>(null);
  return {
    environmentThreadDetails: { threadAtom: () => detailAtom },
    environmentThreadShells: { threadShellsAtom: shellsAtom },
    environmentThreads: { stateAtom: () => stateAtom },
  };
});

import { appAtomRegistry } from "./atom-registry";
import { threadOutboxManager } from "./thread-outbox";
import {
  environmentThreadDetails,
  environmentThreadShells,
  environmentThreads,
} from "./threads";
import {
  isResultUnknownOutboxError,
  resolveThreadOutboxFailureAction,
  shouldRetryThreadOutboxDelivery,
  type QueuedThreadMessage,
} from "./thread-outbox-model";
import {
  checkUncertainQueuedMessage,
  clearAllUncertainQueuedMessages,
  DEFAULT_CHECK_SETTLE_TIMEOUT_MS,
  discardUncertainQueuedMessage,
  markQueuedMessageDeliveryUncertain,
  resendUncertainQueuedMessage,
  uncertainQueuedMessageIdsAtom,
} from "./threadOutboxUncertain";

const ENV_ID = EnvironmentId.make("env-1");
const THREAD_ID = ThreadId.make("thread-1");
const MSG_ID = MessageId.make("msg-uncertain-1");
const CMD_ID = CommandId.make("cmd-1");

const sampleMessage: QueuedThreadMessage = {
  environmentId: ENV_ID,
  threadId: THREAD_ID,
  messageId: MSG_ID,
  commandId: CMD_ID,
  text: "Ship it",
  attachments: [],
  createdAt: "2026-12-01T00:00:00.000Z",
};

describe("Goat2ResultUnknownError outbox handling", () => {
  beforeEach(() => {
    clearAllUncertainQueuedMessages();
    harness.queues = { [`${ENV_ID}:${THREAD_ID}`]: [sampleMessage as unknown as Record<string, unknown>] };
    appAtomRegistry.set(
      threadOutboxManager.queuedMessagesByThreadKeyAtom as unknown as Atom.Writable<unknown>,
      harness.queues,
    );
    harness.detailMessages = [];
    harness.shells = [];
    harness.refreshCalls = [];
    harness.removedMessages = [];
    harness.retriedIds = [];
    appAtomRegistry.set(
      environmentThreadDetails.threadAtom({ environmentId: ENV_ID, threadId: THREAD_ID }) as unknown as Atom.Writable<unknown>,
      { projection: { messages: [] } },
    );
    appAtomRegistry.set(
      environmentThreadShells.threadShellsAtom as unknown as Atom.Writable<unknown>,
      [],
    );
    appAtomRegistry.set(
      environmentThreads.stateAtom(ENV_ID, THREAD_ID) as unknown as Atom.Writable<unknown>,
      null,
    );
  });

  afterEach(() => {
    vi.useRealTimers();
  });

  it("never auto-retries Goat2ResultUnknownError and resolves start-turn failure to uncertain", () => {
    const unknownError = { _tag: "Goat2ResultUnknownError", code: 1006, reason: "socket closed" };
    expect(isResultUnknownOutboxError(unknownError)).toBe(true);
    expect(shouldRetryThreadOutboxDelivery(unknownError)).toBe(false);
    expect(
      resolveThreadOutboxFailureAction({
        stage: "start-turn",
        error: unknownError,
        interrupted: false,
      }),
    ).toBe("uncertain");
  });

  it("Check refreshes thread state and clears the outbox entry when the host applied the message", async () => {
    markQueuedMessageDeliveryUncertain(MSG_ID);
    expect(appAtomRegistry.get(uncertainQueuedMessageIdsAtom)[MSG_ID]).toBe(true);

    // Host already has the message -> Check removes outbox entry without resending.
    appAtomRegistry.set(
      environmentThreadDetails.threadAtom({ environmentId: ENV_ID, threadId: THREAD_ID }) as unknown as Atom.Writable<unknown>,
      { projection: { messages: [{ id: MSG_ID }] } },
    );
    const result = await checkUncertainQueuedMessage(MSG_ID);
    expect(result).toBe("confirmed");
    expect(harness.removedMessages).toHaveLength(1);
    expect(harness.retriedIds).toEqual([]);
    expect(appAtomRegistry.get(uncertainQueuedMessageIdsAtom)[MSG_ID]).toBeUndefined();
  });

  it("Check refreshes thread state and keeps uncertain state when host has not applied it (never auto-resends)", async () => {
    markQueuedMessageDeliveryUncertain(MSG_ID);
    const result = await checkUncertainQueuedMessage(MSG_ID, { timeoutMs: 30 });
    expect(result).toBe("still-uncertain");
    expect(harness.refreshCalls.length).toBeGreaterThanOrEqual(1);
    expect(harness.removedMessages).toEqual([]);
    expect(harness.retriedIds).toEqual([]);
    expect(appAtomRegistry.get(uncertainQueuedMessageIdsAtom)[MSG_ID]).toBe(true);
  });

  it("confirms GOAT 2 host-assigned InputId messages by user role, text, attachments, and timestamp", async () => {
    markQueuedMessageDeliveryUncertain(MSG_ID);
    appAtomRegistry.set(
      environmentThreadDetails.threadAtom({ environmentId: ENV_ID, threadId: THREAD_ID }) as unknown as Atom.Writable<unknown>,
      {
        projection: {
          messages: [
            {
              id: "inp_host_assigned_99",
              role: "user",
              text: "Ship it",
              attachments: [],
              createdAt: { epochMillis: Date.parse("2026-12-01T00:00:02.000Z") },
            },
          ],
        },
      },
    );

    const result = await checkUncertainQueuedMessage(MSG_ID, { timeoutMs: 30 });
    expect(result).toBe("confirmed");
    expect(harness.removedMessages).toHaveLength(1);
    expect(harness.retriedIds).toEqual([]);
    expect(appAtomRegistry.get(uncertainQueuedMessageIdsAtom)[MSG_ID]).toBeUndefined();
  });

  it("does not falsely confirm an older identical user message from an earlier turn", async () => {
    markQueuedMessageDeliveryUncertain(MSG_ID);
    appAtomRegistry.set(
      environmentThreadDetails.threadAtom({ environmentId: ENV_ID, threadId: THREAD_ID }) as unknown as Atom.Writable<unknown>,
      {
        projection: {
          messages: [
            {
              id: "inp_older_turn_1",
              role: "user",
              text: "Ship it",
              attachments: [],
              createdAt: "2026-11-30T23:50:00.000Z",
            },
          ],
        },
      },
    );

    const result = await checkUncertainQueuedMessage(MSG_ID, { timeoutMs: 30 });
    expect(result).toBe("still-uncertain");
    expect(harness.removedMessages).toEqual([]);
    expect(appAtomRegistry.get(uncertainQueuedMessageIdsAtom)[MSG_ID]).toBe(true);
  });

  it("waits past 400ms for a slow relay refresh and confirms when host message arrives", async () => {
    vi.useFakeTimers();
    expect(DEFAULT_CHECK_SETTLE_TIMEOUT_MS).toBeGreaterThan(400);
    markQueuedMessageDeliveryUncertain(MSG_ID);

    const pending = checkUncertainQueuedMessage(MSG_ID);

    // 1.2s is past the old 400ms timeout but well inside the relay settle window.
    await vi.advanceTimersByTimeAsync(1_200);
    expect(harness.removedMessages).toEqual([]);

    appAtomRegistry.set(
      environmentThreadDetails.threadAtom({ environmentId: ENV_ID, threadId: THREAD_ID }) as unknown as Atom.Writable<unknown>,
      {
        projection: {
          messages: [
            {
              id: "inp_delayed_relay_2",
              role: "user",
              text: "Ship it",
              attachments: [],
              createdAt: "2026-12-01T00:00:01.000Z",
            },
          ],
        },
      },
    );

    await expect(pending).resolves.toBe("confirmed");
    expect(harness.removedMessages).toHaveLength(1);
    expect(appAtomRegistry.get(uncertainQueuedMessageIdsAtom)[MSG_ID]).toBeUndefined();
  });

  it("subscribes to threadShellsAtom for queued thread creations and confirms when the shell appears", async () => {
    vi.useFakeTimers();
    const creationMessage: QueuedThreadMessage = {
      ...sampleMessage,
      creation: {
        projectId: ProjectId.make("proj-1"),
        workspaceMode: "local",
        branch: null,
        worktreePath: null,
      },
    };
    harness.queues = {
      [`${ENV_ID}:${THREAD_ID}`]: [creationMessage as unknown as Record<string, unknown>],
    };
    appAtomRegistry.set(
      threadOutboxManager.queuedMessagesByThreadKeyAtom as unknown as Atom.Writable<unknown>,
      harness.queues,
    );
    markQueuedMessageDeliveryUncertain(MSG_ID);

    const pending = checkUncertainQueuedMessage(MSG_ID);

    await vi.advanceTimersByTimeAsync(750);
    appAtomRegistry.set(
      environmentThreadShells.threadShellsAtom as unknown as Atom.Writable<unknown>,
      [{ environmentId: ENV_ID, id: THREAD_ID }],
    );

    await expect(pending).resolves.toBe("confirmed");
    expect(harness.removedMessages).toHaveLength(1);
    expect(appAtomRegistry.get(uncertainQueuedMessageIdsAtom)[MSG_ID]).toBeUndefined();
  });

  it("resolves still-uncertain immediately once an in-flight AsyncResult refresh settles without the message", async () => {
    vi.useFakeTimers();
    markQueuedMessageDeliveryUncertain(MSG_ID);
    const stateAtom = environmentThreads.stateAtom(
      ENV_ID,
      THREAD_ID,
    ) as unknown as Atom.Writable<unknown>;

    const pending = checkUncertainQueuedMessage(MSG_ID);
    appAtomRegistry.set(stateAtom, AsyncResult.initial(true));
    appAtomRegistry.set(stateAtom, AsyncResult.success({ projection: { messages: [] } }));

    await expect(pending).resolves.toBe("still-uncertain");
    expect(harness.removedMessages).toEqual([]);
  });

  it("Resend clears uncertain state and explicitly requests retry", () => {
    markQueuedMessageDeliveryUncertain(MSG_ID);
    resendUncertainQueuedMessage(MSG_ID);
    expect(appAtomRegistry.get(uncertainQueuedMessageIdsAtom)[MSG_ID]).toBeUndefined();
    expect(harness.retriedIds).toEqual([MSG_ID]);
  });

  it("Discard clears uncertain state and removes the outbox entry", async () => {
    markQueuedMessageDeliveryUncertain(MSG_ID);
    const removed = await discardUncertainQueuedMessage(MSG_ID);
    expect(removed).toBe(true);
    expect(appAtomRegistry.get(uncertainQueuedMessageIdsAtom)[MSG_ID]).toBeUndefined();
    expect(harness.removedMessages).toHaveLength(1);
    expect(harness.retriedIds).toEqual([]);
  });
});
