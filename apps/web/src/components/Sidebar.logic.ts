import { assignEnvironmentHueSlots, environmentHueSlot } from "@goat2/client/environment-hue";
import {
  hasUnseenCompletion,
  hasUnseenRunFailure,
  resolveThreadListRowStatus as resolveSidebarRowStatus,
  holdThreadPriorityRank as holdSidebarPriorityRank,
  isThreadWoke as isSidebarThreadWoke,
  resolveThreadLastVisitedAt,
  resolveThreadListSection as resolveSidebarThreadSection,
  resolveThreadListStatus as resolveSidebarThreadStatus,
  resolveThreadPriorityRank as resolveSidebarPriorityRank,
  selectPriorityMarkReadTargets as selectSidebarMarkReadTargets,
  type ThreadListStatus,
} from "@goat2/client/runtime/state/threadListPriority";
import type { ThreadListSection } from "@goat2/client/thread-list-section";
export {
  hasUnseenCompletion,
  holdSidebarPriorityRank,
  isSidebarThreadWoke,
  resolveThreadLastVisitedAt,
  resolveSidebarThreadSection,
  resolveSidebarThreadStatus,
  resolveSidebarRowStatus,
  resolveSidebarPriorityRank,
  selectSidebarMarkReadTargets,
};
export type SidebarSection = ThreadListSection;
export type SidebarThreadStatus = ThreadListStatus;
import { scopeThreadRef, scopedThreadKey } from "@goat2/client/scoped-refs";
import { backgroundWorkHoldsCompletion } from "@goat2/client/runtime/shared/orchestrationV2PendingBackgroundWork";
import { threadPullRequestSearchTerms } from "@goat2/client/thread-pull-requests";
import * as React from "react";
import {
  threadSearchMatchKey,
  threadSearchSubject,
  type ThreadSearchShell,
} from "~/threads/threadSearch.ts";
import { foldSearchQuery } from "@goat2/client/runtime/shared/paletteSearch";
import { rankSearchItems, scoreThreadSearch } from "@goat2/client/runtime/shared/paletteRanking";
import type { EnvironmentId, ThreadId } from "@goat2/contracts";
import { isSideChatThread } from "@goat2/contracts";
import { type SidebarProjectSortOrder } from "@goat2/contracts/settings";
import { sortByRankThenPrompt } from "@goat2/client/thread-sort";
import { isInSidebarProjectScope, type SidebarProjectScopeInput } from "./sidebar/projectScope";
import {
  getThreadSortTimestamp,
  toSortableTimestamp,
  type ThreadSortInput,
} from "../lib/threadSort";
import type { SidebarThreadSummary } from "../types";
import { normalizeSearchText } from "../lib/utils";
import { isLatestRunSettled } from "../session-logic";
import { observeIntersection } from "../lib/observeIntersection";

export { projectFolderLabel as sidebarFolderName } from "@goat2/contracts-rs";

