import {
  foldLaunchedThreads,
  foldsUnderLauncherRow,
  LAUNCH_GROUP_CHILD_LIMIT,
  liftedPriorityRank,
  launchGroupSummaryText,
  summarizeLaunchGroup,
  type LaunchChildState,
  type LaunchFold,
  type LaunchLift,
} from "@goat2/client-runtime/state/launch-fold";
import type { EnvironmentThreadShell } from "@goat2/client-runtime/state/shell";
import {
  hasUnseenCompletion as threadHasUnseenCompletion,
  resolveThreadPriorityRank,
  type ThreadPriorityRank,
} from "@goat2/client-runtime/state/thread-list-priority";
import { effectiveSnoozed, threadWokeAt } from "@goat2/client-runtime/state/thread-settled";
import type { EnvironmentId } from "@goat2/contracts";
import { isSideChatThread } from "@goat2/contracts";

import type { RustLauncherCardSummary } from "../../persistence/rustShellStore";
import { threadMachineKey } from "../../lib/fleetMachineKey";
import { heldPriorityKeys } from "./threadListV2PriorityHolds";

export { LAUNCH_GROUP_CHILD_LIMIT, threadHasUnseenCompletion, type LaunchLift };

/** A subagent's identity, enough to find the row that owns a thread it launched. */
export type LaunchSubagentRow = Pick<EnvironmentThreadShell, "environmentId" | "id" | "lineage">;

/** How the list places a thread: capabilities per environment and queued sends. */
export interface ThreadListV2Lifecycle {
  readonly now: string;
  readonly settlementEnvironmentIds?: ReadonlySet<EnvironmentId> | undefined;
  readonly snoozeEnvironmentIds?: ReadonlySet<EnvironmentId> | undefined;
  readonly queuedThreadKeys?: ReadonlySet<string> | undefined;
}

const keyOf = (thread: Pick<EnvironmentThreadShell, "environmentId" | "id">) =>
  `${thread.environmentId}:${thread.id}`;

/**
 * Subagent rows from every thread shell. Streaming turns rewrite shells many times a second; the
 * previous array comes back until a subagent's identity or owner changes, so lists keep theirs.
 */
export function projectLaunchSubagentRows(
  previous: readonly LaunchSubagentRow[],
  shells: readonly EnvironmentThreadShell[],
): readonly LaunchSubagentRow[] {
  const next: LaunchSubagentRow[] = [];
  for (const shell of shells) {
    if (shell.lineage.relationshipToParent === "subagent") {
      next.push({ environmentId: shell.environmentId, id: shell.id, lineage: shell.lineage });
    }
  }
  const same =
    next.length === previous.length &&
    next.every((row, index) => {
      const before = previous[index];
      return (
        before !== undefined &&
        before.environmentId === row.environmentId &&
        before.id === row.id &&
        before.lineage.parentThreadId === row.lineage.parentThreadId &&
        before.lineage.rootThreadId === row.lineage.rootThreadId
      );
    });
  return same ? previous : next;
}

export function resolveThreadListV2WokeAt(
  thread: EnvironmentThreadShell,
  options: { readonly now: string },
): string | null {
  // Older servers cannot persist an acknowledgement.
  if (thread.lastVisitedAt === undefined || thread.settledOverride === "settled") return null;
  const wokeAt = threadWokeAt(thread, options);
  const wokeAtMs = Date.parse(wokeAt ?? "");
  const lastVisitedAtMs = Date.parse(thread.lastVisitedAt ?? "");
  return !Number.isNaN(wokeAtMs) && (Number.isNaN(lastVisitedAtMs) || lastVisitedAtMs < wokeAtMs)
    ? wokeAt
    : null;
}

export function threadListV2Snoozed(
  thread: EnvironmentThreadShell,
  lifecycle: ThreadListV2Lifecycle,
): boolean {
  return (
    (lifecycle.snoozeEnvironmentIds?.has(thread.environmentId) ?? true) &&
    effectiveSnoozed(thread, { now: lifecycle.now })
  );
}

