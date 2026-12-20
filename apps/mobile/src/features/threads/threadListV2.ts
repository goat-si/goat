import {
  effectiveSnoozed,
  hasQueuedTurnStart,
  pickSnoozePreset,
  QUEUED_TURN_START_GRACE_MS,
  resolveSnoozePresets,
  snoozeWakeLabel,
} from "@goat2/client-runtime/state/thread-settled";
import type { SnoozePreset } from "@goat2/client-runtime/state/thread-settled";
import type { EnvironmentThreadShell } from "@goat2/client-runtime/state/shell";
import { resolveThreadProviderStack } from "@goat2/client-runtime/state/models";
import {
  threadSearchMatchKey,
  threadSearchSubject,
} from "@goat2/client-runtime/state/thread-search";
import { foldSearchQuery, rankSearchItems, scoreThreadSearch } from "@goat2/shared/paletteSearch";
import {
  createInboxReturnTracker,
  isActiveThreadWork,
  isThreadWorking,
  sortInboxThreadsByReturn,
  sortWorkingThreadsBySend,
} from "@goat2/client-runtime/state/thread-inbox";
import {
  holdThreadPriorityRank,
  resolveThreadListSection,
  resolveThreadListStatus,
  type ThreadListStatus,
  type ThreadPriorityHolds,
} from "@goat2/client-runtime/state/thread-list-priority";
import {
  sortActiveThreadsByOrderKey,
  sortByRankThenPrompt,
  sortPinnedThreadsByOrderKey,
  sortSettledThreads,
} from "@goat2/client-runtime/state/thread-sort";
import type { EnvironmentId, ProjectId, SnoozePresetSetting, ThreadId } from "@goat2/contracts";
import { isSideChatThread } from "@goat2/contracts";

import type { SafeGTFn } from "../../i18n/safeGT";
import type { RustLauncherCardSummary } from "../../persistence/rustShellStore";
import {
  getLaunchChildrenByLauncherKey,
  type RustThreadListQueryPage,
} from "../../state/rustShellQueries";
import type { ThreadListProvider } from "../../state/thread-list-environments";
import { projectThreadWindow } from "./projectThreadWindow";
import { threadMachineKey } from "../fleet/threadMachine";
import type { ThreadListV2FoldedUnseen, ThreadListV2Item } from "./threadListV2Types";

export type { ThreadListV2FoldedUnseen, ThreadListV2Item } from "./threadListV2Types";

import {
  applyPendingThreadOrder,
  reconcilePendingThreadOrder,
  type PendingThreadOrder,
} from "./threadOrder";
import {
  appendWithLaunchChildren,
  foldThreadListV2,
  resolveLauncherRollupLift,
  resolveThreadListV2WokeAt,
  threadHasUnseenCompletion,
  threadListV2PriorityRank,
  threadListV2Settled,
  threadListV2Snoozed,
  THREAD_LIST_V2_LAUNCH_PAGE,
  type LaunchLift,
  type LaunchSubagentRow,
  type ThreadListV2LaunchGroupState,
  type ThreadListV2LaunchMarker,
} from "./threadListV2LaunchFold";
import { moreUrgentLaunchLift } from "@goat2/shared/threadLaunchState";
import {
  foldedUnseenUnder,
  foldsUnderLauncherRow,
  launchAncestorKeys,
  launchRootKey,
} from "@goat2/client-runtime/state/launch-fold";

export { resolveThreadListV2WokeAt, snoozeWakeLabel, threadHasUnseenCompletion };

export const threadListInboxReturns = createInboxReturnTracker();

export function resolveThreadListV2ProviderDrivers(
  thread: Pick<EnvironmentThreadShell, "providerInstanceHistory" | "modelSelection" | "runtime">,
  providers: ReadonlyArray<ThreadListProvider> | undefined,
): ReadonlyArray<string> {
  if (providers === undefined) return [];
  const stack = resolveThreadProviderStack(thread);
  const drivers = stack.flatMap((instanceId) => {
    const driver = providers.find((provider) => provider.instanceId === instanceId)?.driver;
    return driver === undefined ? [] : [driver];
  });
  const currentDriver = providers.find(
    (provider) => provider.instanceId === stack[stack.length - 1],
  )?.driver;
  return currentDriver === undefined ? [] : drivers;
}

export type ThreadListV2Status = ThreadListStatus;
export const resolveThreadListV2Status = resolveThreadListStatus;
export type ThreadListV2SwipeAction = "archive" | "settle" | "unsettle" | "snooze" | "unsnooze";
export type ThreadListV2SnoozePresetSettings = ReadonlyArray<SnoozePresetSetting> | undefined;

/** The row's snooze menu, from its environment's presets (undefined before its config loads). */
export function resolveThreadListV2SnoozePresets(
  secondary: ThreadListV2SwipeAction | null,
  now: Date,
  presets: ThreadListV2SnoozePresetSettings,
): ReadonlyArray<SnoozePreset> {
  return secondary === "snooze" ? resolveSnoozePresets(now, presets ? { presets } : {}) : [];
}

export function resolveThreadListV2SnoozeMenuSelection(input: {
  readonly event: string;
  readonly displayedPresets: ReadonlyArray<SnoozePreset>;
  readonly now: Date;
  readonly presets: ThreadListV2SnoozePresetSettings;
}):
  | { readonly _tag: "selected"; readonly preset: SnoozePreset }
  | { readonly _tag: "expired" }
  | { readonly _tag: "not-snooze" } {
  if (!input.event.startsWith("snooze:")) return { _tag: "not-snooze" };
  const preset = pickSnoozePreset({
    shown: input.displayedPresets,
    id: input.event.slice("snooze:".length),
    now: input.now,
    ...(input.presets ? { presets: input.presets } : {}),
  });
  return preset ? { _tag: "selected", preset } : { _tag: "expired" };
}

