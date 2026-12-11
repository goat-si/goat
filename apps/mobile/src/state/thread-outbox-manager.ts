import { EnvironmentId, MessageId, ThreadId } from "@goat2/contracts";
import * as Schema from "effect/Schema";
import { Atom, type AtomRegistry } from "effect/reactivity";

import {
  flattenQueuedThreadMessages,
  groupQueuedThreadMessages,
  type QueuedThreadMessage,
} from "./thread-outbox-model";
import type { ThreadOutboxStorage } from "./thread-outbox-storage";

export class ThreadOutboxManagerError extends Schema.TaggedError<ThreadOutboxManagerError>()(
  "ThreadOutboxManagerError",
  {
    operation: Schema.Literals([
      "load",
      "enqueue",
      "update",
      "remove",
      "clear-environment-load",
      "clear-environment-remove",
    ]),
    environmentId: Schema.NullOr(EnvironmentId),
    threadId: Schema.NullOr(ThreadId),
    messageId: Schema.NullOr(MessageId),
    cause: Schema.Defect(),
  },
) {
  override get message(): string {
    return `Thread outbox operation ${this.operation} failed for environment ${this.environmentId ?? "unknown"}, thread ${this.threadId ?? "unknown"}, message ${this.messageId ?? "unknown"}.`;
  }
}

export interface ThreadOutboxManagerOptions {
  readonly registry: AtomRegistry.AtomRegistry;
  readonly storage: ThreadOutboxStorage;
  readonly warn?: (message: string, error: unknown) => void;
}

/** Reads that fail leave nothing unsaved, so only failed writes stop an update restart. */
function blocksFlush(cause: unknown): boolean {
  return !(
    cause instanceof ThreadOutboxManagerError &&
    (cause.operation === "load" || cause.operation === "clear-environment-load")
  );
}