/** Settled as the list shows it: a queued send keeps a settled thread active. */
export function threadListV2Settled(
  thread: EnvironmentThreadShell,
  lifecycle: ThreadListV2Lifecycle,
): boolean {
  return (
    (lifecycle.settlementEnvironmentIds?.has(thread.environmentId) ?? true) &&
    thread.settledOverride === "settled" &&
    lifecycle.queuedThreadKeys?.has(keyOf(thread)) !== true
  );
}

/**
 * Folds threads an agent launched under their launcher's row, with the web sidebar's rules. A
 * finished thread is unread when its own row would show it unread; settled ones count, as in
 * the web's Priority.
 */
/** A row's Priority rank, as the web sidebar ranks it: requests, running work, then unread. */
export function threadListV2PriorityRank(
  thread: EnvironmentThreadShell,
  lift: LaunchLift | undefined,
  lifecycle: ThreadListV2Lifecycle,
): ThreadPriorityRank | null {
  if (threadListV2Snoozed(thread, lifecycle)) return null;
  const rank = resolveThreadPriorityRank({
    thread,
    wokeAt: resolveThreadListV2WokeAt(thread, { now: lifecycle.now }),
    hasChildAttention: false,
  });
  return liftedPriorityRank(rank, lift);
}

export function foldThreadListV2(input: {
  readonly listed: readonly EnvironmentThreadShell[];
  /** Threads that may launch work without a row of their own; subagents, for the home list. */
  readonly owners: readonly LaunchSubagentRow[];
  readonly lifecycle: ThreadListV2Lifecycle;
}): LaunchFold<EnvironmentThreadShell> {
  const { lifecycle } = input;
  const delegated = new Map<string, "approval" | "input">();
  for (const thread of input.listed) {
    if (thread.pendingSubagentRequest === "approval") delegated.set(keyOf(thread), "approval");
    else if (thread.pendingSubagentRequest === "user_input") delegated.set(keyOf(thread), "input");
  }
  return foldLaunchedThreads({
    visible: input.listed,
    all: input.owners,
    now: lifecycle.now,
    delegatedAttentionByKey: delegated,
    unseen: (thread) =>
      !threadListV2Snoozed(thread, lifecycle) &&
      (threadHasUnseenCompletion(thread) ||
        resolveThreadListV2WokeAt(thread, { now: lifecycle.now }) !== null),
    settled: (thread) => threadListV2Settled(thread, lifecycle),
    snoozed: (thread) => threadListV2Snoozed(thread, lifecycle),
  });
}

/** Computes Priority lift from a Rust SQLite `RustLauncherCardSummary`, including propagated subtree lift flags. */
export function resolveLauncherRollupLift(input: {
  readonly thread: EnvironmentThreadShell;
  readonly rollup: RustLauncherCardSummary | undefined;
  readonly unfolded?:
    | { readonly total: number; readonly running: number; readonly attention: number }
    | undefined;
  readonly lifecycle: ThreadListV2Lifecycle;
}): LaunchLift | null {
  const { thread, rollup, unfolded, lifecycle } = input;
  if (rollup === undefined || threadListV2Snoozed(thread, lifecycle)) return null;
  if (rollup.needsYouCards - (unfolded?.attention ?? 0) > 0 || rollup.liftedAttention === true) {
    return "approval";
  }
  if (rollup.liftRunningCards - (unfolded?.running ?? 0) > 0 || rollup.liftedWorking === true) {
    return "working";
  }
  if (
    (rollup.unreadCards > 0 || rollup.liftedUnseen === true) &&
    !threadListV2Settled(thread, lifecycle)
  ) {
    return "unseen";
  }
  return null;
}

