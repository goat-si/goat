// GOAT 2 seam (lane F, mesh-30, PRD perf.md #14): v1's foldLaunchedThreads (lifted, launchFold.ts @916b5ccc1b2) run over
// the threads that can take part in a launch fold only. A thread with no launcher and no thread launched under it keeps
// its own row and its own state in v1's fold, so those are filled in here; v1's fold runs over every visible thread that
// folds under a launcher plus every visible row on its launcher's subagent-owner chain (a superset of what v1's
// resolveRow can reach, so every fold edge is decided by v1's own code). With 10,000 threads and few launches the full
// fold took ~15 ms per sidebar update. Equivalence with v1's full fold: launchFoldFamilies.test.ts.
import { foldLaunchedThreads, foldsUnderLauncherRow, type LaunchFold, type LaunchFoldThread } from "@goat/client-runtime/state/launch-fold";
import { scopeThreadRef, scopedThreadKey } from "@goat/client-runtime/environment";
import { launchStateOfLift, ownLaunchLift, type LaunchChildState } from "@goat/shared/threadLaunchState";

type FoldInput<T extends LaunchFoldThread> = Parameters<typeof foldLaunchedThreads<T>>[0];

const defaultKeyOf = (thread: Pick<LaunchFoldThread, "environmentId" | "id">) => scopedThreadKey(scopeThreadRef(thread.environmentId, thread.id));
// v1 launchFold.ts subagentOwnerKeyOf.
const subagentOwnerKeyOf = (thread: Pick<LaunchFoldThread, "environmentId" | "lineage">): string | null =>
  thread.lineage.relationshipToParent === "subagent" && thread.lineage.parentThreadId !== null
    ? scopedThreadKey(scopeThreadRef(thread.environmentId, thread.lineage.parentThreadId))
    : null;

/** keyOf: the caller's (cached) scoped thread key; v1's scopedThreadKey by default. */
export function foldLaunchedThreadsByFamily<T extends LaunchFoldThread>(input: FoldInput<T>, keyOf: (thread: Pick<LaunchFoldThread, "environmentId" | "id">) => string = defaultKeyOf): LaunchFold<T> {
  const visibleKeys = new Set(input.visible.map(keyOf));
  const allByKey = new Map(input.all.map((thread) => [keyOf(thread), thread] as const));
  const family = new Set<string>();
  for (const thread of input.visible) {
    const launcher = thread.source.launchedBy;
    if (launcher === undefined || !foldsUnderLauncherRow(thread)) continue;
    family.add(keyOf(thread));
    // v1 launcherKeyOf, then the subagent-owner chain resolveRow walks (every visible row on it).
    let at: string | null = scopedThreadKey(scopeThreadRef(launcher.environmentId ?? thread.environmentId, launcher.threadId));
    const seen = new Set<string>();
    while (at !== null && !seen.has(at)) {
      seen.add(at);
      if (visibleKeys.has(at)) family.add(at);
      const owner = allByKey.get(at);
      at = owner === undefined ? null : subagentOwnerKeyOf(owner);
    }
  }
  const sub = foldLaunchedThreads({ ...input, visible: input.visible.filter((thread) => family.has(keyOf(thread))) });
  const stateByKey = new Map<string, LaunchChildState>();
  for (const thread of input.visible) {
    const key = keyOf(thread);
    const folded = sub.stateByKey.get(key);
    if (family.has(key) && folded !== undefined) {
      stateByKey.set(key, folded);
      continue;
    }
    // v1 decide() for a thread with nothing folded under it and no launcher row: its own lift (unseen only counts for
    // a thread that may fold, which this one does not).
    const own = ownLaunchLift(
      {
        hasPendingApprovals: thread.hasPendingApprovals,
        hasPendingUserInput: thread.hasPendingUserInput,
        runtimeStatus: thread.runtime?.status,
        pendingBackgroundTaskCount: thread.pendingBackgroundTasks.length,
      },
      input.delegatedAttentionByKey?.get(key),
      false,
    );
    stateByKey.set(key, launchStateOfLift(own));
  }
  return {
    roots: input.visible.filter((thread) => !sub.parentKeyByKey.has(keyOf(thread))),
    folded: input.visible.filter((thread) => sub.parentKeyByKey.has(keyOf(thread))),
    childrenByParentKey: sub.childrenByParentKey,
    parentKeyByKey: sub.parentKeyByKey,
    liftByKey: sub.liftByKey,
    stateByKey,
    unseenKeys: sub.unseenKeys,
  };
}
