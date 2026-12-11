import type { EnvironmentThreadShell } from "@goat2/client-runtime/state/models";
import type { EnvironmentId } from "@goat2/contracts";

/**
 * Home rows plus the cold-start cached rows of machines whose list has not read its shell yet
 * (still loading, or the read failed), so one machine's rows arriving never hides another's.
 * Only machines in `unreadMachineIds` (enabled and not read yet) borrow cached rows, and a cached
 * row the host archived or deleted never comes back. Returns `rows` itself when nothing is added.
 */
export function withCachedRowsForUnreadMachines(
  rows: ReadonlyArray<EnvironmentThreadShell>,
  cachedRows: ReadonlyArray<EnvironmentThreadShell>,
  unreadMachineIds: ReadonlySet<EnvironmentId>,
): ReadonlyArray<EnvironmentThreadShell> {
  if (cachedRows.length === 0 || unreadMachineIds.size === 0) return rows;
  const shown = new Set(rows.map((thread) => `${thread.environmentId}\u0000${thread.id}`));
  const added = cachedRows.filter(
    (thread) =>
      unreadMachineIds.has(thread.environmentId) &&
      thread.archivedAt === null &&
      thread.deletedAt === null &&
      !shown.has(`${thread.environmentId}\u0000${thread.id}`),
  );
  return added.length === 0 ? rows : [...rows, ...added];
}