/** Rows the ordered sections leave out: folded threads, and Priority rows placed by urgency. */
export function launchReorderExcludedKeys(
  fold: Pick<LaunchFold<EnvironmentThreadShell>, "folded" | "roots" | "liftByKey" | "stateByKey">,
  lifecycle: ThreadListV2Lifecycle,
  launcherRollup?: ReadonlyMap<string, RustLauncherCardSummary> | null,
): ReadonlySet<string> {
  const keys = new Set(fold.folded.map(keyOf));
  let unfoldedByLauncher: Map<
    string,
    { readonly total: number; readonly running: number; readonly attention: number }
  > | null = null;
  if (launcherRollup != null && launcherRollup.size > 0) {
    unfoldedByLauncher = new Map();
    for (const root of fold.roots) {
      const launcher = root.source.launchedBy;
      if (launcher === undefined || !foldsUnderLauncherRow(root)) continue;
      const lk = `${launcher.environmentId ?? root.environmentId}:${launcher.threadId}`;
      const state = fold.stateByKey.get(keyOf(root)) ?? "finished";
      const prev = unfoldedByLauncher.get(lk) ?? { total: 0, running: 0, attention: 0 };
      unfoldedByLauncher.set(lk, {
        total: prev.total + 1,
        running: prev.running + (state === "working" ? 1 : 0),
        attention: prev.attention + (state === "attention" ? 1 : 0),
      });
    }
  }
  for (const root of fold.roots) {
    const rk = keyOf(root);
    const foldLift = fold.liftByKey.get(rk);
    const rollupLift =
      launcherRollup != null
        ? resolveLauncherRollupLift({
            thread: root,
            rollup: launcherRollup.get(rk),
            unfolded: unfoldedByLauncher?.get(rk),
            lifecycle,
          })
        : null;
    if (
      threadListV2PriorityRank(root, foldLift, lifecycle) !== null ||
      (rollupLift !== null && threadListV2PriorityRank(root, rollupLift, lifecycle) !== null)
    ) {
      keys.add(rk);
    }
  }
  return keys;
}

let lastExcludedInput: readonly unknown[] = [];
let lastExcludedKeys: ReadonlySet<string> = new Set();

/**
 * The excluded keys for the whole list, without its project scope or search, so every reorder
 * path (menus, arrangement, pending order) agrees. Reused while its inputs are unchanged.
 */
export function threadListV2ReorderExcludedKeys(
  input: ThreadListV2Lifecycle & {
    readonly threads: readonly EnvironmentThreadShell[];
    /** Subagent rows when `threads` leaves them out. */
    readonly owners?: readonly LaunchSubagentRow[] | undefined;
    readonly hiddenBotThreadKeys?: ReadonlySet<string> | undefined;
    /** The list asking, which leaves its own Priority rows out itself. */
    readonly listId?: string | undefined;
    /** O(launchers) SQLite rollup so collapsed quiet launchers lifted to Priority stay excluded from manual reorder. */
    readonly launcherRollup?: ReadonlyMap<string, RustLauncherCardSummary> | null | undefined;
  },
): ReadonlySet<string> {
  const held = heldPriorityKeys(input.listId);
  const args = [
    input.threads,
    input.owners,
    input.hiddenBotThreadKeys,
    input.now,
    input.settlementEnvironmentIds,
    input.snoozeEnvironmentIds,
    input.queuedThreadKeys,
    input.launcherRollup,
    held,
  ];
  if (
    args.length === lastExcludedInput.length &&
    args.every((arg, i) => arg === lastExcludedInput[i])
  )
    return lastExcludedKeys;
  const listed = input.threads.filter(
    (thread) =>
      thread.archivedAt === null &&
      thread.lineage.relationshipToParent !== "subagent" &&
      !isSideChatThread(thread) &&
      input.hiddenBotThreadKeys?.has(keyOf(thread)) !== true,
  );
  lastExcludedInput = args;
  lastExcludedKeys = new Set([
    ...launchReorderExcludedKeys(
      foldThreadListV2({ listed, owners: input.owners ?? input.threads, lifecycle: input }),
      input,
      input.launcherRollup,
    ),
    ...held,
  ]);
  return lastExcludedKeys;
}

/** A row's status with a request waiting in work folded under it; its own requests come first. */
export function liftedThreadListV2Status<S extends string>(
  status: S,
  lift: LaunchLift | null | undefined,
): S | "approval" | "input" {
  if (status === "approval" || status === "input") return status;
  if (lift === "approval" || lift === "input") return lift;
  return status;
}

export interface ThreadListV2LaunchGroupEntry {
  readonly kind: "launch-group";
  readonly parentKey: string;
  readonly depth: number;
  readonly label: string;
  /** The first children's states, for the group's dots. */
  readonly states: readonly LaunchChildState[];
  readonly expanded: boolean;
  /** Launched threads this client holds for the group (the host may hold back more). */
  readonly loaded?: number;
}