export function resolveThreadListV2SwipeActions(input: {
  readonly variant: "card" | "slim";
  readonly settlementSupported: boolean;
  readonly snoozeSupported: boolean;
  readonly snoozable: boolean;
  readonly snoozed?: boolean;
  /** Settled, though a Priority row shows it as a card. */
  readonly settled?: boolean;
}): {
  readonly primary: Exclude<ThreadListV2SwipeAction, "snooze">;
  readonly secondary: "snooze" | null;
} {
  if (input.snoozed === true) {
    return { primary: "unsnooze", secondary: null };
  }
  const primary = input.settlementSupported
    ? input.variant === "slim" || input.settled === true
      ? "unsettle"
      : "settle"
    : "archive";
  return {
    primary,
    secondary: input.snoozeSupported && input.snoozable ? "snooze" : null,
  };
}

export function resolveThreadListV2SnoozeGateExpiryMs(
  thread: Pick<
    EnvironmentThreadShell,
    | "hasPendingApprovals"
    | "hasPendingUserInput"
    | "pendingSubagentRequest"
    | "latestRun"
    | "latestUserMessageAt"
    | "runtime"
  >,
  options: { readonly now: string },
): number | null {
  if (thread.hasPendingApprovals) return null;
  if (thread.pendingSubagentRequest != null) return null;
  if (!hasQueuedTurnStart(thread, options)) return null;
  const messageAtMs = Date.parse(thread.latestUserMessageAt ?? "");
  if (Number.isNaN(messageAtMs)) return null;
  return messageAtMs + QUEUED_TURN_START_GRACE_MS;
}

/** The earliest `snoozedUntil` strictly after `nowMs`, in epoch ms. */
export function nextSnoozeWakeAfter(
  threads: ReadonlyArray<{ readonly snoozedUntil?: string | null }>,
  nowMs: number,
): number | null {
  let next: number | null = null;
  for (const thread of threads) {
    if (thread.snoozedUntil == null) continue;
    const wakeAtMs = Date.parse(thread.snoozedUntil);
    if (wakeAtMs > nowMs && (next === null || wakeAtMs < next)) next = wakeAtMs;
  }
  return next;
}

const NO_PRIORITY_HOLDS: ThreadPriorityHolds = new Map();

export const THREAD_LIST_V2_SETTLED_INITIAL_COUNT = 10;
export const THREAD_LIST_V2_SETTLED_PAGE_COUNT = 25;

export const PROJECT_THREAD_PAGE_COUNT = 20;

export function threadListV2ShowMoreAccessibilityLabel(hiddenCount: number, gt?: SafeGTFn): string {
  if (gt) return gt("Show {count} more", { count: Math.min(hiddenCount, PROJECT_THREAD_PAGE_COUNT) });
  // Legacy settled-only lists use their original page size.
  const count = Math.min(hiddenCount, THREAD_LIST_V2_SETTLED_PAGE_COUNT);
  return `Show ${count} more settled ${count === 1 ? "thread" : "threads"}`;
}

/** The server marks unread only after a completed run, and only a recorded visit makes a thread read. */
export function canMarkThreadUnread(
  thread: Pick<
    EnvironmentThreadShell,
    "latestRun" | "lastVisitedAt" | "notificationCompletedAt" | "markedUnreadCompletionAt"
  >,
): boolean {
  return (
    Boolean(thread.lastVisitedAt) &&
    thread.latestRun?.completedAt != null &&
    !threadHasUnseenCompletion(thread)
  );
}

function parseTimestampMs(isoDate: string): number {
  const parsed = Date.parse(isoDate);
  return Number.isNaN(parsed) ? 0 : parsed;
}

/** The launcher row a thread folds under, keyed as foldLaunchedThreads keys it; null when it keeps its own row. */
function launcherKeyOf(thread: EnvironmentThreadShell): string | null {
  const launcher = thread.source.launchedBy;
  if (launcher === undefined || !foldsUnderLauncherRow(thread)) return null;
  return `${launcher.environmentId ?? thread.environmentId}:${launcher.threadId}`;
}

/**
 * The keys of threads outside the list's machine or project scope that fold under a launcher the scope lists,
 * nested launches included: a coordinator here keeps the threads it launched on other machines in its group.
 */
function launchedThreadsOfListed(
  candidates: readonly EnvironmentThreadShell[],
  scoped: readonly EnvironmentThreadShell[],
): ReadonlySet<string> {
  const keyOf = (thread: EnvironmentThreadShell) => `${thread.environmentId}:${thread.id}`;
  const listed = new Set(scoped.map(keyOf));
  const joined = new Set<string>();
  let pending = candidates.filter((thread) => !listed.has(keyOf(thread)) && launcherKeyOf(thread) !== null);
  for (let grew = true; grew && pending.length > 0; ) {
    grew = false;
    const rest: EnvironmentThreadShell[] = [];
    for (const thread of pending) {
      const launcher = launcherKeyOf(thread);
      if (launcher !== null && listed.has(launcher)) {
        listed.add(keyOf(thread));
        joined.add(keyOf(thread));
        grew = true;
      } else rest.push(thread);
    }
    pending = rest;
  }
  return joined;
}

function sortThreadsForListV2<
  T extends {
    readonly id: string;
    readonly createdAt: string;
    readonly unsettledAt?: string | null | undefined;
    readonly latestUserMessageAt?: string | null | undefined;
    readonly latestUserAuthoredMessageAt?: string | null | undefined;
    readonly activeOrderKey?: string | null | undefined;
    readonly environmentId?: string | undefined;
  },
>(threads: readonly T[], preserveRustCardOrder = false): T[] {
  // Preserve manual `activeOrderKey` ordering whenever any active thread carries one; only skip
  // the O(N log N) JS sort for chronological pages already ordered by Rust `query_cards`.
  if (preserveRustCardOrder && threads.every((thread) => thread.activeOrderKey == null)) {
    return [...threads];
  }
  return sortActiveThreadsByOrderKey(threads);
}

