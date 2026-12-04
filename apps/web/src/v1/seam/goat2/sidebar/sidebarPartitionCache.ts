// GOAT 2 seam: memoized shell derivation, launch-group ordering, and incremental sort-signature caching
// for ThreadSidebarList. Keeps 300+ card / 40+ child sidebars from re-folding or re-sorting on unrelated
// UI state changes (activeThreadId, fold/group toggles) or streaming updates that do not change sort keys.
import type { EnvironmentThreadShell } from "@goat/client-runtime/state/models";
import { isSideChatThread } from "@goat/contracts";
import type { SidebarThreadSortOrder } from "@goat/contracts/settings";
import { liftedPriorityRank } from "@goat/client-runtime/state/launch-fold";
import {
  holdThreadPriorityRank,
  resolveThreadListSection,
  type ThreadPriorityRank,
} from "@goat/client-runtime/state/thread-list-priority";
import { sortPinnedThreadsByOrderKey, threadLastPromptAt } from "@goat/client-runtime/state/thread-sort";
import { cardSnoozed } from "../../../../host/cardSnooze.ts";
import {
  buildSidebarSubagentIndex,
  sortPriorityThreadsForSidebar,
  sortThreadsForSidebar,
  type SidebarSection,
} from "../../../components/Sidebar.logic.ts";
import { isInSidebarProjectScope } from "../../../components/sidebar/projectScope.ts";
import {
  cardShell,
  remoteEnvironmentHuesOf,
  type Goat2SidebarCard,
} from "./cardShell.ts";
import {
  resolveLaunchDotState,
  sortLaunchGroupChildren,
  type LaunchDotState,
} from "./Goat2SidebarLaunchGroup.tsx";
import { foldLaunchedThreadsByFamily } from "./launchFoldFamilies.ts";
import { sortSettledSidebarThreads } from "./sidebarProjects.ts";

export interface SidebarShellsData {
  readonly cardList: readonly Goat2SidebarCard[];
  readonly shells: readonly EnvironmentThreadShell[];
  readonly subagentShells: readonly EnvironmentThreadShell[];
  readonly cardByKey: ReadonlyMap<string, Goat2SidebarCard>;
  readonly shellByKey: ReadonlyMap<string, EnvironmentThreadShell>;
  readonly allShells: readonly EnvironmentThreadShell[];
  readonly remoteHues: ReturnType<typeof remoteEnvironmentHuesOf>;
}

const shellsDataCache = new WeakMap<object, SidebarShellsData>();

/** WeakMap-cached card -> v1 shell projection keyed by the cards map object reference. */
export function deriveSidebarShells(
  cards: Readonly<Record<string, Goat2SidebarCard>>,
  keyOf: (thread: Pick<EnvironmentThreadShell, "environmentId" | "id">) => string,
): SidebarShellsData {
  const hit = shellsDataCache.get(cards);
  if (hit !== undefined) return hit;
  const cardList = Object.values(cards);
  const shells: EnvironmentThreadShell[] = [];
  const subagentShells: EnvironmentThreadShell[] = [];
  const cardByKey = new Map<string, Goat2SidebarCard>();
  const shellByKey = new Map<string, EnvironmentThreadShell>();
  for (const card of cardList) {
    const shell = cardShell(card, cards);
    // Side chats live in their main thread's side chat tab, never as rows (v1 Sidebar.logic.ts:926, P3-T wp5b).
    if (!shell || isSideChatThread(shell)) continue;
    if (card.parent) {
      subagentShells.push(shell);
      continue;
    }
    const k = keyOf(shell);
    shells.push(shell);
    cardByKey.set(k, card);
    shellByKey.set(k, shell);
  }
  const allShells = subagentShells.length === 0 ? shells : [...shells, ...subagentShells];
  const remoteHues = remoteEnvironmentHuesOf(cardList);
  const data: SidebarShellsData = {
    cardList,
    shells,
    subagentShells,
    cardByKey,
    shellByKey,
    allShells,
    remoteHues,
  };
  shellsDataCache.set(cards, data);
  return data;
}