export function createThreadOutboxManager(options: ThreadOutboxManagerOptions) {
  const queuedMessagesByThreadKeyAtom = Atom.make<
    Record<string, ReadonlyArray<QueuedThreadMessage>>
  >({}).pipe(Atom.keepAlive, Atom.withLabel("mobile:thread-outbox:queued-messages"));
  const warn =
    options.warn ??
    ((message: string, error: unknown) => {
      console.warn(message, error);
    });
  let loadPromise: Promise<boolean> | null = null;
  let mutationQueue: Promise<void> = Promise.resolve();
  const pendingMutations = new Set<Promise<unknown>>();
  // Each running flush collects write failures, including ones that settle between its snapshots.
  const flushFailures = new Set<unknown[]>();
  const revisions = new Map<MessageId, number>();
  const bumpRevision = (messageId: MessageId): void => {
    revisions.set(messageId, (revisions.get(messageId) ?? 0) + 1);
  };

  const serialize = <A>(mutation: () => Promise<A>, readOnly = false): Promise<A> => {
    const result = mutationQueue.then(mutation, mutation);
    const tracked = readOnly ? result.catch(() => undefined) : result;
    pendingMutations.add(tracked);
    void tracked.then(
      () => pendingMutations.delete(tracked),
      (cause: unknown) => {
        pendingMutations.delete(tracked);
        if (blocksFlush(cause)) for (const failures of flushFailures) failures.push(cause);
      },
    );
    mutationQueue = result.then(
      () => undefined,
      () => undefined,
    );
    return result;
  };

  const currentMessages = (): ReadonlyArray<QueuedThreadMessage> =>
    flattenQueuedThreadMessages(options.registry.get(queuedMessagesByThreadKeyAtom));

  const setMessages = (messages: ReadonlyArray<QueuedThreadMessage>): void => {
    options.registry.set(queuedMessagesByThreadKeyAtom, groupQueuedThreadMessages(messages));
  };

  // Partial loads expose readable messages; return true only on complete loads to protect unreadable records' files.
  const load = (): Promise<boolean> => {
    if (loadPromise !== null) {
      return loadPromise;
    }
    loadPromise = serialize(async () => {
      const result = await options.storage.load();
      const current = currentMessages();
      const currentIds = new Set(current.map((message) => message.messageId));
      const recovered = result.messages.filter(
        (message) => !currentIds.has(message.messageId) && !revisions.has(message.messageId),
      );
      if (recovered.length > 0) setMessages([...recovered, ...current]);
      if (result.errors.length > 0) {
        throw new AggregateError(result.errors, "Some queued messages could not be read.");
      }
      return true;
    }, true).catch((cause) => {
      loadPromise = null;
      warn(
        "[thread-outbox] failed to load persisted messages",
        new ThreadOutboxManagerError({
          operation: "load",
          environmentId: null,
          threadId: null,
          messageId: null,
          cause,
        }),
      );
      return false;
    });
    return loadPromise;
  };

  const enqueue = (message: QueuedThreadMessage): Promise<void> => {
    bumpRevision(message.messageId);
    setMessages([
      ...currentMessages().filter((candidate) => candidate.messageId !== message.messageId),
      message,
    ]);
    return serialize(async () => {
      try {
        await options.storage.write(message);
      } catch (cause) {
        // Rollback by reference: a retry with the same id may already own a newer optimistic entry.
        setMessages(currentMessages().filter((candidate) => candidate !== message));
        // Remove compensating persisted copies after rollback unless a same-id entry survives, or restart resurrects rejected messages.
        if (!currentMessages().some((candidate) => candidate.messageId === message.messageId)) {
          try {
            await options.storage.remove(message);
          } catch {}
        }
        throw new ThreadOutboxManagerError({
          operation: "enqueue",
          environmentId: message.environmentId,
          threadId: message.threadId,
          messageId: message.messageId,
          cause,
        });
      }
    });
  };

  // Confirm durability before dispatch so a failed write cannot follow successful delivery.
  const confirmQueued = (message: QueuedThreadMessage): Promise<boolean> =>
    serialize(async () => currentMessages().some((candidate) => candidate === message));

  // Enqueue may publish during writes; persist the winning revision before settling to avoid stale crash recovery.
  const update = (message: QueuedThreadMessage, expectedRevision?: number): Promise<boolean> =>
    serialize(async () => {
      const staleOrMissing = (): boolean =>
        !currentMessages().some((candidate) => candidate.messageId === message.messageId) ||
        (expectedRevision !== undefined &&
          (revisions.get(message.messageId) ?? 0) !== expectedRevision);
      if (staleOrMissing()) {
        return false;
      }
      try {
        await options.storage.write(message);
      } catch (cause) {
        throw new ThreadOutboxManagerError({
          operation: "update",
          environmentId: message.environmentId,
          threadId: message.threadId,
          messageId: message.messageId,
          cause,
        });
      }
      if (staleOrMissing()) {
        const winner = currentMessages().find(
          (candidate) => candidate.messageId === message.messageId,
        );
        if (winner !== undefined) {
          try {
            await options.storage.write(winner);
          } catch {}
        }
        return false;
      }
      bumpRevision(message.messageId);
      setMessages([
        ...currentMessages().filter((candidate) => candidate.messageId !== message.messageId),
        message,
      ]);
      return true;
    });

  /**
   * Applies `change` to the message as it stands when this mutation's turn comes, so concurrent
   * changes compose instead of failing on each other's revision. `null` leaves it unchanged.
   */
  const modify = (
    messageId: MessageId,
    change: (message: QueuedThreadMessage) => QueuedThreadMessage | null,
  ): Promise<boolean> =>
    serialize(async () => {
      const current = currentMessages().find((candidate) => candidate.messageId === messageId);
      const next = current === undefined ? null : change(current);
      if (current === undefined || next === null) return false;
      const revision = revisions.get(messageId) ?? 0;
      try {
        await options.storage.write(next);
      } catch (cause) {
        throw new ThreadOutboxManagerError({
          operation: "update",
          environmentId: next.environmentId,
          threadId: next.threadId,
          messageId,
          cause,
        });
      }
      // An enqueue publishes without waiting its turn; when one replaced the message during the
      // write, it wins and stays durable.
      if ((revisions.get(messageId) ?? 0) !== revision || !currentMessages().includes(current)) {
        const winner = currentMessages().find((candidate) => candidate.messageId === messageId);
        if (winner !== undefined) {
          try {
            await options.storage.write(winner);
          } catch (cause) {
            throw new ThreadOutboxManagerError({
              operation: "update",
              environmentId: winner.environmentId,
              threadId: winner.threadId,
              messageId,
              cause,
            });
          }
        }
        return false;
      }
      bumpRevision(messageId);
      setMessages(currentMessages().map((candidate) => (candidate === current ? next : candidate)));
      return true;
    });

  /** Atomically moves queued messages for a temporary local threadId onto a host-assigned threadId. */
  const rekeyThread = (input: {
    readonly environmentId: EnvironmentId;
    readonly fromThreadId: ThreadId;
    readonly toThreadId: ThreadId;
    readonly excludeMessageId?: MessageId;
  }): Promise<number> => {
    if (input.fromThreadId === input.toThreadId) return Promise.resolve(0);
    return serialize(async () => {
      const targets = currentMessages().filter(
        (candidate) =>
          candidate.environmentId === input.environmentId &&
          candidate.threadId === input.fromThreadId &&
          candidate.messageId !== input.excludeMessageId,
      );
      if (targets.length === 0) return 0;
      const replacements = new Map<QueuedThreadMessage, QueuedThreadMessage>();
      for (const candidate of targets) {
        const updated: QueuedThreadMessage = { ...candidate, threadId: input.toThreadId };
        const revision = revisions.get(candidate.messageId) ?? 0;
        try {
          await options.storage.write(updated);
        } catch (cause) {
          warn(
            "[thread-outbox] failed to rekey queued message",
            new ThreadOutboxManagerError({
              operation: "update",
              environmentId: updated.environmentId,
              threadId: updated.threadId,
              messageId: updated.messageId,
              cause,
            }),
          );
          continue;
        }
        if (
          (revisions.get(candidate.messageId) ?? 0) !== revision ||
          !currentMessages().includes(candidate)
        ) {
          const winner = currentMessages().find(
            (existing) => existing.messageId === candidate.messageId,
          );
          if (winner !== undefined) {
            try {
              await options.storage.write(winner);
            } catch {}
          }
          continue;
        }
        bumpRevision(candidate.messageId);
        replacements.set(candidate, updated);
      }
      if (replacements.size > 0) {
        setMessages(currentMessages().map((candidate) => replacements.get(candidate) ?? candidate));
      }
      return replacements.size;
    });
  };

  // Check live ownership too; editor locks can change without message revision updates.
  const remove = (
    message: QueuedThreadMessage,
    expectedRevision?: number,
    canRemove?: () => boolean,
  ): Promise<QueuedThreadMessage | null> =>
    serialize(async () => {
      const removalCanceled = (): boolean =>
        (expectedRevision !== undefined &&
          (revisions.get(message.messageId) ?? 0) !== expectedRevision) ||
        canRemove?.() === false;
      if (removalCanceled()) {
        return null;
      }
      const removed =
        currentMessages().find((candidate) => candidate.messageId === message.messageId) ?? message;
      try {
        await options.storage.remove(message);
      } catch (cause) {
        throw new ThreadOutboxManagerError({
          operation: "remove",
          environmentId: message.environmentId,
          threadId: message.threadId,
          messageId: message.messageId,
          cause,
        });
      }
      if (removalCanceled()) {
        // Enqueue or editor locks can win during removal; persist the live winner before the next queued mutation.
        const winner = currentMessages().find(
          (candidate) => candidate.messageId === message.messageId,
        );
        if (winner !== undefined) {
          try {
            await options.storage.write(winner);
          } catch (cause) {
            throw new ThreadOutboxManagerError({
              operation: "remove",
              environmentId: message.environmentId,
              threadId: message.threadId,
              messageId: message.messageId,
              cause,
            });
          }
        }
        return null;
      }
      setMessages(
        currentMessages().filter((candidate) => candidate.messageId !== message.messageId),
      );
      // Tombstone revisions: restarting a same-id retry at one would match stale pre-removal writers (ABA).
      bumpRevision(message.messageId);
      return removed;
    });

  const clearEnvironment = (
    environmentId: EnvironmentId,
  ): Promise<ReadonlyArray<QueuedThreadMessage>> => {
    // Capture revisions now but read messages after prior mutations; later changes must escape this clear request.
    const revisionsAtRequest = new Map(revisions);
    return serialize(async () => {
      const persisted = await options.storage
        .load()
        .then((result) => {
          if (result.errors.length > 0) {
            throw new AggregateError(result.errors, "Some queued messages could not be read.");
          }
          return result.messages;
        })
        .catch((cause) => {
          throw new ThreadOutboxManagerError({
            operation: "clear-environment-load",
            environmentId,
            threadId: null,
            messageId: null,
            cause,
          });
        });
      const allMessages = flattenQueuedThreadMessages(
        groupQueuedThreadMessages([...persisted, ...currentMessages()]),
      );
      const candidates = allMessages.filter(
        (message) =>
          message.environmentId === environmentId &&
          (revisions.get(message.messageId) ?? 0) ===
            (revisionsAtRequest.get(message.messageId) ?? 0),
      );
      const candidateRevisions = new Map(
        candidates.map(
          (message) => [message.messageId, revisions.get(message.messageId) ?? 0] as const,
        ),
      );
      const removedFromStorage = new Set<MessageId>();

      await Promise.all(
        candidates.map(async (message) => {
          try {
            await options.storage.remove(message);
            removedFromStorage.add(message.messageId);
          } catch (cause) {
            warn(
              "[thread-outbox] failed to clear persisted message",
              new ThreadOutboxManagerError({
                operation: "clear-environment-remove",
                environmentId: message.environmentId,
                threadId: message.threadId,
                messageId: message.messageId,
                cause,
              }),
            );
          }
        }),
      );

      await Promise.all(
        candidates.map(async (message) => {
          if (
            !removedFromStorage.has(message.messageId) ||
            (revisions.get(message.messageId) ?? 0) === candidateRevisions.get(message.messageId)
          ) {
            return;
          }
          const retained = currentMessages().find(
            (candidate) => candidate.messageId === message.messageId,
          );
          if (retained === undefined) {
            return;
          }
          try {
            await options.storage.write(retained);
          } catch (cause) {
            warn(
              "[thread-outbox] failed to restore message retained during environment clear",
              new ThreadOutboxManagerError({
                operation: "clear-environment-remove",
                environmentId: retained.environmentId,
                threadId: retained.threadId,
                messageId: retained.messageId,
                cause,
              }),
            );
          }
        }),
      );

      const removed = candidates.filter(
        (message) =>
          removedFromStorage.has(message.messageId) &&
          (revisions.get(message.messageId) ?? 0) === candidateRevisions.get(message.messageId),
      );
      const removedMessageIds = new Set(removed.map((message) => message.messageId));
      const reconciledMessages = flattenQueuedThreadMessages(
        groupQueuedThreadMessages([...allMessages, ...currentMessages()]),
      ).filter((message) => !removedMessageIds.has(message.messageId));
      for (const message of removed) {
        bumpRevision(message.messageId);
      }
      setMessages(reconciledMessages);
      // Report the actual removed messages so caller-owned attachment cleanup includes records loaded here.
      return removed;
    });
  };

  return {
    queuedMessagesByThreadKeyAtom,
    serialize,
    flush: async (flushWrites: () => Promise<void> = async () => {}) => {
      const failures: unknown[] = [];
      flushFailures.add(failures);
      try {
        let drained = false;
        while (!drained) {
          const queue = mutationQueue;
          await Promise.allSettled(pendingMutations);
          try {
            await flushWrites();
          } catch (cause) {
            failures.push(cause);
          }
          drained = queue === mutationQueue && pendingMutations.size === 0;
        }
      } finally {
        flushFailures.delete(failures);
      }
      if (failures.length > 0) throw failures[0];
    },
    load,
    enqueue,
    confirmQueued,
    revisionOf: (messageId: MessageId): number => revisions.get(messageId) ?? 0,
    update,
    modify,
    rekeyThread,
    remove,
    clearEnvironment,
  };
}
