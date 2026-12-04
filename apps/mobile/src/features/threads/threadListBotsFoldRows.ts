import type { EnvironmentThreadShell } from "@goat/client-runtime/state/shell";

/**
 * The threads the Threads list's `Bots · N running` row folds: a bot's coding work, by the kind
 * the host recorded on the thread (`botWorkKind`), while it has an active run. Titles and
 * providers never decide it, an absent or unknown kind is not coding, and a run's `status` is
 * not a run. Child threads a bot started (`thread.start`, a subagent link) count like launches.
 * Newest run first.
 */
export function runningBotCodingThreads(
  threads: ReadonlyArray<EnvironmentThreadShell>,
): ReadonlyArray<EnvironmentThreadShell> {
  const running = threads.filter(
    (thread) =>
      thread.archivedAt === null &&
      thread.source.botWorkKind === "coding" &&
      thread.source.activeRunId != null,
  );
  // `.sort()` on the fresh filtered array: Hermes has no ES2023 `toSorted`.
  return running.sort((left, right) => {
    const byStart = startedAt(right).localeCompare(startedAt(left));
    return byStart !== 0 ? byStart : rowKey(left).localeCompare(rowKey(right));
  });
}

const startedAt = (thread: EnvironmentThreadShell) =>
  thread.runtime?.activityStartedAt ?? thread.updatedAt;

export const rowKey = (thread: EnvironmentThreadShell) => `${thread.environmentId}:${thread.id}`;

/** The fold's row label, which also names the machine a remote thread runs on. */
export function botsFoldRowLabel(thread: EnvironmentThreadShell): {
  readonly title: string;
  readonly machine: string | undefined;
} {
  return {
    title: thread.title.trim() || "Untitled thread",
    machine: thread.source.remoteMachine?.name?.trim() || undefined,
  };
}

/**
 * Keeps the previous list while every row still reads the same (key, title, machine), so a
 * streaming run that rewrites its shell many times a second does not redraw the fold.
 */
export function sameBotsFoldRows(
  previous: ReadonlyArray<EnvironmentThreadShell>,
  next: ReadonlyArray<EnvironmentThreadShell>,
): boolean {
  return (
    previous.length === next.length &&
    previous.every((thread, index) => {
      const other = next[index];
      if (other === undefined) return false;
      if (thread === other) return true;
      const left = botsFoldRowLabel(thread);
      const right = botsFoldRowLabel(other);
      return (
        rowKey(thread) === rowKey(other) &&
        left.title === right.title &&
        left.machine === right.machine
      );
    })
  );
}
