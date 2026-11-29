import * as Context from "effect/Context";
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";
import type * as SqlClient from "effect/sql/SqlClient";

export interface ThreadArchiveGateSlot {
  readonly install: (restore: (threadId: string) => Effect.Effect<void>) => void;
  readonly changed: (threadId: string) => void;
  readonly read: <A, E, R>(
    threadId: string,
    effect: Effect.Effect<A, E, R>,
  ) => Effect.Effect<A, E, R>;
}

/**
 * Set by work that only records archive state on a thread. Its command reads the thread, and
 * restoring the history there would undo the archive it is recording.
 */
export class SkipThreadArchiveRestore extends Context.Reference<boolean>(
  "goat/orchestration-v2/SkipThreadArchiveRestore",
  { defaultValue: () => false },
) {}

export const makeThreadArchiveGateSlot = (): ThreadArchiveGateSlot => {
  let current: (threadId: string) => Effect.Effect<void> = () => Effect.void;
  const reads = new Map<string, { users: number; version: number }>();
  // These wrappers run on every projection read; restores own their own spans.
  const readWithGate = Effect.fnUntraced(function* <A, E, R>(
    threadId: string,
    effect: Effect.Effect<A, E, R>,
  ): Effect.fn.Return<A, E, R> {
    if (yield* SkipThreadArchiveRestore) return yield* effect;
    return yield* Effect.acquireUseRelease(
      Effect.sync(() => {
        const entry = reads.get(threadId) ?? { users: 0, version: 0 };
        entry.users++;
        reads.set(threadId, entry);
        return entry;
      }),
      (entry) => {
        const read: () => Effect.Effect<A, E, R> = Effect.fnUntraced(function* () {
          yield* current(threadId);
          const version = entry.version;
          const value = yield* effect;
          return version === entry.version ? value : yield* read();
        });
        return read();
      },
      (entry) =>
        Effect.sync(() => {
          if (--entry.users === 0) reads.delete(threadId);
        }),
    );
  });
  return {
    install: (restore) => {
      current = restore;
    },
    changed: (threadId) => {
      const entry = reads.get(threadId);
      if (entry !== undefined) entry.version++;
    },
    read: readWithGate,
  };
};

const inert: ThreadArchiveGateSlot = {
  install: () => undefined,
  changed: () => undefined,
  read: (_threadId, effect) => effect,
};

/**
 * Where reads of a thread's turn items wait for its archived history to come back. The server
 * provides a slot that the archive service fills when it starts; anywhere else, such as tests
 * and the doctor CLI, every thread reads as whole.
 */
export class ThreadArchiveGate extends Context.Reference<ThreadArchiveGateSlot>(
  "goat/orchestration-v2/ThreadArchiveGate",
  { defaultValue: () => inert },
) {}

/** Thread-scoped reads that return turn items, or number new ones, and so need them present. */
const GATED_READS = [
  "getThreadHistoryPage",
  "getTimelinePage",
  "getNextTurnItemOrdinal",
  "getThreadRecords",
  "getThread",
  "getTurnStartContext",
  "getTurnStartHistory",
  "getThreadProjection",
  "getThreadSnapshot",
  "getThreadSnapshotWindow",
  "getThreadAttachmentIds",
  "getTurnItem",
  "searchThread",
] as const;

type ThreadId = string;
const threadOf = (argument: unknown): ThreadId | undefined =>
  typeof argument === "string"
    ? argument
    : typeof argument === "object" &&
        argument !== null &&
        "threadId" in argument &&
        typeof argument.threadId === "string"
      ? argument.threadId
      : undefined;

// A writer transaction must not acquire the archive's thread lock.
export const forTransactions = (
  slot: ThreadArchiveGateSlot,
  sql: SqlClient.SqlClient,
): ThreadArchiveGateSlot => ({
  ...slot,
  read: (threadId, effect) =>
    Effect.flatMap(Effect.serviceOption(sql.transactionService), (transaction) =>
      Option.isSome(transaction) ? effect : slot.read(threadId, effect),
    ),
});

/** Runs each gated read only after the thread it names has been restored. */
export function gateThreadReads<S extends Record<(typeof GATED_READS)[number], unknown>>(
  slot: ThreadArchiveGateSlot,
  store: S,
): S {
  const gated: Record<string, unknown> = { ...store };
  for (const name of GATED_READS) {
    // Erased only inside the wrapper: each read keeps its own error and result types through `S`.
    const read = store[name] as (...args: ReadonlyArray<unknown>) => Effect.Effect<unknown>;
    gated[name] = (...args: ReadonlyArray<unknown>) => {
      const threadId = threadOf(args[0]);
      return threadId === undefined
        ? read(...args)
        : slot.read(
            threadId,
            Effect.suspend(() => read(...args)),
          );
    };
  }
  return gated as S;
}
