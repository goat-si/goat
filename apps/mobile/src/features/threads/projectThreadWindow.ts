import { isActiveThreadWork } from "@goat2/client-runtime/state/thread-inbox";
import type { EnvironmentThreadShell } from "@goat2/client-runtime/state/shell";
import { sortSettledThreads } from "@goat2/client-runtime/state/thread-sort";
import { scopedProjectKey, scopedThreadKey } from "../../lib/scopedEntities";

// Home is one flat list. Choose its ordinary roots after Priority, pins, launch folds
// and working rows have taken their places. Selection can reveal one extra root.
export function projectThreadWindow(input: {
  readonly unread: readonly EnvironmentThreadShell[];
  readonly active: readonly EnvironmentThreadShell[];
  readonly settled: readonly EnvironmentThreadShell[];
  readonly expanded: boolean;
  readonly limit: number;
  readonly selected: (thread: EnvironmentThreadShell) => boolean;
  readonly queued: ReadonlySet<string> | undefined;
  readonly families: ReadonlyMap<string, unknown> | undefined;
}) {
  const loaded = new Map<string, number>();
  const ordinary = (thread: EnvironmentThreadShell) => {
    const key = scopedThreadKey(thread.environmentId, thread.id);
    const { source } = thread;
    if (
      thread.settledOverride === "active" || thread.pinnedAt != null ||
      isActiveThreadWork(thread) || input.queued?.has(key) ||
      input.families?.has(key) || source.launchedBy || source.forkedFrom ||
      source.botSession || source.botWorkKind || source.botId || source.providerWait
    ) return false;
    const project = scopedProjectKey(thread.environmentId, thread.projectId);
    loaded.set(project, (loaded.get(project) ?? 0) + 1);
    return true;
  };
  const idle = [...input.unread, ...input.active].filter(ordinary);
  const settled = input.settled.filter(ordinary);
  const candidates = input.expanded ? [...idle, ...settled] : idle;
  const hidden = new Set(
    sortSettledThreads(candidates).slice(input.limit).filter(thread => !input.selected(thread)),
  );
  const active = input.active.filter(thread => !hidden.has(thread));
  return {
    active,
    settled: input.settled.filter(thread => !hidden.has(thread)),
    hidden,
    hiddenIdle: idle.filter(thread => hidden.has(thread)).length,
    loaded,
    idleCount: idle.length,
  };
}