export function sidebarShortDeviceName(label: string | null | undefined): string | null {
  const trimmed = label?.trim();
  if (!trimmed) return null;
  const token = trimmed.split(/[\s.\-_]/, 1)[0]?.replace(/['’]/g, "");
  return token || trimmed;
}

const SIDEBAR_HOST_HUE_CLASSES = [
  "text-orange-500",
  "text-emerald-500",
  "text-violet-500",
  "text-pink-500",
  "text-amber-500",
  "text-teal-500",
  "text-lime-600",
  "text-rose-500",
] as const;

export function sidebarHostHueClassName(environmentId: string): string {
  return SIDEBAR_HOST_HUE_CLASSES[environmentHueSlot(environmentId)]!;
}

export function assignSidebarHostHues(
  environmentIds: ReadonlyArray<string>,
): ReadonlyMap<string, string> {
  return new Map(
    [...assignEnvironmentHueSlots(environmentIds)].map(([id, slot]) => [
      id,
      SIDEBAR_HOST_HUE_CLASSES[slot]!,
    ]),
  );
}

export function resolveSidebarRowAccessibility(input: {
  readonly title: string;
  readonly statusLabel: string | null;
  readonly projectDisplayName: string | null;
  readonly isActive: boolean;
}): { readonly label: string; readonly current: "page" | undefined } {
  return {
    label: [input.title, input.statusLabel, input.projectDisplayName].filter(Boolean).join(", "),
    current: input.isActive ? "page" : undefined,
  };
}

const SIDEBAR_ROW_SUBSCRIPTION_OVERSCAN_PX = 160;

export function useSidebarRowSubscriptionLease(isActive: boolean): {
  readonly leaseLiveStatus: boolean;
  readonly rowRef: (row: HTMLElement | null) => (() => void) | undefined;
} {
  const [isNearViewport, setIsNearViewport] = React.useState(isActive);
  if (isActive && !isNearViewport) setIsNearViewport(true);
  const canObserve = typeof IntersectionObserver !== "undefined";

  return {
    leaseLiveStatus: isActive || isNearViewport || !canObserve,
    rowRef: (row) => {
      if (row === null || isActive || !canObserve) return undefined;
      // The overscan has to apply to the sidebar's own scroller; a viewport-rooted
      // margin is still clipped by it.
      return observeIntersection(row, (entry) => setIsNearViewport(entry.isIntersecting), {
        root: row.closest('[data-slot="scroll-area-viewport"]'),
        rootMargin: `${SIDEBAR_ROW_SUBSCRIPTION_OVERSCAN_PX}px 0px`,
      });
    },
  };
}

const fileDragClears = new Set<(active: false) => void>();
function clearFileDrags() {
  const clears = [...fileDragClears];
  fileDragClears.clear();
  for (const clear of clears) clear(false);
}

/**
 * A file drag that ends outside every drop target (Escape, or a drop elsewhere)
 * sends no dragleave to the row it last entered, so the window's dragend clears it.
 */
export function setFileDragActive(setActive: (active: boolean) => void, active: boolean) {
  setActive(active);
  if (typeof window === "undefined") return;
  if (!active) {
    if (fileDragClears.delete(setActive) && fileDragClears.size === 0) {
      window.removeEventListener("dragend", clearFileDrags);
    }
    return;
  }
  if (fileDragClears.size === 0) window.addEventListener("dragend", clearFileDrags, { once: true });
  fileDragClears.add(setActive);
}

export function useRetainedValue<T>(key: string | null, value: T | null): T | null {
  const [retained, setRetained] = React.useState<{
    readonly key: string;
    readonly value: T;
  } | null>(null);
  if (key !== null && value !== null && (retained?.key !== key || retained.value !== value)) {
    setRetained({ key, value });
  }
  if (value !== null) return value;
  return key !== null && retained?.key === key ? retained.value : null;
}

// Snoozed rows cannot accept drops without a wake time. Working rows only drag out as chat context.

const SIDEBAR_MARKER_PREFIX = "sidebar-marker-";

export type SidebarListMarker =
  | "pinned-header"
  | "active-placeholder"
  | "settled-placeholder"
  | "pinned-divider"
  | "priority-header"
  | "working-header"
  | "snoozed-header"
  | "settled-header";

export function sidebarMarkerId(marker: SidebarListMarker): string {
  return `${SIDEBAR_MARKER_PREFIX}${marker}`;
}

/** What dropping in `to` does to a thread lifted from `from`, for the badge
    on the lifted row. Null while reordering inside one section and for the
    Priority and snoozed rows, which cannot be drop targets. */
export type SidebarDropVerb = "pin" | "unpin" | "settle" | "unsettle" | "wake";

/** How a pressed sidebar row may drag. "sort" moves it within the list and
    drags it out to a composer past the list edge; "context" only drags it
    out. Handing a thread to a composer reads it and writes nothing, so it
    never depends on the section, the server's ordering support, or operate
    permission. Only an inline rename blocks both. */
export type SidebarThreadDragMode = "sort" | "context" | "none";

export function resolveSidebarThreadDragMode(input: {
  readonly section: SidebarSection;
  readonly reorderable: boolean;
  readonly renaming: boolean;
  readonly dropPending: boolean;
  readonly canOperate: boolean;
}): SidebarThreadDragMode {
  if (input.renaming) return "none";
  // Priority ranks by attention, so its rows never take a manual order.
  if (input.section === "priority" || input.section === "working") return "context";
  // A drop still writing its order holds every row until the writes land.
  if (!input.reorderable || !input.canOperate || input.dropPending) return "context";
  return "sort";
}

type SidebarProject = {
  id: string;
  title: string;
  createdAt?: string | undefined;
  updatedAt?: string | undefined;
};

type ScopedSidebarThread = ThreadSortInput & {
  environmentId: string;
  projectId: string;
  archivedAt: string | null;
};

type LogicalSidebarProject = SidebarProject & {
  projectKey: string;
  memberProjectRefs: readonly {
    environmentId: string;
    projectId: string;
  }[];
};

export function isSidebarSubagentThread(thread: Pick<SidebarThreadSummary, "lineage">): boolean {
  return thread.lineage.relationshipToParent === "subagent";
}

type SidebarChildInput = Pick<
  SidebarThreadSummary,
  | "environmentId"
  | "id"
  | "lineage"
  | "archivedAt"
  | "deletedAt"
  | "source"
  | "latestRun"
  | "runtime"
  | "updatedAt"
  | "createdAt"
  | "hasPendingApprovals"
  | "hasPendingUserInput"
  | "pendingBackgroundTasks"
>;

/**
 * Live subagent threads with a parent: delegate_task children (and their backing
 * threads) and provider-native subagents, on any environment.
 */
export function isSidebarSubagentChildThread(
  thread: Pick<SidebarThreadSummary, "lineage" | "archivedAt" | "deletedAt">,
): boolean {
  return (
    isSidebarSubagentThread(thread) &&
    thread.lineage.parentThreadId !== null &&
    thread.archivedAt === null &&
    thread.deletedAt === null
  );
}

/** GOAT-owned delegate_task children; provider-native subagents belong to their provider. */
export function isSidebarDelegatedChildThread(thread: SidebarChildInput): boolean {
  return isSidebarSubagentChildThread(thread) && thread.source.creationSource === "mcp";
}

export type SidebarDelegatedChildState = "attention" | "working" | "queued" | "finished";

export function sidebarDelegatedChildState(
  thread: Pick<
    SidebarChildInput,
    "hasPendingApprovals" | "hasPendingUserInput" | "runtime" | "pendingBackgroundTasks"
  >,
): SidebarDelegatedChildState {
  if (thread.hasPendingApprovals || thread.hasPendingUserInput) return "attention";
  const status = thread.runtime?.status;
  if (
    status === "preparing" ||
    status === "starting" ||
    status === "running" ||
    status === "waiting" ||
    (status === "idle" && thread.pendingBackgroundTasks.length > 0)
  )
    return "working";
  return status === "queued" ? "queued" : "finished";
}

/** Stop interrupts active work; queued-only and background children have no active turn. */
export function canStopSidebarDelegatedChild(thread: SidebarChildInput): boolean {
  const state = sidebarDelegatedChildState(thread);
  return (
    isSidebarDelegatedChildThread(thread) &&
    thread.runtime?.activeRunId != null &&
    (state === "attention" || (state === "working" && thread.runtime.status !== "idle"))
  );
}

export type SidebarChildAttention = "approval" | "input";

/**
 * Subagents never get a sidebar row of their own. Each one belongs to its nearest
 * non-subagent ancestor (the owner row): the owner shows the subagent while it is the
 * open thread, and carries a delegated task's pending approval or question as the
 * owner's status. Provider-native subagents already ask through their parent.
 */
export interface SidebarSubagentIndex {
  readonly ownerKeyByChildKey: ReadonlyMap<string, string>;
  readonly attentionByOwnerKey: ReadonlyMap<string, SidebarChildAttention>;
}

const sameMap = <V>(left: ReadonlyMap<string, V>, right: ReadonlyMap<string, V>) =>
  left.size === right.size &&
  [...left].every(([key, value]) => right.has(key) && right.get(key) === value);

/** Index once per shell collection; unchanged maps keep their identity for memoized rows. */
export function buildSidebarSubagentIndex(
  threads: ReadonlyArray<
    Pick<
      SidebarThreadSummary,
      | "environmentId"
      | "id"
      | "lineage"
      | "archivedAt"
      | "deletedAt"
      | "source"
      | "hasPendingApprovals"
      | "hasPendingUserInput"
    >
  >,
  previous?: SidebarSubagentIndex,
): SidebarSubagentIndex {
  // Archived or deleted subagents never own anything, but they still link their own
  // subagents to an ancestor.
  const parentKeyByChildKey = new Map<string, string>();
  const rowKeys = new Set<string>();
  for (const thread of threads) {
    const key = scopedThreadKey(scopeThreadRef(thread.environmentId, thread.id));
    if (!isSidebarSubagentThread(thread)) rowKeys.add(key);
    else if (thread.lineage.parentThreadId !== null)
      parentKeyByChildKey.set(
        key,
        scopedThreadKey(scopeThreadRef(thread.environmentId, thread.lineage.parentThreadId)),
      );
  }
  const ownerKeyByChildKey = new Map<string, string>();
  const attentionByOwnerKey = new Map<string, SidebarChildAttention>();
  for (const thread of threads) {
    if (!isSidebarSubagentChildThread(thread)) continue;
    const childKey = scopedThreadKey(scopeThreadRef(thread.environmentId, thread.id));
    let ownerKey = parentKeyByChildKey.get(childKey);
    if (ownerKey === undefined) continue;
    // A subagent of a subagent belongs to the first ancestor that has a row.
    const seen = new Set([childKey]);
    while (!seen.has(ownerKey)) {
      const next = parentKeyByChildKey.get(ownerKey);
      if (next === undefined) break;
      seen.add(ownerKey);
      ownerKey = next;
    }
    // A link missing from the shells (an archived subagent the client never loaded, or a
    // cycle) falls back to the lineage root when that thread has a row.
    if (!rowKeys.has(ownerKey)) {
      ownerKey = scopedThreadKey(scopeThreadRef(thread.environmentId, thread.lineage.rootThreadId));
      if (!rowKeys.has(ownerKey)) continue;
    }
    ownerKeyByChildKey.set(childKey, ownerKey);
    if (thread.source.creationSource !== "mcp") continue;
    if (thread.hasPendingApprovals) attentionByOwnerKey.set(ownerKey, "approval");
    else if (thread.hasPendingUserInput && !attentionByOwnerKey.has(ownerKey))
      attentionByOwnerKey.set(ownerKey, "input");
  }
  const sameOwners =
    previous !== undefined && sameMap(previous.ownerKeyByChildKey, ownerKeyByChildKey);
  const sameAttention =
    previous !== undefined && sameMap(previous.attentionByOwnerKey, attentionByOwnerKey);
  if (previous !== undefined && sameOwners && sameAttention) return previous;
  return {
    ownerKeyByChildKey: sameOwners ? previous.ownerKeyByChildKey : ownerKeyByChildKey,
    attentionByOwnerKey: sameAttention ? previous.attentionByOwnerKey : attentionByOwnerKey,
  };
}

/**
 * Folds a subagent's pending request into its owner row, so status pills, Priority and
 * project indicators treat it like the owner's own approval or question.
 */
export function withSidebarChildRequest<
  T extends Pick<SidebarThreadSummary, "hasPendingApprovals" | "hasPendingUserInput">,
>(thread: T, childAttention: SidebarChildAttention | undefined): T {
  if (childAttention === undefined) return thread;
  return {
    ...thread,
    hasPendingApprovals: thread.hasPendingApprovals || childAttention === "approval",
    hasPendingUserInput: thread.hasPendingUserInput || childAttention === "input",
  };
}

export function filterSidebarV2VisibleThreads<
  T extends Pick<SidebarThreadSummary, "archivedAt" | "lineage" | "sideChatOf"> &
    SidebarProjectScopeInput & {
      id?: SidebarThreadSummary["id"];
      deletedAt?: SidebarThreadSummary["deletedAt"];
    },
>(
  threads: readonly T[],
  scopedProjectKeys: ReadonlySet<string> | null,
  /** Archived owners kept so a child's request or the open subagent still has a row. */
  retainedArchivedKeys?: ReadonlySet<string>,
  /** Per-thread scope admissions (e.g. local project-less threads matched by repository key). */
  admittedThreadKeys?: ReadonlySet<string> | null,
): T[] {
  return threads.filter((thread) => {
    if (thread.deletedAt != null || isSidebarSubagentThread(thread) || isSideChatThread(thread))
      return false;
    const key =
      thread.id !== undefined
        ? scopedThreadKey(
            scopeThreadRef(thread.environmentId as SidebarThreadSummary["environmentId"], thread.id),
          )
        : undefined;
    if (thread.archivedAt !== null) {
      if (retainedArchivedKeys === undefined || key === undefined) return false;
      if (!retainedArchivedKeys.has(key)) return false;
    }
    return isInSidebarProjectScope(thread, scopedProjectKeys, admittedThreadKeys, key);
  });
}

export interface ThreadStatusPill {
  label:
    | "Working"
    | "Connecting"
    | "Completed"
    | "Failed"
    | "Pending Approval"
    | "Awaiting Input"
    | "Guest Request"
    | "Waiting"
    | "Plan Ready";
  colorClass: string;
  dotClass: string;
  pulse: boolean;
}

type ThreadStatusInput = Pick<
  SidebarThreadSummary,
  | "hasActionableProposedPlan"
  | "hasPendingApprovals"
  | "hasPendingUserInput"
  | "pendingSubagentRequest"
  | "pendingGuestMessageCount"
  | "interactionMode"
  | "latestRun"
  | "notificationCompletedAt"
  | "markedUnreadCompletionAt"
  | "runtime"
> & {
  lastVisitedAt?: string | null | undefined;
  pendingBackgroundTasks?: SidebarThreadSummary["pendingBackgroundTasks"] | undefined;
  blockedOnThreadWait?: boolean | undefined;
  latestRunStartHeld?: boolean | undefined;
};


export function sortPriorityThreadsForSidebar<
  T extends Parameters<typeof sortByRankThenPrompt>[0][number] &
    Pick<SidebarThreadSummary, "environmentId" | "id">,
>(threads: readonly T[], ranks: ReadonlyMap<string, number>): T[] {
  const key = (thread: T) => scopedThreadKey(scopeThreadRef(thread.environmentId, thread.id));
  return sortByRankThenPrompt(threads, (thread) => ranks.get(key(thread)) ?? 2, key);
}

export function orderItemsByPreferredIds<TItem, TId>(input: {
  items: readonly TItem[];
  preferredIds: readonly TId[];
  getId: (item: TItem) => TId;
  getPreferenceIds?: (item: TItem) => readonly TId[];
}): TItem[] {
  const { getId, getPreferenceIds, items, preferredIds } = input;
  if (preferredIds.length === 0) {
    return [...items];
  }

  const indexesByPreferenceId = new Map<TId, number[]>();
  for (const [index, item] of items.entries()) {
    const preferenceIds = getPreferenceIds?.(item) ?? [getId(item)];
    for (const preferenceId of new Set(preferenceIds)) {
      const indexes = indexesByPreferenceId.get(preferenceId);
      if (indexes) {
        indexes.push(index);
      } else {
        indexesByPreferenceId.set(preferenceId, [index]);
      }
    }
  }

  const emittedIndexes = new Set<number>();
  const ordered = preferredIds.flatMap((id) => {
    const index = indexesByPreferenceId
      .get(id)
      ?.find((candidate) => !emittedIndexes.has(candidate));
    if (index === undefined) {
      return [];
    }
    emittedIndexes.add(index);
    return [items[index]!];
  });
  const remaining = items.filter((_, index) => !emittedIndexes.has(index));
  return [...ordered, ...remaining];
}

export function shouldRecedeSidebarThread(input: {
  status: SidebarThreadStatus;
  isUnread: boolean;
  isWoke: boolean;
  isActive: boolean;
  isSelected: boolean;
}): boolean {
  if (
    input.isActive ||
    input.isSelected ||
    input.status === "input" ||
    input.status === "request"
  ) {
    return false;
  }
  if (input.status === "working" || input.status === "waiting") return true;
  if (input.status === "ready" || input.status === "approval") {
    return !input.isUnread && !input.isWoke;
  }
  return false;
}

export { sortActiveThreadsByOrderKey as sortThreadsForSidebar } from "@goat2/client/thread-sort";
export { isThreadWorking as isSidebarThreadWorking } from "@goat2/client/runtime/state/threadInbox";
// Pinned-reorder key math and the keyed sort live in @goat2/client/thread-sort.
export { pinOrderKeyBetween } from "@goat2/client/thread-sort";
export { sortPinnedThreadsByOrderKey as sortPinnedThreadsForSidebar } from "@goat2/client/thread-sort";

const EMPTY_CONTENT_MATCH_KEYS: ReadonlySet<string> = new Set<string>();

/**
 * Sidebar search results: title, branch, and pull request matches ranked as
 * the command palette ranks them, then threads listed only because their
 * messages match, in `contentMatchKeys` order.
 */
export function searchSidebarThreads<
  T extends ThreadSearchShell & {
    readonly environmentId: EnvironmentId;
    readonly id: ThreadId;
  },
>(
  threads: readonly T[],
  query: string,
  contentMatchKeys: ReadonlySet<string> = EMPTY_CONTENT_MATCH_KEYS,
  now = Date.now(),
): { readonly titleMatches: T[]; readonly contentMatches: T[] } {
  const normalizedQuery = foldSearchQuery(query);
  if (normalizedQuery.length === 0) return { titleMatches: [], contentMatches: [] };
  const titleMatches = rankSearchItems(threads, (thread, options) =>
    scoreThreadSearch(normalizedQuery, threadSearchSubject(thread, null), now, {
      ...options,
      picks: false,
    }),
  ).map(({ item }) => item);
  const listed = new Set(titleMatches);
  // In the order the server ranked their messages, as the palette lists them.
  const threadByKey = new Map(
    threads.map((thread) => [
      threadSearchMatchKey({ environmentId: thread.environmentId, threadId: thread.id }),
      thread,
    ]),
  );
  const contentMatches = [...contentMatchKeys].flatMap((key) => {
    const thread = threadByKey.get(key);
    return thread && !listed.has(thread) ? [thread] : [];
  });
  return { titleMatches, contentMatches };
}

export function pullRequestMatchesSearchQuery(
  pullRequest: Parameters<typeof threadPullRequestSearchTerms>[0],
  query: string,
): boolean {
  const normalizedQuery = normalizeSearchText(query);
  if (normalizedQuery.length === 0) return false;
  const haystack = normalizeSearchText(threadPullRequestSearchTerms(pullRequest).join(" "));
  return normalizedQuery.split(" ").every((token) => haystack.includes(token));
}

export {
  ADD_PROJECT_SCOPE_ITEM_VALUE,
  filterSidebarProjectScopeItems,
} from "./SidebarProjectScopeFilter";

export interface SidebarProjectScopeMenuState {
  readonly open: boolean;
  readonly query: string;
}

export type SidebarProjectScopeMenuAction =
  | { readonly type: "query-changed"; readonly query: string }
  | { readonly type: "open-changed"; readonly open: boolean }
  | { readonly type: "project-settings-opened" };

export function reduceSidebarProjectScopeMenuState(
  state: SidebarProjectScopeMenuState,
  action: SidebarProjectScopeMenuAction,
): SidebarProjectScopeMenuState {
  switch (action.type) {
    case "query-changed":
      return { ...state, query: action.query };
    case "open-changed":
      return { open: action.open, query: "" };
    case "project-settings-opened":
      return { open: false, query: "" };
  }
}

export function resolveThreadStatusPill(input: {
  thread: ThreadStatusInput;
}): ThreadStatusPill | null {
  const { thread } = input;
  if (thread.hasPendingApprovals || thread.pendingSubagentRequest === "approval") {
    return {
      label: "Pending Approval",
      colorClass: "text-warning-foreground",
      dotClass: "bg-warning",
      pulse: false,
    };
  }
  if (thread.hasPendingUserInput || thread.pendingSubagentRequest === "user_input") {
    return {
      label: "Awaiting Input",
      colorClass: "text-info-foreground",
      dotClass: "bg-info",
      pulse: false,
    };
  }

  if ((thread.pendingGuestMessageCount ?? 0) > 0) {
    return {
      label: "Guest Request",
      colorClass: "text-guest-foreground",
      dotClass: "bg-guest",
      pulse: false,
    };
  }

  if (
    (thread.runtime?.status === "running" && thread.blockedOnThreadWait !== true) ||
    thread.runtime?.status === "waiting"
  ) {
    return {
      label: "Working",
      colorClass: "text-info-foreground",
      dotClass: "bg-info",
      pulse: true,
    };
  }

  if (
    thread.runtime?.status === "preparing" ||
    (thread.runtime?.status === "starting" && !thread.latestRunStartHeld) ||
    thread.runtime?.status === "queued"
  ) {
    return {
      label: "Connecting",
      colorClass: "text-info-foreground",
      dotClass: "bg-info",
      pulse: true,
    };
  }

  const waiting: ThreadStatusPill = {
    label: "Waiting",
    colorClass: "text-sidebar-muted-foreground",
    dotClass: "bg-sidebar-muted-foreground",
    pulse: false,
  };
  if (
    (thread.runtime?.status === "running" && thread.blockedOnThreadWait === true) ||
    (thread.runtime?.status === "starting" && thread.latestRunStartHeld === true)
  )
    return waiting;

  // A failed run goes to the inbox even while background work holds the thread.
  if (hasUnseenRunFailure(thread)) {
    return {
      label: "Failed",
      colorClass: "text-destructive-foreground",
      dotClass: "bg-destructive",
      pulse: false,
    };
  }

  if (backgroundWorkHoldsCompletion(thread.pendingBackgroundTasks ?? [])) return waiting;

  const hasPlanReadyPrompt =
    !thread.hasPendingUserInput &&
    thread.interactionMode === "plan" &&
    isLatestRunSettled(thread.latestRun, thread.runtime) &&
    thread.hasActionableProposedPlan;
  if (hasPlanReadyPrompt) {
    return {
      label: "Plan Ready",
      colorClass: "text-violet-600 dark:text-violet-300/90",
      dotClass: "bg-violet-500 dark:bg-violet-300/90",
      pulse: false,
    };
  }

  if (hasUnseenCompletion(thread)) {
    return {
      label: "Completed",
      colorClass: "text-success-foreground",
      dotClass: "bg-success",
      pulse: false,
    };
  }

  return null;
}

function getProjectSortTimestamp(
  project: SidebarProject,
  projectThreads: readonly ThreadSortInput[],
  sortOrder: Exclude<SidebarProjectSortOrder, "manual">,
): number {
  if (projectThreads.length > 0) {
    return projectThreads.reduce(
      (latest, thread) => Math.max(latest, getThreadSortTimestamp(thread, sortOrder)),
      Number.NEGATIVE_INFINITY,
    );
  }

  if (sortOrder === "created_at") {
    return toSortableTimestamp(project.createdAt) ?? Number.NEGATIVE_INFINITY;
  }
  return toSortableTimestamp(project.updatedAt ?? project.createdAt) ?? Number.NEGATIVE_INFINITY;
}

function sortProjectsByActivity<TProject extends SidebarProject>(
  projects: readonly TProject[],
  sortOrder: SidebarProjectSortOrder,
  getProjectThreads: (project: TProject) => readonly ThreadSortInput[],
  compareTies: (left: TProject, right: TProject) => number,
): TProject[] {
  if (sortOrder === "manual") {
    return [...projects];
  }

  // Project timestamps scan all threads; compute once per project instead of per comparison.
  return projects
    .map((project) => ({
      project,
      timestamp: getProjectSortTimestamp(project, getProjectThreads(project), sortOrder),
    }))
    .sort((left, right) => {
      const byTimestamp =
        right.timestamp === left.timestamp ? 0 : right.timestamp > left.timestamp ? 1 : -1;
      return byTimestamp || compareTies(left.project, right.project);
    })
    .map(({ project }) => project);
}

export function sortLogicalProjectsForSidebar<
  TProject extends LogicalSidebarProject,
  TThread extends ScopedSidebarThread,
>(
  projects: readonly TProject[],
  threads: readonly TThread[],
  sortOrder: SidebarProjectSortOrder,
): TProject[] {
  const groupKeyByProjectRef = new Map(
    projects.flatMap((project) =>
      project.memberProjectRefs.map(
        (projectRef) =>
          [`${projectRef.environmentId}\0${projectRef.projectId}`, project.projectKey] as const,
      ),
    ),
  );
  const threadsByProjectKey = new Map<string, TThread[]>();
  for (const thread of threads) {
    if (thread.archivedAt !== null) continue;
    const projectKey = groupKeyByProjectRef.get(`${thread.environmentId}\0${thread.projectId}`);
    if (!projectKey) continue;
    const existing = threadsByProjectKey.get(projectKey);
    if (existing) {
      existing.push(thread);
    } else {
      threadsByProjectKey.set(projectKey, [thread]);
    }
  }

  return sortProjectsByActivity(
    projects,
    sortOrder,
    (project) => threadsByProjectKey.get(project.projectKey) ?? [],
    (left, right) =>
      left.title.localeCompare(right.title) || left.projectKey.localeCompare(right.projectKey),
  );
}