export interface SidebarPartitionResult {
  readonly inputsKey: {
    readonly shellsData: SidebarShellsData;
    readonly projectScopeKey: string | null;
    readonly sidebarThreadSortOrder: SidebarThreadSortOrder;
    readonly releaseVersion: number;
  };
  readonly signature: string;
  readonly now: string;
  readonly nowMs: number;
  readonly nextWakeMs: number;
  readonly visible: readonly EnvironmentThreadShell[];
  readonly attentionByOwnerKey: ReturnType<typeof buildSidebarSubagentIndex>["attentionByOwnerKey"];
  readonly fold: ReturnType<typeof foldLaunchedThreadsByFamily<EnvironmentThreadShell>>;
  readonly dotStateByKey: ReadonlyMap<string, LaunchDotState>;
  readonly rankOf: ReadonlyMap<string, ThreadPriorityRank>;
  readonly sectionByKey: ReadonlyMap<string, SidebarSection>;
  readonly priorityRows: readonly EnvironmentThreadShell[];
  readonly sortedPins: readonly EnvironmentThreadShell[];
  readonly snoozedRows: readonly EnvironmentThreadShell[];
  readonly activeRows: readonly EnvironmentThreadShell[];
  readonly threads: readonly EnvironmentThreadShell[];
  readonly urgentKeys: ReadonlySet<string>;
}

const wakeMs = (thread: Pick<EnvironmentThreadShell, "snoozedUntil">) => {
  const at = thread.snoozedUntil == null ? Number.NaN : Date.parse(thread.snoozedUntil);
  return Number.isFinite(at) ? at : Number.POSITIVE_INFINITY;
};

/** Replaces updated shell objects in-place without re-sorting; preserves the array reference when every element is unchanged. */
function replaceShellsInPlace(
  rows: readonly EnvironmentThreadShell[],
  shellByKey: ReadonlyMap<string, EnvironmentThreadShell>,
  keyOf: (thread: Pick<EnvironmentThreadShell, "environmentId" | "id">) => string,
): readonly EnvironmentThreadShell[] {
  let changed = false;
  for (let i = 0; i < rows.length; i++) {
    const row = rows[i];
    if (row !== undefined && shellByKey.get(keyOf(row)) !== row) {
      changed = true;
      break;
    }
  }
  if (!changed) return rows;
  return rows.map((row) => shellByKey.get(keyOf(row)) ?? row);
}

export interface SidebarPartitionInput {
  readonly previous: SidebarPartitionResult | null;
  readonly shellsData: SidebarShellsData;
  readonly scopedKeys: ReadonlySet<string> | null;
  readonly projectScopeKey: string | null;
  readonly sidebarThreadSortOrder: SidebarThreadSortOrder;
  readonly releaseVersion: number;
  readonly holds: { current: Map<string, EnvironmentThreadShell["settledOverride"]> };
  readonly releasedKeys: { current: Set<string> };
  readonly releasingKeys: { current: Map<string, number> };
  readonly keyOf: (thread: Pick<EnvironmentThreadShell, "environmentId" | "id">) => string;
  readonly ownRank: (thread: EnvironmentThreadShell) => ThreadPriorityRank | null;
}

/**
 * Derives the sidebar's launch fold, dot states, section partitions, and sorted rows.
 * - Fast path 1 (O(1)): if cards/scope/sortOrder/releaseVersion are unchanged (e.g. activeThreadId or group toggle),
 *   returns the previous result directly with 0 folds and 0 sorts.
 * - Fast path 2 (incremental): if cards changed only non-sorting fields (e.g. streaming updatedAt/excerpt on a
 *   running thread with stable createdAt/latestUserMessageAt), skips all folds & sorts and refreshes updated shell
 *   references in-place.
 */