export interface ThreadListV2LaunchMoreEntry {
  readonly kind: "launch-more";
  readonly parentKey: string;
  readonly depth: number;
  readonly hidden: number;
}

const MAX_DOTS = 8;

/** Expansion for the list's launch groups: stored per device, plus this session's overrides. */
export interface ThreadListV2LaunchGroupState {
  readonly expanded: Readonly<Record<string, boolean>>;
  /** Launched threads each opened group lists; absent means THREAD_LIST_V2_LAUNCH_PAGE. A group never lists all at once. */
  readonly limits?: ReadonlyMap<string, number>;
  /** Groups on the selected thread's path the person collapsed while it stays selected. */
  readonly routeCollapsed: ReadonlySet<string>;
}

/** Launched threads an opened group lists first, and how many more each "more" row adds. */
export const THREAD_LIST_V2_LAUNCH_PAGE = 25;

export interface LaunchTreeContext<Item> {
  readonly fold: LaunchFold<EnvironmentThreadShell>;
  readonly isExpanded: (parentKey: string) => boolean;
  readonly limit: (parentKey: string) => number;
  /** Quiet launched threads the host counted but has not sent yet (launch_pages/1 or /2). */
  readonly unsent?: (parentKey: string) => number;
  /** Total launched count reported by host launch_pages when available, to prevent double-counting with SQLite. */
  readonly hostTotal?: (parentKey: string) => number | undefined;
  /** Whether the host pager reporting `hostTotal` supports cross-machine launch rollups (`launch_pages/2`). */
  readonly hostCrossMachine?: (parentKey: string) => boolean | undefined;
  /** O(launchers) SQLite rollup summary for this launcher (all local + cross-machine children in SQLite). */
  readonly rollup?: (parentKey: string) => RustLauncherCardSummary | undefined;
  /** Counts of this launcher's children that unfolded into top-level roots (e.g. snoozed/settled launcher). */
  readonly unfoldedSummary?: (
    parentKey: string,
  ) => { readonly total: number; readonly running: number; readonly attention: number } | undefined;
  /** The selected thread and its launchers; their row stays listed past the limit. */
  readonly routeKeys: ReadonlySet<string>;
  readonly childItem: (thread: EnvironmentThreadShell, depth: number, parent: Item) => Item;
}

/** A launch line placed after the row at `afterIndex` in the layout's rows. */
export interface ThreadListV2LaunchMarker {
  readonly afterIndex: number;
  readonly entry: ThreadListV2LaunchGroupEntry | ThreadListV2LaunchMoreEntry;
}

/**
 * Computes exact launcher child totals combining loaded JS children, SQLite O(launchers) rollup,
 * and host `launch_pages` without double-counting (handles both `launch_pages/2` cross-machine
 * totals and older `launch_pages/1` local-only totals cleanly).
 */
export function resolveLauncherChildCounts(input: {
  readonly loadedCount: number;
  readonly sqliteTotal: number;
  readonly unsent: number;
  readonly hostTotal?: number | undefined;
  readonly hostCrossMachine?: boolean | undefined;
  readonly unfoldedCount?: number | undefined;
  readonly sameMachineLoadedCount?: number | undefined;
}): { readonly localTotal: number; readonly hostUnsent: number; readonly totalCount: number } {
  const localTotal = Math.max(input.loadedCount, input.sqliteTotal);
  const unsent = Math.max(0, input.unsent);
  const unfoldedCount = Math.max(0, input.unfoldedCount ?? 0);
  let hostUnsent: number;
  if (input.hostTotal === undefined) {
    hostUnsent = unsent;
  } else {
    const effectiveHostTotal = Math.max(0, input.hostTotal - unfoldedCount);
    if (input.hostCrossMachine === true) {
      hostUnsent = Math.max(0, Math.min(unsent, effectiveHostTotal - localTotal));
    } else {
      const sameMachineCached = Math.min(
        localTotal,
        Math.max(0, input.sameMachineLoadedCount ?? 0, effectiveHostTotal - unsent),
      );
      hostUnsent = Math.max(0, Math.min(unsent, effectiveHostTotal - sameMachineCached));
    }
  }
  return { localTotal, hostUnsent, totalCount: localTotal + hostUnsent };
}

