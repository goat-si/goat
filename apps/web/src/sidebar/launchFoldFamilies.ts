// GOAT 2 seam (lane F, mesh-30, PRD perf.md #14): v1's foldLaunchedThreads (lifted, launchFold.ts @916b5ccc1b2) run over
// the threads that can take part in a launch fold only. A thread with no launcher and no thread launched under it keeps
// its own row and its own state in v1's fold, so those are filled in here; v1's fold runs over every visible thread that
// folds under a launcher plus every visible row on its launcher's subagent-owner chain (a superset of what v1's
// resolveRow can reach, so every fold edge is decided by v1's own code). With 10,000 threads and few launches the full
// fold took ~15 ms per sidebar update. Equivalence with v1's full fold: launchFoldFamilies.test.ts.
import {
  foldLaunchedThreads,
  launchFoldParentKey,
  LAUNCH_GROUP_CHILD_LIMIT,
  type LaunchFold,
  type LaunchFoldThread,
} from "@goat2/client/runtime/state/launchFold";
import { scopeThreadRef, scopedThreadKey } from "@goat2/client/scoped-refs";
import { launchStateOfLift, ownLaunchLift, type LaunchChildState } from "./launchLift.ts";

type FoldInput<T extends LaunchFoldThread> = Parameters<typeof foldLaunchedThreads<T>>[0];

const defaultKeyOf = (thread: Pick<LaunchFoldThread, "environmentId" | "id">) => scopedThreadKey(scopeThreadRef(thread.environmentId, thread.id));
// v1 launchFold.ts subagentOwnerKeyOf.
const subagentOwnerKeyOf = (thread: Pick<LaunchFoldThread, "environmentId" | "lineage">): string | null =>
  thread.lineage.relationshipToParent === "subagent" && thread.lineage.parentThreadId !== null
    ? scopedThreadKey(scopeThreadRef(thread.environmentId, thread.lineage.parentThreadId))
    : null;

/** v1 decide() for a thread with nothing folded under it and no launcher row: its own lift (unseen only counts for a
 * thread that may fold, which this one does not). Also the incremental sidebar pass's state for a changed plain row. */
export function ownLaunchState(
  thread: Pick<LaunchFoldThread, "hasPendingApprovals" | "hasPendingUserInput" | "runtime" | "pendingBackgroundTasks">,
  delegatedAttention: Parameters<typeof ownLaunchLift>[1],
): ReturnType<typeof launchStateOfLift> {
  return launchStateOfLift(ownLaunchLift(
    {
      hasPendingApprovals: thread.hasPendingApprovals,
      hasPendingUserInput: thread.hasPendingUserInput,
      runtimeStatus: thread.runtime?.status,
      pendingBackgroundTaskCount: thread.pendingBackgroundTasks.length,
    },
    delegatedAttention,
    false,
  ));
}

/** keyOf: the caller's (cached) scoped thread key; v1's scopedThreadKey by default. */
export function foldLaunchedThreadsByFamily<T extends LaunchFoldThread>(input: FoldInput<T>, keyOf: (thread: Pick<LaunchFoldThread, "environmentId" | "id">) => string = defaultKeyOf): LaunchFold<T> {
  const visibleKeys = new Set(input.visible.map(keyOf));
  const allByKey = new Map(input.all.map((thread) => [keyOf(thread), thread] as const));
  const family = new Set<string>();
  for (const thread of input.visible) {
    if (input.heldUnseen?.(thread) === true) family.add(keyOf(thread));
    let at = launchFoldParentKey(thread);
    if (at === null) continue;
    family.add(keyOf(thread));
    // A manual edge targets only a visible row. Natural launches can name a hidden subagent.
    if (thread.organizedParentThreadId !== undefined) {
      if (visibleKeys.has(at)) family.add(at);
      continue;
    }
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
    stateByKey.set(key, ownLaunchState(thread, input.delegatedAttentionByKey?.get(key)));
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

/** True when a launched child thread needs user attention (pending approval, input, or lifted attention state). */
export function launchChildNeedsAttention<T extends LaunchFoldThread>(
  thread: T,
  stateByKey?: ReadonlyMap<string, LaunchChildState>,
  keyOf: (thread: Pick<LaunchFoldThread, "environmentId" | "id">) => string = defaultKeyOf,
): boolean {
  return (
    thread.hasPendingApprovals ||
    thread.hasPendingUserInput ||
    stateByKey?.get(keyOf(thread)) === "attention"
  );
}

export interface ShownLaunchChildrenOptions<T extends LaunchFoldThread> {
  readonly expanded: boolean;
  readonly showAll?: boolean;
  readonly routeKeys?: ReadonlySet<string>;
  /** Precomputed base slice from useLaunchGroups.shownChildren(parentKey), preserving showAll and route reveal. */
  readonly baseShown?: readonly T[];
  readonly stateByKey?: ReadonlyMap<string, LaunchChildState>;
  readonly keyOf?: (thread: Pick<LaunchFoldThread, "environmentId" | "id">) => string;
  readonly limit?: number;
  /** For an already ranked page, all attention rows form the leading prefix. */
  readonly attentionPrefix?: number;
}

/**
 * Children rendered inside a launch group: preserves the collapsible fold and 5-item cap for normal
 * children while exempting every child needing user attention (`needs_you`). Preserves order with zero duplicates.
 */
export function shownLaunchChildrenWithAttention<T extends LaunchFoldThread>(
  children: readonly T[],
  options: ShownLaunchChildrenOptions<T>,
): readonly T[] {
  if (!options.expanded) return [];
  if (options.showAll) return children;
  if (options.attentionPrefix !== undefined && !options.baseShown && !options.routeKeys) {
    const count = Math.max(options.limit ?? LAUNCH_GROUP_CHILD_LIMIT, options.attentionPrefix);
    return count >= children.length ? children : children.slice(0, count);
  }
  const keyOf = options.keyOf ?? defaultKeyOf;
  if (options.baseShown !== undefined) {
    if (options.baseShown.length >= children.length) return children;
    const baseKeys = new Set(options.baseShown.map(keyOf));
    const shown: T[] = [];
    for (const child of children) {
      if (baseKeys.has(keyOf(child)) || launchChildNeedsAttention(child, options.stateByKey, keyOf)) {
        shown.push(child);
      }
    }
    return shown;
  }
  const limit = options.limit ?? LAUNCH_GROUP_CHILD_LIMIT;
  const routeKeys = options.routeKeys;
  const routeIndex =
    routeKeys === undefined || routeKeys.size === 0
      ? -1
      : children.findIndex((child) => routeKeys.has(keyOf(child)));
  const baseLimit = Math.max(limit, routeIndex + 1);
  const shown: T[] = [];
  for (let index = 0; index < children.length; index++) {
    const child = children[index];
    if (child === undefined) continue;
    if (index < baseLimit || launchChildNeedsAttention(child, options.stateByKey, keyOf)) {
      shown.push(child);
    }
  }
  return shown;
}