export function deriveSidebarPartition(input: SidebarPartitionInput): SidebarPartitionResult {
  const {
    previous,
    shellsData,
    scopedKeys,
    projectScopeKey,
    sidebarThreadSortOrder,
    releaseVersion,
    holds,
    releasedKeys,
    releasingKeys,
    keyOf,
    ownRank,
  } = input;

  if (
    previous !== null &&
    previous.inputsKey.shellsData === shellsData &&
    previous.inputsKey.projectScopeKey === projectScopeKey &&
    previous.inputsKey.sidebarThreadSortOrder === sidebarThreadSortOrder &&
    previous.inputsKey.releaseVersion === releaseVersion &&
    (previous.nextWakeMs === Number.POSITIVE_INFINITY || Date.now() < previous.nextWakeMs)
  ) {
    return previous;
  }

  const inputsKey = { shellsData, projectScopeKey, sidebarThreadSortOrder, releaseVersion };
  const { shells, subagentShells, cardByKey, shellByKey, allShells } = shellsData;
  const visible =
    scopedKeys === null
      ? shells
      : shells.filter((thread) => isInSidebarProjectScope(thread, scopedKeys));
  const now = new Date().toISOString();
  const nowMs = Date.parse(now);
  const { attentionByOwnerKey } = buildSidebarSubagentIndex(allShells);

  const sigParts: string[] = [
    String(releaseVersion),
    sidebarThreadSortOrder,
    projectScopeKey ?? "",
    String(visible.length),
    String(allShells.length),
  ];
  for (const sub of subagentShells) {
    sigParts.push(`sub\x1f${keyOf(sub)}\x1f${sub.lineage.parentThreadId ?? ""}`);
  }
  for (const thread of visible) {
    const key = keyOf(thread);
    const rowCard = cardByKey.get(key);
    const isSnoozed = rowCard !== undefined && cardSnoozed(rowCard, nowMs);
    const r = ownRank(thread);
    const launcher = thread.source.launchedBy;
    const isFailed =
      thread.runtime?.status === "failed" ||
      rowCard?.status === "failed" ||
      rowCard?.fenced != null ||
      rowCard?.workspace?.preparation === "failed";
    const isSettledCandidate =
      thread.pinnedAt == null &&
      !isSnoozed &&
      r === null &&
      thread.settledOverride !== "active";
    const settledTs = isSettledCandidate
      ? sidebarThreadSortOrder === "created_at"
        ? `${rowCard?.createdAt ?? thread.createdAt}\x1e${rowCard?.updatedAt ?? thread.updatedAt}`
        : (rowCard?.updatedAt ?? thread.updatedAt)
      : "";
    sigParts.push(
      `${key}\x1f${r ?? ""}\x1f${threadLastPromptAt(thread)}\x1f${thread.pinnedAt ?? ""}\x1f${thread.pinOrderKey ?? ""}\x1f${thread.settledOverride ?? ""}\x1f${isSnoozed ? "1" : "0"}\x1f${thread.snoozedUntil ?? ""}\x1f${launcher ? `${launcher.kind}:${launcher.via ?? ""}:${launcher.environmentId ?? ""}:${launcher.threadId}` : ""}\x1f${thread.runtime?.status ?? ""}\x1f${thread.hasPendingApprovals ? "1" : "0"}${thread.hasPendingUserInput ? "1" : "0"}${isFailed ? "1" : "0"}${rowCard?.unread ? "1" : "0"}\x1f${thread.pendingBackgroundTasks.length}\x1f${attentionByOwnerKey.get(key) ?? ""}\x1f${settledTs}`,
    );
  }
  const signature = sigParts.join("\n");

  if (previous !== null && previous.signature === signature) {
    let childrenChanged = false;
    const nextChildrenByParentKey = new Map<string, readonly EnvironmentThreadShell[]>();
    for (const [parentKey, prevChildren] of previous.fold.childrenByParentKey) {
      const nextChildren = replaceShellsInPlace(prevChildren, shellByKey, keyOf);
      if (nextChildren !== prevChildren) childrenChanged = true;
      nextChildrenByParentKey.set(parentKey, nextChildren);
    }
    const nextRoots = replaceShellsInPlace(previous.fold.roots, shellByKey, keyOf);
    const nextFolded = replaceShellsInPlace(previous.fold.folded, shellByKey, keyOf);
    const nextFold =
      !childrenChanged && nextRoots === previous.fold.roots && nextFolded === previous.fold.folded
        ? previous.fold
        : {
            ...previous.fold,
            roots: nextRoots,
            folded: nextFolded,
            childrenByParentKey: childrenChanged
              ? nextChildrenByParentKey
              : previous.fold.childrenByParentKey,
          };
    return {
      ...previous,
      inputsKey,
      now,
      nowMs,
      visible,
      attentionByOwnerKey,
      fold: nextFold,
      priorityRows: replaceShellsInPlace(previous.priorityRows, shellByKey, keyOf),
      sortedPins: replaceShellsInPlace(previous.sortedPins, shellByKey, keyOf),
      snoozedRows: replaceShellsInPlace(previous.snoozedRows, shellByKey, keyOf),
      activeRows: replaceShellsInPlace(previous.activeRows, shellByKey, keyOf),
      threads: replaceShellsInPlace(previous.threads, shellByKey, keyOf),
    };
  }

  const rawFold = foldLaunchedThreadsByFamily(
    {
      visible,
      all: allShells,
      now,
      delegatedAttentionByKey: attentionByOwnerKey,
      unseen: (thread) => ownRank(thread) === 2,
      snoozed: (thread) => {
        const c = cardByKey.get(keyOf(thread));
        return c !== undefined && cardSnoozed(c, nowMs);
      },
    },
    keyOf,
  );
  const dotStateByKey = new Map<string, LaunchDotState>();
  for (const [k, baseState] of rawFold.stateByKey) {
    const shell = shellByKey.get(k);
    dotStateByKey.set(k, shell ? resolveLaunchDotState(shell, baseState, cardByKey.get(k)) : baseState);
  }
  const orderedChildrenByParentKey = new Map<string, readonly EnvironmentThreadShell[]>();
  for (const [parentKey, children] of rawFold.childrenByParentKey) {
    orderedChildrenByParentKey.set(parentKey, sortLaunchGroupChildren(children, dotStateByKey, keyOf));
  }
  const fold =
    orderedChildrenByParentKey.size === 0
      ? rawFold
      : { ...rawFold, childrenByParentKey: orderedChildrenByParentKey };

  const rankOf = new Map<string, ThreadPriorityRank>();
  const sectionByKey = new Map<string, SidebarSection>();
  const pinned: EnvironmentThreadShell[] = [];
  const priority: EnvironmentThreadShell[] = [];
  const active: EnvironmentThreadShell[] = [];
  const threads: EnvironmentThreadShell[] = [];
  const snoozed: EnvironmentThreadShell[] = [];
  for (const thread of fold.roots) {
    const key = keyOf(thread);
    const rowCard = cardByKey.get(key);
    const isSnoozed = rowCard !== undefined && cardSnoozed(rowCard, nowMs);
    const lifted = liftedPriorityRank(ownRank(thread), attentionByOwnerKey.get(key) ?? fold.liftByKey.get(key));
    if (lifted !== null && !releasingKeys.current.has(key)) releasedKeys.current.delete(key);
    const rank = isSnoozed
      ? null
      : holdThreadPriorityRank({
          rank: lifted,
          key,
          settledOverride: thread.settledOverride,
          holds: holds.current,
          released: releasedKeys.current.has(key),
        });
    const isPinned = thread.pinnedAt != null;
    const isSettled =
      !isPinned &&
      !isSnoozed &&
      (thread.settledOverride === "settled" || (thread.settledOverride !== "active" && rank === null));
    const section = resolveThreadListSection({
      snoozed: isSnoozed,
      settled: isSettled,
      pinned: isPinned,
      priority: rank !== null,
    });
    sectionByKey.set(key, section);
    if (rank !== null) rankOf.set(key, rank);
    if (section === "priority") priority.push(thread);
    else if (section === "pinned") pinned.push(thread);
    else if (section === "snoozed") snoozed.push(thread);
    else if (section === "active") active.push(thread);
    else threads.push(thread);
  }
  holds.current = new Map(priority.map((thread) => [keyOf(thread), thread.settledOverride]));
  const sortedPins = sortPinnedThreadsByOrderKey(pinned);
  const snoozedRows = snoozed.toSorted((a, b) => wakeMs(a) - wakeMs(b));
  const priorityRows = sortPriorityThreadsForSidebar(priority, rankOf);
  const activeRows = sortThreadsForSidebar(active);
  sortSettledSidebarThreads(threads, cardByKey, keyOf, sidebarThreadSortOrder);
  const urgentKeys = new Set([...rankOf.entries()].filter(([, r]) => r === 0 || r === 1).map(([k]) => k));

  const nextWakeMs = snoozedRows.reduce((earliest, row) => Math.min(earliest, wakeMs(row)), Number.POSITIVE_INFINITY);

  return {
    inputsKey,
    signature,
    now,
    nowMs,
    nextWakeMs,
    visible,
    attentionByOwnerKey,
    fold,
    dotStateByKey,
    rankOf,
    sectionByKey,
    priorityRows,
    sortedPins,
    snoozedRows,
    activeRows,
    threads,
    urgentKeys,
  };
}