export function getThreadListV2OrderedSection(input: {
  readonly threads: readonly EnvironmentThreadShell[];
  readonly section: "pinned" | "active";
  readonly pendingOrder?: PendingThreadOrder | null;
  readonly now: string;
  readonly settlementEnvironmentIds?: ReadonlySet<EnvironmentId>;
  readonly snoozeEnvironmentIds?: ReadonlySet<EnvironmentId>;
  readonly queuedThreadKeys?: ReadonlySet<string>;
  /** GOAT Bot's observation threads, by `environmentId:threadId`; they get no row. */
  readonly hiddenBotThreadKeys?: ReadonlySet<string>;
  /** Folded and lifted rows (threadListV2ReorderExcludedKeys); they are not ordered here. */
  readonly excludedThreadKeys?: ReadonlySet<string>;
}): EnvironmentThreadShell[] {
  const queuedThreadKeys = input.queuedThreadKeys?.size ? input.queuedThreadKeys : undefined;
  const threads = input.threads.filter((thread) => {
    if (
      thread.archivedAt !== null ||
      (thread.lineage.relationshipToParent === "subagent" && thread.source.botWorkKind !== "coding") ||
      isSideChatThread(thread) ||
      input.hiddenBotThreadKeys?.has(`${thread.environmentId}:${thread.id}`) === true ||
      input.excludedThreadKeys?.has(`${thread.environmentId}:${thread.id}`) === true
    )
      return false;
    if (
      (input.settlementEnvironmentIds?.has(thread.environmentId) ?? true) &&
      thread.settledOverride === "settled" &&
      queuedThreadKeys?.has(`${thread.environmentId}:${thread.id}`) !== true
    ) {
      return false;
    }
    if (
      (input.snoozeEnvironmentIds?.has(thread.environmentId) ?? true) &&
      effectiveSnoozed(thread, { now: input.now })
    ) {
      return false;
    }
    return (thread.pinnedAt != null) === (input.section === "pinned");
  });
  const ordered =
    input.section === "pinned"
      ? sortPinnedThreadsByOrderKey(threads)
      : sortActiveThreadsByOrderKey(threads);
  const pending =
    input.pendingOrder?.section === input.section
      ? reconcilePendingThreadOrder(input.pendingOrder, ordered)
      : null;
  return applyPendingThreadOrder(ordered, input.section, pending);
}

export interface ThreadListV2Layout {
  readonly items: ThreadListV2Item[];
  /** Items at the start of `items` that sit in Priority, launch children included. */
  readonly priorityCount: number;
  /** Priority's rows in order; null while searching, which lists matches without sections. */
  readonly priorityThreads: ReadonlyArray<EnvironmentThreadShell> | null;
  readonly priorityFoldedUnseen: ReadonlyArray<ThreadListV2FoldedUnseen>;
  /** Launch group lines and "+N more", each after the row it follows, in order. */
  readonly launchMarkers?: readonly ThreadListV2LaunchMarker[];
  /** Count of children per launcher row key that unfolded into top-level roots (e.g. snoozed/settled launcher). */
  readonly unfoldedCountByLauncher?: ReadonlyMap<string, number>;
  readonly projectWindow?: Pick<ReturnType<typeof projectThreadWindow>, "hiddenIdle" | "loaded" | "idleCount">;
  readonly hiddenSettledCount: number;
  /** The settled rows the shelf may list, before its visible limit. */
  readonly listedSettledThreads: ReadonlyArray<EnvironmentThreadShell>;
  readonly workingCount: number;
  readonly workingShelfHeaderIndex: number | null;
  readonly snoozedCount: number;
  readonly snoozedShelfHeaderIndex: number | null;
  readonly settledCount: number;
  readonly settledShelfHeaderIndex: number | null;
  /** Arm a timeout here to repartition at snooze expiry rather than the next minute tick. */
  readonly nextSnoozeWakeAt: string | null;
  /** Threads listed only because their messages match the search. */
  readonly contentOnlyThreadKeys: ReadonlySet<string>;
  /** Groups above the selected thread to expand and remember, as opening a folded thread does. */
  readonly launchRevealKeys: readonly string[];
  /** Groups above the selected thread, whose collapse lasts while it stays selected. */
  readonly launchRouteAncestorKeys: readonly string[];
}

export {
  buildThreadListV2ListItems,
  isThreadListV2ListItem,
  threadListV2ListItemsAreEqual,
  type ThreadListV2LaunchGroupListItem,
  type ThreadListV2LaunchMoreListItem,
  type ThreadListV2ListItem,
  type ThreadListV2PendingListItem,
  type ThreadListV2PriorityHeaderListItem,
  type ThreadListV2SettledShelfListItem,
  type ThreadListV2SnoozedShelfListItem,
  type ThreadListV2ThreadListItem,
  type ThreadListV2ThreadsHeaderListItem,
  type ThreadListV2WorkingShelfListItem,
} from "./threadListV2ListItems";

// Immutable shells and field-only sorting make element-identical inputs produce identical output.
let lastSettledInput: ReadonlyArray<EnvironmentThreadShell> = [];
let lastSettledOutput: ReadonlyArray<EnvironmentThreadShell> = [];

function sortSettledThreadsReusingLast(
  settled: ReadonlyArray<EnvironmentThreadShell>,
): ReadonlyArray<EnvironmentThreadShell> {
  if (settled.length === lastSettledInput.length) {
    let same = true;
    for (let index = 0; index < settled.length; index += 1) {
      if (settled[index] !== lastSettledInput[index]) {
        same = false;
        break;
      }
    }
    if (same) return lastSettledOutput;
  }
  lastSettledInput = settled;
  lastSettledOutput = sortSettledThreads(settled);
  return lastSettledOutput;
}