/** Appends a row, then its launch group and the children it lists, depth first. */
export function appendWithLaunchChildren<
  Item extends { readonly thread: EnvironmentThreadShell; readonly depth?: number | undefined },
>(
  items: Item[],
  markers: ThreadListV2LaunchMarker[],
  item: Item,
  context: LaunchTreeContext<Item>,
): void {
  items.push(item);
  const mark = (entry: ThreadListV2LaunchMarker["entry"]) =>
    markers.push({ afterIndex: items.length - 1, entry });
  const parentKey = keyOf(item.thread);
  const children = context.fold.childrenByParentKey.get(parentKey) ?? [];
  const unsent = context.unsent?.(parentKey) ?? 0;
  const hostTotal = context.hostTotal?.(parentKey);
  const hostCrossMachine = context.hostCrossMachine?.(parentKey);
  const rollup = context.rollup?.(parentKey);
  const unfolded = context.unfoldedSummary?.(parentKey);
  const sqliteTotal = Math.max(0, (rollup?.totalCards ?? 0) - (unfolded?.total ?? 0));
  const launcherMachine = threadMachineKey(item.thread);
  let sameMachineLoadedCount = 0;
  for (const child of children) {
    if (threadMachineKey(child) === launcherMachine) sameMachineLoadedCount += 1;
  }
  const { totalCount } = resolveLauncherChildCounts({
    loadedCount: children.length,
    sqliteTotal,
    unsent,
    hostTotal,
    hostCrossMachine,
    unfoldedCount: unfolded?.total ?? 0,
    sameMachineLoadedCount,
  });
  if (totalCount <= 0) return;
  const expanded = context.isExpanded(parentKey);
  const loaded = summarizeLaunchGroup(
    children.map((child) => context.fold.stateByKey.get(keyOf(child)) ?? "finished"),
  );
  const attention = Math.min(
    totalCount,
    Math.max(
      loaded.attention,
      Math.max(0, (rollup?.needsYouCards ?? 0) - (unfolded?.attention ?? 0)),
    ),
  );
  const running = Math.min(
    Math.max(0, totalCount - attention),
    Math.max(
      loaded.running,
      Math.max(0, (rollup?.runningCards ?? 0) - (unfolded?.running ?? 0)),
    ),
  );
  const maxDots = Math.min(MAX_DOTS, totalCount);
  const states: LaunchChildState[] = loaded.states.slice(0, maxDots);
  if (rollup !== undefined && states.length < maxDots && sqliteTotal > states.length) {
    const extraAttention = Math.max(0, attention - loaded.attention);
    const extraRunning = Math.max(0, running - loaded.running);
    const extraFinished = Math.max(0, sqliteTotal - states.length - extraAttention - extraRunning);
    for (let i = 0; i < extraAttention && states.length < maxDots; i += 1) states.push("attention");
    for (let i = 0; i < extraRunning && states.length < maxDots; i += 1) states.push("working");
    for (let i = 0; i < extraFinished && states.length < maxDots; i += 1) states.push("finished");
  }
  // The host holds back only finished threads, so they add to the count and nothing else.
  const summary = {
    count: totalCount,
    running,
    attention,
    states: states.slice(0, maxDots),
  };
  mark({
    kind: "launch-group",
    parentKey,
    depth: item.depth ?? 0,
    label: launchGroupSummaryText(summary),
    states: summary.states,
    expanded,
    loaded: children.length,
  });
  const routeIndex = children.findIndex((child) => context.routeKeys.has(keyOf(child)));
  const limit = context.limit(parentKey);
  const shown = expanded ? children.slice(0, limit) : [];
  const routeChild = children[routeIndex];
  if (expanded && routeIndex >= limit && routeChild !== undefined) shown.push(routeChild);
  for (const child of shown) {
    appendWithLaunchChildren(
      items,
      markers,
      context.childItem(child, (item.depth ?? 0) + 1, item),
      context,
    );
  }
  const hidden = expanded ? Math.max(0, totalCount - shown.length) : 0;
  if (hidden > 0) mark({ kind: "launch-more", parentKey, depth: item.depth ?? 0, hidden });
}
