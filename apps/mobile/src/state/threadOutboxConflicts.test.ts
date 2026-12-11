import { CommandId, EnvironmentId, MessageId, ThreadId } from "@goat2/contracts";
import { beforeEach, describe, expect, it, vi } from "vite-plus/test";

const mocks = vi.hoisted(() => ({
  stored: new Map<string, import("./thread-outbox-model").QueuedThreadMessage>(),
  removeThreadOutboxMessage: vi.fn(),
  retryQueuedMessage: vi.fn(),
  uuidv4: vi.fn(),
}));

vi.mock("@effect/atom-react", () => ({
  useAtomValue: () => ({}),
}));
vi.mock("../lib/uuid", () => ({
  uuidv4: () => mocks.uuidv4(),
}));
vi.mock("./thread-outbox", () => ({
  threadOutboxManager: { queuedMessagesByThreadKeyAtom: {} },
  modifyThreadOutboxMessage: async (
    messageId: MessageId,
    updater: (
      current: import("./thread-outbox-model").QueuedThreadMessage,
    ) => import("./thread-outbox-model").QueuedThreadMessage,
  ) => {
    const existing = mocks.stored.get(messageId);
    if (!existing) return false;
    mocks.stored.set(messageId, updater(existing));
    return true;
  },
}));
vi.mock("./thread-outbox-removal", () => ({
  removeThreadOutboxMessage: (...args: unknown[]) => mocks.removeThreadOutboxMessage(...args),
}));
vi.mock("./threadOutboxRetryRequests", () => ({
  retryQueuedMessage: (...args: unknown[]) => mocks.retryQueuedMessage(...args),
}));

import {
  extractThreadOutboxConflictCode,
  isQueuedMessageInConflict,
  markQueuedMessageConflict,
  type QueuedThreadMessage,
} from "./thread-outbox-model";
import { resolveOutboxMessageConflict } from "./threadOutboxConflicts";

function makeConflictedMessage(code?: string): QueuedThreadMessage {
  return markQueuedMessageConflict(
    {
      environmentId: EnvironmentId.make("env-1"),
      threadId: ThreadId.make("thr-1"),
      messageId: MessageId.make("msg-1"),
      commandId: CommandId.make("cmd-original-1"),
      text: "Check deploy logs",
      attachments: [],
      createdAt: "2026-12-01T12:00:00.000Z",
    },
    {
      reason: "Delivery state is uncertain.",
      detectedAt: "2026-12-01T12:00:05.000Z",
      ...(code !== undefined ? { code } : {}),
    },
  );
}

describe("resolveOutboxMessageConflict", () => {
  beforeEach(() => {
    mocks.stored.clear();
    mocks.removeThreadOutboxMessage.mockReset();
    mocks.retryQueuedMessage.mockReset();
    mocks.uuidv4.mockReset();
    mocks.uuidv4.mockReturnValue("cmd-fresh-2");
  });

  it("preserves the original commandId when retrying an unknown_outcome conflict", async () => {
    const message = makeConflictedMessage("unknown_outcome");
    mocks.stored.set(message.messageId, message);

    const updated = await resolveOutboxMessageConflict(message, "retry");
    expect(updated).toBe(true);

    const next = mocks.stored.get(message.messageId)!;
    expect(isQueuedMessageInConflict(next)).toBe(false);
    expect(next.outboxState).toBe("queued");
    expect(next.commandId).toBe("cmd-original-1");
    expect(mocks.uuidv4).not.toHaveBeenCalled();
    expect(mocks.retryQueuedMessage).toHaveBeenCalledWith(message.messageId);
  });

  it("allocates a fresh commandId when retrying an idempotency_conflict", async () => {
    const message = makeConflictedMessage("idempotency_conflict");
    mocks.stored.set(message.messageId, message);

    const updated = await resolveOutboxMessageConflict(message, "retry");
    expect(updated).toBe(true);

    const next = mocks.stored.get(message.messageId)!;
    expect(isQueuedMessageInConflict(next)).toBe(false);
    expect(next.outboxState).toBe("queued");
    expect(next.commandId).toBe("cmd-fresh-2");
    expect(mocks.uuidv4).toHaveBeenCalledTimes(1);
    expect(mocks.retryQueuedMessage).toHaveBeenCalledWith(message.messageId);
  });

  it("allocates a fresh commandId for definite refusal conflict codes (conflict, stale_revision, sequence_conflict)", async () => {
    for (const code of ["conflict", "stale_revision", "sequence_conflict"]) {
      mocks.stored.clear();
      mocks.uuidv4.mockClear();
      mocks.retryQueuedMessage.mockClear();

      const message = makeConflictedMessage(code);
      mocks.stored.set(message.messageId, message);

      const updated = await resolveOutboxMessageConflict(message, "retry");
      expect(updated).toBe(true);

      const next = mocks.stored.get(message.messageId)!;
      expect(isQueuedMessageInConflict(next)).toBe(false);
      expect(next.outboxState).toBe("queued");
      expect(next.commandId).toBe("cmd-fresh-2");
      expect(mocks.uuidv4).toHaveBeenCalledTimes(1);
      expect(mocks.retryQueuedMessage).toHaveBeenCalledWith(message.messageId);
    }
  });

  it("extracts normalized conflict codes from wire and orchestration errors", () => {
    expect(
      extractThreadOutboxConflictCode({ _tag: "Goat2ResultUnknownError", code: 1006, reason: "dropped" }),
    ).toBe("unknown_outcome");
    expect(
      extractThreadOutboxConflictCode({
        _tag: "OrchestrationV2DispatchCommandError",
        detail: "idempotency_conflict",
      }),
    ).toBe("idempotency_conflict");
    expect(
      extractThreadOutboxConflictCode({
        cause: { _tag: "Goat2ResultUnknownError", code: 1006, reason: "closed" },
      }),
    ).toBe("unknown_outcome");
  });
});