export function buildThreadListV2Items(input: {
  readonly pendingOrder?: PendingThreadOrder | null;
  readonly threads: ReadonlyArray<EnvironmentThreadShell>;
  readonly environmentId: EnvironmentId | null;
  readonly projectRefs?: ReadonlyArray<{
    readonly environmentId: EnvironmentId;
    readonly projectId: ProjectId;
  }> | null;
  readonly searchQuery: string;
  readonly matchedThreadKeys?: ReadonlySet<string>;
  readonly settlementEnvironmentIds?: ReadonlySet<EnvironmentId>;
  readonly snoozeEnvironmentIds?: ReadonlySet<EnvironmentId>;
  readonly settledLimit?: number;
  /** Home applies the same limit to idle and settled roots together. */
  readonly pageProjectThreads?: boolean | undefined;
  readonly now: string;
  readonly workingShelfEnabled?: boolean;
  readonly workingShelfExpanded?: boolean;
  readonly isWorking?: (thread: EnvironmentThreadShell) => boolean;
  readonly inboxReturnAt?: (thread: EnvironmentThreadShell) => number | undefined;
  readonly snoozedShelfExpanded?: boolean;
  readonly settledShelfExpanded?: boolean;
  readonly selectedThreadKey?: string | null;
  readonly queuedThreadKeys?: ReadonlySet<string>;
  /** Whether the shelf may list a settled row yet; older settled rows load in pages. */
  readonly isListedSettled?: (thread: EnvironmentThreadShell) => boolean;
  /** Settled threads in scope that are not local (older settled threads not loaded). */
  readonly unloadedSettledCount?: number;
  /** GOAT Bot's observation threads, by `environmentId:threadId`; search still finds them. */
  readonly hiddenBotThreadKeys?: ReadonlySet<string>;
  /** Subagent rows, so work a subagent launched folds under the row that owns it. */
  readonly launchOwners?: ReadonlyArray<LaunchSubagentRow>;
  /** Expansion of launch groups; groups stay collapsed without it. */
  readonly launchGroups?: ThreadListV2LaunchGroupState;
  /** Per launcher row key, the quiet launched threads the host counted but has not sent. */
  readonly launchUnsent?: ReadonlyMap<string, number>;
  /** Per launcher row key, total launched count reported by host launch_pages (prevents double-counting with SQLite). */
  readonly launchHostTotal?: ReadonlyMap<string, number>;
  /** Per launcher row key, whether the host pager supports cross-machine launch rollups (`launch_pages/2`). */
  readonly launchHostCrossMachine?: ReadonlyMap<string, boolean>;
  /** Per launcher row key, O(launchers) SQLite child counts and lift summary. */
  readonly launcherRollup?: ReadonlyMap<string, RustLauncherCardSummary> | null;
  /** Lazily-loaded children for currently-expanded launcher groups (25-row SQLite paging). */
  readonly expandedLauncherChildren?: ReadonlyArray<EnvironmentThreadShell>;
  /** Rows every reorder path leaves out (threadListV2ReorderExcludedKeys). */
  readonly reorderExcludedKeys?: ReadonlySet<string>;
  /** Rows Priority showed last, kept there once read until Clear read releases them. */
  readonly priorityHolds?: ThreadPriorityHolds;
  readonly priorityReleases?: ReadonlySet<string>;
  /** True when `threads` are already paged and sorted by Rust `query_cards` (skips O(N log N) JS re-sort). */
  readonly preserveRustCardOrder?: boolean;
  /**
   * Paged, filtered, and FTS5-searched result from Rust `CardIndexes` / `query_cards`. When present,
   * thread-list filtering, search, and chronological ordering run strictly in O(page) without scanning
   * the full `threads` array; JS full-array scanning is kept only as a fallback when native Rust is absent.
   */
  readonly rustCardQuery?: RustThreadListQueryPage | null;
  /** Optional O(1) lookup map keyed by `threadSearchMatchKey({ environmentId, threadId })` for content-only search hits and pinned/held/queued exemptions. */
  readonly threadByKey?: ReadonlyMap<string, EnvironmentThreadShell>;
}): ThreadListV2Layout {
  const now = input.now;
  const rustQuery = input.rustCardQuery ?? null;
  const useRustPage = rustQuery !== null && rustQuery.scopeFiltered;
  const effectiveLauncherRollup =
    input.launcherRollup !== undefined ? input.launcherRollup : (rustQuery?.launcherRollup ?? null);
  const lifecycle = {
    now,
    settlementEnvironmentIds: input.settlementEnvironmentIds,
    snoozeEnvironmentIds: input.snoozeEnvironmentIds,
    queuedThreadKeys: input.queuedThreadKeys,
  };
  // Rows this list holds in Priority are out of the move planner's order, so out of this one too.
  const heldKeys = [...(input.priorityHolds?.keys() ?? [])].filter(
    (key) => input.priorityReleases?.has(key) !== true,
  );
  const pending =
    input.pendingOrder == null
      ? null
      : reconcilePendingThreadOrder(
          input.pendingOrder,
          getThreadListV2OrderedSection({
            ...input,
            ...(useRustPage ? { threads: rustQuery.pageThreads } : {}),
            section: input.pendingOrder.section,
            pendingOrder: null,
            excludedThreadKeys:
              heldKeys.length === 0
                ? input.reorderExcludedKeys
                : new Set([...(input.reorderExcludedKeys ?? []), ...heldKeys]),
          }),
        );
  const query = foldSearchQuery(input.searchQuery);
  const nowMs = Date.parse(now);
  const projectKeys = input.projectRefs
    ? new Set(input.projectRefs.map((ref) => `${ref.environmentId}:${ref.projectId}`))
    : null;

  const workingShelfEnabled = input.workingShelfEnabled === true;
  const priority: EnvironmentThreadShell[] = [];
  const priorityRanks = new Map<string, number>();
  const pinned: EnvironmentThreadShell[] = [];
  const active: EnvironmentThreadShell[] = [];
  const working: EnvironmentThreadShell[] = [];
  const settled: EnvironmentThreadShell[] = [];
  const snoozed: EnvironmentThreadShell[] = [];
  let nextSnoozeWakeAt: string | null = null;
  const queuedThreadKeys = input.queuedThreadKeys?.size ? input.queuedThreadKeys : undefined;
  const hiddenBotThreadKeys = query.length > 0 ? undefined : input.hiddenBotThreadKeys;
  const listable = (thread: EnvironmentThreadShell) =>
    thread.archivedAt === null &&
    (thread.lineage.relationshipToParent !== "subagent" || thread.source.botWorkKind === "coding") &&
    !isSideChatThread(thread) &&
    hiddenBotThreadKeys?.has(`${thread.environmentId}:${thread.id}`) !== true;
  const inScope = (thread: EnvironmentThreadShell) =>
    listable(thread) &&
    (input.environmentId === null || threadMachineKey(thread) === input.environmentId) &&
    (projectKeys === null ||
      projectKeys.has(`${thread.environmentId}:${thread.projectId}`) ||
      (query.length === 0 &&
        (isActiveThreadWork(thread) ||
          queuedThreadKeys?.has(`${thread.environmentId}:${thread.id}`) === true)));

  let scopedThreads: EnvironmentThreadShell[];
  let rustTitleCandidates: EnvironmentThreadShell[] | null = null;
  if (useRustPage) {
    // O(page): Rust `query_cards` + FTS5 narrowed the fleet; enforce `inScope` on ONLY this O(page)
    // slice and resolve held/selected/queued/content-only exemptions in O(1) via `threadByKey`.
    const rustListed = rustQuery.pageThreads.filter(inScope);
    scopedThreads = [...rustListed];
    const seen = new Set(
      scopedThreads.map((thread) =>
        threadSearchMatchKey({ environmentId: thread.environmentId, threadId: thread.id }),
      ),
    );
    const lookupByColonKey = (colonKey: string): EnvironmentThreadShell | undefined => {
      if (input.threadByKey === undefined) return undefined;
      const direct = input.threadByKey.get(colonKey);
      if (direct !== undefined) return direct;
      const sep = colonKey.indexOf(":");
      if (sep <= 0) return undefined;
      return input.threadByKey.get(
        threadSearchMatchKey({
          environmentId: colonKey.slice(0, sep) as EnvironmentId,
          threadId: colonKey.slice(sep + 1) as ThreadId,
        }),
      );
    };
    const addExemption = (thread: EnvironmentThreadShell | undefined) => {
      if (thread === undefined || !inScope(thread)) return;
      const mk = threadSearchMatchKey({ environmentId: thread.environmentId, threadId: thread.id });
      if (seen.has(mk)) return;
      seen.add(mk);
      scopedThreads.push(thread);
    };

    if (query.length === 0 && input.threadByKey !== undefined) {
      if (input.priorityHolds !== undefined) {
        for (const heldKey of input.priorityHolds.keys()) {
          if (input.priorityReleases?.has(heldKey) !== true) {
            addExemption(lookupByColonKey(heldKey));
          }
        }
      }
      if (input.selectedThreadKey != null) {
        let cursorKey: string | null = input.selectedThreadKey;
        const visitedRoute = new Set<string>();
        for (let depth = 0; depth < 16 && cursorKey !== null && !visitedRoute.has(cursorKey); depth += 1) {
          visitedRoute.add(cursorKey);
          const routeThread = lookupByColonKey(cursorKey);
          if (routeThread === undefined) break;
          addExemption(routeThread);
          cursorKey = launcherKeyOf(routeThread);
        }
      }
      if (queuedThreadKeys !== undefined) {
        for (const qk of queuedThreadKeys) {
          addExemption(lookupByColonKey(qk));
        }
      }
    }

    if (query.length > 0 && rustQuery.searchFiltered) {
      rustTitleCandidates = rustListed;
      if (input.matchedThreadKeys && input.matchedThreadKeys.size > 0 && input.threadByKey) {
        for (const matchKey of input.matchedThreadKeys) {
          if (seen.has(matchKey)) continue;
          const contentThread = input.threadByKey.get(matchKey);
          if (contentThread !== undefined && inScope(contentThread)) {
            seen.add(matchKey);
            scopedThreads.push(contentThread);
          }
        }
      }
    }
  } else {
    scopedThreads = input.threads.filter(inScope);
  }
  // Launched threads go where their launcher's row goes: a coordinator on this machine folds the threads it launched
  // on other machines (another machine key) or in another folder, so its group counts every child and every running one.
  let launchedJoins = new Set<string>();
  let listedThreads: EnvironmentThreadShell[] = scopedThreads;
  if (query.length === 0 && useRustPage) {
    const listedKeys = new Set(scopedThreads.map((t) => `${t.environmentId}:${t.id}`));
    const joinedThreads: EnvironmentThreadShell[] = [];

    // Merge lazily-loaded children for currently-expanded launcher groups (25 at a time from SQLite).
    if (input.expandedLauncherChildren && input.expandedLauncherChildren.length > 0) {
      for (const child of input.expandedLauncherChildren) {
        if (!listable(child)) continue;
        const childKey = `${child.environmentId}:${child.id}`;
        if (listedKeys.has(childKey)) continue;
        listedKeys.add(childKey);
        if (!inScope(child)) launchedJoins.add(childKey);
        joinedThreads.push(child);
      }
    }

    if (effectiveLauncherRollup === null) {
      // Legacy v2 native binary (no O(launchers) SQLite rollup): preserve existing cross-scope BFS join.
      if (input.environmentId !== null || projectKeys !== null) {
        const childrenIndex =
          input.threadByKey !== undefined ? getLaunchChildrenByLauncherKey(input.threadByKey) : null;
        if (childrenIndex !== null && childrenIndex.size > 0) {
          const queue = [...listedKeys];
          for (let i = 0; i < queue.length; i += 1) {
            const children = childrenIndex.get(queue[i]!);
            if (children === undefined) continue;
            for (const child of children) {
              if (!listable(child) || !foldsUnderLauncherRow(child)) continue;
              const childKey = `${child.environmentId}:${child.id}`;
              if (listedKeys.has(childKey)) continue;
              listedKeys.add(childKey);
              launchedJoins.add(childKey);
              joinedThreads.push(child);
              queue.push(childKey);
            }
          }
        }
      }
    } else if (
      input.expandedLauncherChildren === undefined &&
      input.launchGroups !== undefined &&
      input.threadByKey !== undefined
    ) {
      // V3 direct-call fallback: when `expandedLauncherChildren` wasn't passed externally, pull
      // ONLY explicitly-expanded launcher groups (capped to their page limit, ZERO collapsed loads!).
      const childrenIndex = getLaunchChildrenByLauncherKey(input.threadByKey);
      if (childrenIndex !== null && childrenIndex.size > 0) {
        const expandedKeys = Object.entries(input.launchGroups.expanded)
          .filter(([k, open]) => open === true && !input.launchGroups?.routeCollapsed.has(k))
          .map(([k]) => k);
        for (const parentKey of expandedKeys) {
          if (!listedKeys.has(parentKey)) continue;
          const children = childrenIndex.get(parentKey);
          if (children === undefined) continue;
          const cap = input.launchGroups.limits?.get(parentKey) ?? THREAD_LIST_V2_LAUNCH_PAGE;
          let added = 0;
          for (const child of children) {
            if (added >= cap) break;
            if (!listable(child) || !foldsUnderLauncherRow(child)) continue;
            const childKey = `${child.environmentId}:${child.id}`;
            if (listedKeys.has(childKey)) continue;
            listedKeys.add(childKey);
            if (!inScope(child)) launchedJoins.add(childKey);
            joinedThreads.push(child);
            added += 1;
          }
        }
      }
    }

    if (joinedThreads.length > 0) {
      listedThreads = [...scopedThreads, ...joinedThreads];
    }
  } else if (query.length === 0 && (input.environmentId !== null || projectKeys !== null)) {
    launchedJoins = new Set(
      launchedThreadsOfListed(input.threads.filter(listable), scopedThreads),
    );
    if (launchedJoins.size > 0) {
      listedThreads = [
        ...scopedThreads,
        ...input.threads.filter((thread) =>
          launchedJoins.has(`${thread.environmentId}:${thread.id}`),
        ),
      ];
    }
  }
  // The same matches as the command palette, typo fallback included. Only
  // listed threads are ranked: a hidden exact match must not turn typos off.
  // When Rust FTS5 narrowed the fleet to `rustTitleCandidates` (O(page)), rank ONLY that O(page)
  // slice so exact-match precedence is preserved without scanning all 10,000 threads.
  const rankedMatches =
    query.length > 0
      ? (() => {
          const candidates = rustTitleCandidates ?? listedThreads;
          const ranked = rankSearchItems(candidates, (thread, options) =>
            scoreThreadSearch(query, threadSearchSubject(thread, null), nowMs, {
              ...options,
              picks: false,
            }),
          ).map(({ item }) => item);
          if (rustTitleCandidates !== null && ranked.length === 0 && rustTitleCandidates.length > 0) {
            return rustTitleCandidates;
          }
          return ranked;
        })()
      : null;
  const matchingThreads = rankedMatches === null ? null : new Set(rankedMatches);
  // Threads listed only because their messages match; only their rows show
  // the message and open at it.
  const contentOnlyThreadKeys = new Set<string>();
  // Searching lists matches flat; otherwise launched threads fold under their launcher's row.
  const fold =
    rankedMatches === null
      ? foldThreadListV2({ listed: listedThreads, owners: input.launchOwners ?? [], lifecycle })
      : null;
  for (const thread of listedThreads) {
    if (thread.snoozedUntil == null || !threadListV2Snoozed(thread, lifecycle)) continue;
    if (
      nextSnoozeWakeAt === null ||
      parseTimestampMs(thread.snoozedUntil) < parseTimestampMs(nextSnoozeWakeAt)
    ) {
      nextSnoozeWakeAt = thread.snoozedUntil;
    }
  }
  // A thread listed only for its launcher shows under it; it never takes a row of its own in this scope.
  const rootThreads =
    fold === null
      ? listedThreads
      : launchedJoins.size === 0
        ? fold.roots
        : fold.roots.filter((thread) => !launchedJoins.has(`${thread.environmentId}:${thread.id}`));
  const unfoldedByLauncher = new Map<
    string,
    { readonly total: number; readonly running: number; readonly attention: number }
  >();
  if (fold !== null) {
    for (const root of fold.roots) {
      const lk = launcherKeyOf(root);
      if (lk === null) continue;
      const state = fold.stateByKey.get(`${root.environmentId}:${root.id}`) ?? "finished";
      const prev = unfoldedByLauncher.get(lk) ?? { total: 0, running: 0, attention: 0 };
      unfoldedByLauncher.set(lk, {
        total: prev.total + 1,
        running: prev.running + (state === "working" ? 1 : 0),
        attention: prev.attention + (state === "attention" ? 1 : 0),
      });
    }
  }

  const effectiveLiftFor = (thread: EnvironmentThreadShell): LaunchLift | null => {
    const key = `${thread.environmentId}:${thread.id}`;
    const foldLift = fold?.liftByKey.get(key) ?? null;
    if (fold === null || effectiveLauncherRollup === null) return foldLift;
    const rollupLift = resolveLauncherRollupLift({
      thread,
      rollup: effectiveLauncherRollup.get(key),
      unfolded: unfoldedByLauncher.get(key),
      lifecycle,
    });
    return moreUrgentLaunchLift(foldLift, rollupLift);
  };

  for (const thread of rootThreads) {
    if (matchingThreads !== null && !matchingThreads.has(thread)) {
      const key = threadSearchMatchKey({
        environmentId: thread.environmentId,
        threadId: thread.id,
      });
      if (input.matchedThreadKeys?.has(key) !== true) continue;
      contentOnlyThreadKeys.add(key);
    }
    const key = `${thread.environmentId}:${thread.id}`;
    const effectiveLift = effectiveLiftFor(thread);
    const rank = holdThreadPriorityRank({
      rank: threadListV2PriorityRank(thread, effectiveLift ?? undefined, lifecycle),
      key,
      settledOverride: thread.settledOverride,
      holds: input.priorityHolds ?? NO_PRIORITY_HOLDS,
      released: input.priorityReleases?.has(key) === true,
    });
    if (rank !== null) priorityRanks.set(key, rank);
    const section = resolveThreadListSection({
      snoozed: threadListV2Snoozed(thread, lifecycle),
      settled: threadListV2Settled(thread, lifecycle),
      pinned: thread.pinnedAt != null,
      priority: rank !== null,
    });
    // Web's Working shelf takes only inbox rows; running work ranks into Priority first.
    if (section === "active" && workingShelfEnabled && (input.isWorking ?? isThreadWorking)(thread))
      working.push(thread);
    else ({ priority, pinned, active, snoozed, settled } as const)[section].push(thread);
  }

  if (rankedMatches !== null) {
    // Searching lists every match by rank across shelves, as the palette and
    // the web sidebar do, then threads listed for their messages in the
    // server's order. Each row keeps its shelf's look.
    const slim = new Set([...snoozed, ...settled]);
    const snoozedThreads = new Set(snoozed);
    const pinnedThreads = new Set(pinned);
    const priorityThreads = new Set(priority);
    const threadByKey = new Map(
      listedThreads.map((thread) => [
        threadSearchMatchKey({ environmentId: thread.environmentId, threadId: thread.id }),
        thread,
      ]),
    );
    const contentOnly = [...(input.matchedThreadKeys ?? [])].flatMap((key) => {
      const thread = contentOnlyThreadKeys.has(key) ? threadByKey.get(key) : undefined;
      return thread ? [thread] : [];
    });
    const results = [...rankedMatches, ...contentOnly];
    return {
      items: results.map((thread, index) => ({
        thread,
        variant: slim.has(thread) ? "slim" : "card",
        snoozed: snoozedThreads.has(thread),
        pinned:
          pinnedThreads.has(thread) || (priorityThreads.has(thread) && thread.pinnedAt != null),
        wokeAt: slim.has(thread) ? null : resolveThreadListV2WokeAt(thread, { now }),
        isLast: index === results.length - 1,
      })),
      priorityCount: 0,
      priorityThreads: null,
      priorityFoldedUnseen: [],
      hiddenSettledCount: 0,
      listedSettledThreads: [],
      workingCount: 0,
      workingShelfHeaderIndex: null,
      snoozedCount: 0,
      snoozedShelfHeaderIndex: null,
      settledCount: 0,
      settledShelfHeaderIndex: null,
      nextSnoozeWakeAt,
      contentOnlyThreadKeys,
      launchRevealKeys: [],
      launchRouteAncestorKeys: [],
    };
  }

  const orderedActive = workingShelfEnabled
    ? sortInboxThreadsByReturn(active, input.inboxReturnAt)
    : applyPendingThreadOrder(
        sortThreadsForListV2(active, input.preserveRustCardOrder === true),
        "active",
        pending,
      );
  const orderedWorking = sortWorkingThreadsBySend(working);
  const orderedSnoozed = [...snoozed].sort(
    (left, right) =>
      parseTimestampMs(left.snoozedUntil ?? "") - parseTimestampMs(right.snoozedUntil ?? ""),
  );
  const selectedThreadKey = input.selectedThreadKey ?? null;
  // A selected folded thread shows through the top-level row that holds it.
  const selectedRowKey = fold === null ? selectedThreadKey : launchRootKey(fold, selectedThreadKey);
  const isSelectedRow = (thread: EnvironmentThreadShell) =>
    `${thread.environmentId}:${thread.id}` === selectedRowKey;
  const visibleWorking =
    input.workingShelfExpanded === true ? orderedWorking : orderedWorking.filter(isSelectedRow);
  const visibleSnoozed =
    input.snoozedShelfExpanded === true ? orderedSnoozed : orderedSnoozed.filter(isSelectedRow);
  const orderedSettled = sortSettledThreadsReusingLast(settled);
  const isListedSettled = input.isListedSettled;
  // A settled launcher is listed once it or anything folded under it has loaded.
  const listedWithFolded = (thread: EnvironmentThreadShell): boolean =>
    isListedSettled === undefined ||
    isListedSettled(thread) ||
    (fold?.childrenByParentKey.get(`${thread.environmentId}:${thread.id}`) ?? []).some(
      listedWithFolded,
    );
  const listedSettled =
    isListedSettled === undefined ? orderedSettled : orderedSettled.filter(listedWithFolded);
  const settledTotal = orderedSettled.length + (input.unloadedSettledCount ?? 0);
  const settledLimit = input.settledLimit ?? Number.POSITIVE_INFINITY;
  const familyKeys: ReadonlyMap<string, unknown> | undefined =
    fold === null && effectiveLauncherRollup === null && input.launchUnsent === undefined
      ? undefined
      : (() => {
          const map = new Map<string, unknown>();
          if (fold !== null) {
            for (const [k, v] of fold.childrenByParentKey) map.set(k, v);
          }
          if (effectiveLauncherRollup !== null) {
            for (const [k, rollup] of effectiveLauncherRollup) {
              if (rollup.totalCards - (unfoldedByLauncher.get(k)?.total ?? 0) > 0) {
                map.set(k, true);
              }
            }
          }
          if (input.launchUnsent !== undefined) {
            for (const [k, count] of input.launchUnsent) {
              if (count > 0) map.set(k, true);
            }
          }
          return map;
        })();
  const projectWindow = input.pageProjectThreads
    ? projectThreadWindow({
        unread: priority.filter(thread => priorityRanks.get(`${thread.environmentId}:${thread.id}`) === 2),
        active: orderedActive,
        settled: listedSettled,
        expanded: input.settledShelfExpanded !== false,
        limit: settledLimit,
        selected: isSelectedRow,
        queued: queuedThreadKeys,
        families: familyKeys,
      })
    : null;
  const limitedSettled = projectWindow?.settled ??
    (listedSettled.length > settledLimit ? listedSettled.slice(0, settledLimit) : listedSettled);
  const selectedSettled =
    selectedRowKey === null || limitedSettled.some(isSelectedRow)
      ? undefined
      : orderedSettled.find(isSelectedRow);
  const pagedSettled =
    selectedSettled === undefined ? limitedSettled : [...limitedSettled, selectedSettled];
  const visibleSettled =
    input.settledShelfExpanded !== false ? pagedSettled : pagedSettled.filter(isSelectedRow);

  const groups = input.launchGroups;
  const routeAncestorKeys =
    fold === null || selectedThreadKey === null ? [] : launchAncestorKeys(fold, selectedThreadKey);
  const isExpanded = (parentKey: string) =>
    routeAncestorKeys.includes(parentKey)
      ? groups?.routeCollapsed.has(parentKey) !== true
      : groups?.expanded[parentKey] === true;
  const childItem = (
    thread: EnvironmentThreadShell,
    depth: number,
    parent: ThreadListV2Item,
  ): ThreadListV2Item => {
    const childSnoozed = threadListV2Snoozed(thread, lifecycle);
    const slim =
      childSnoozed || (threadListV2Settled(thread, lifecycle) && parent.variant === "slim");
    return {
      thread,
      variant: slim ? "slim" : "card",
      snoozed: childSnoozed,
      pinned: false,
      wokeAt: slim ? null : resolveThreadListV2WokeAt(thread, { now }),
      isLast: false,
      depth,
      lift: effectiveLiftFor(thread),
    };
  };
  const items: ThreadListV2Item[] = [];
  const launchMarkers: ThreadListV2LaunchMarker[] = [];
  const push = (item: Omit<ThreadListV2Item, "isLast" | "depth" | "lift">) => {
    const lift = effectiveLiftFor(item.thread);
    const entry: ThreadListV2Item = { ...item, isLast: false, depth: 0, lift };
    if (fold === null) items.push(entry);
    else
      appendWithLaunchChildren(items, launchMarkers, entry, {
        fold,
        isExpanded,
        limit: (parentKey) => groups?.limits?.get(parentKey) ?? THREAD_LIST_V2_LAUNCH_PAGE,
        unsent: (parentKey) => input.launchUnsent?.get(parentKey) ?? 0,
        hostTotal: (parentKey) => input.launchHostTotal?.get(parentKey),
        hostCrossMachine: (parentKey) => input.launchHostCrossMachine?.get(parentKey),
        rollup: (parentKey) => effectiveLauncherRollup?.get(parentKey),
        unfoldedSummary: (parentKey) => unfoldedByLauncher.get(parentKey),
        routeKeys: new Set(
          selectedThreadKey === null ? [] : [selectedThreadKey, ...routeAncestorKeys],
        ),
        childItem,
      });
  };
  const card = (thread: EnvironmentThreadShell, pinnedRow: boolean) =>
    push({
      thread,
      variant: "card",
      snoozed: false,
      pinned: pinnedRow,
      wokeAt: resolveThreadListV2WokeAt(thread, { now }),
    });
  const priorityKey = (thread: EnvironmentThreadShell) => `${thread.environmentId}:${thread.id}`;
  const orderedPriority = sortByRankThenPrompt(
    projectWindow ? priority.filter(thread => !projectWindow.hidden.has(thread)) : priority,
    (thread) => priorityRanks.get(priorityKey(thread)) ?? 2,
    priorityKey,
  );
  for (const thread of orderedPriority) card(thread, thread.pinnedAt != null);
  const priorityCount = items.length;
  for (const thread of applyPendingThreadOrder(
    sortPinnedThreadsByOrderKey(pinned),
    "pinned",
    pending,
  )) {
    card(thread, true);
  }
  for (const thread of projectWindow?.active ?? orderedActive) card(thread, false);
  const workingShelfHeaderIndex = orderedWorking.length > 0 ? items.length : null;
  for (const thread of visibleWorking) card(thread, false);
  const snoozedShelfHeaderIndex = orderedSnoozed.length > 0 ? items.length : null;
  for (const thread of visibleSnoozed) {
    push({ thread, variant: "slim", snoozed: true, pinned: false, wokeAt: null });
  }
  const settledShelfHeaderIndex = settledTotal > 0 ? items.length : null;
  for (const thread of visibleSettled) {
    push({ thread, variant: "slim", snoozed: false, pinned: false, wokeAt: null });
  }
  const last = items.at(-1);
  if (last) {
    items[items.length - 1] = { ...last, isLast: true };
  }
  const unfoldedCountByLauncher =
    unfoldedByLauncher.size === 0
      ? undefined
      : new Map([...unfoldedByLauncher.entries()].map(([k, v]) => [k, v.total]));
  return {
    items,
    launchMarkers,
    ...(unfoldedCountByLauncher !== undefined ? { unfoldedCountByLauncher } : {}),
    priorityCount,
    priorityThreads: orderedPriority,
    priorityFoldedUnseen:
      fold === null
        ? []
        : orderedPriority.flatMap((row) =>
            foldedUnseenUnder(fold, priorityKey(row)).map((thread) => ({
              rowKey: priorityKey(row),
              thread,
            })),
          ),
    ...(projectWindow ? { projectWindow } : {}),
    hiddenSettledCount: Math.max(0, settledTotal - pagedSettled.length),
    listedSettledThreads: listedSettled,
    workingCount: orderedWorking.length,
    workingShelfHeaderIndex,
    snoozedCount: orderedSnoozed.length,
    snoozedShelfHeaderIndex,
    settledCount: settledTotal,
    settledShelfHeaderIndex,
    nextSnoozeWakeAt,
    contentOnlyThreadKeys,
    launchRevealKeys: routeAncestorKeys.filter(
      (key) => groups?.expanded[key] !== true && groups?.routeCollapsed.has(key) !== true,
    ),
    launchRouteAncestorKeys: routeAncestorKeys,
  };
}
