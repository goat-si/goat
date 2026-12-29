// GOAT 2 seam: memoized shell derivation, launch-group ordering, and incremental sort-signature caching
// for ThreadSidebarList. Keeps 300+ card / 40+ child sidebars from re-folding or re-sorting on unrelated
// UI state changes (activeThreadId, fold/group toggles) or streaming updates that do not change sort keys.
import type { EnvironmentThreadShell } from "@goat2/client/runtime/state/models";
import { isSideChatThread } from "@goat2/contracts";
import type { SidebarThreadSortOrder } from "@goat2/contracts/settings";
import { liftedPriorityRank, summarizeLaunchGroup } from "@goat2/client/runtime/state/launchFold";
import {
  holdThreadPriorityRank,
  resolveThreadListSection,
  type ThreadPriorityRank,
} from "@goat2/client/runtime/state/threadListPriority";
import { sortPinnedThreadsByOrderKey, threadLastPromptAt } from "@goat2/client/thread-sort";
import { changedCardKeys } from "../host/cardRevisions.ts";
import { cardSnoozed } from "../host/cardSnooze.ts";
import type { ThreadCard } from "../host/wire.ts";
import { registerIdleReclaimer } from "../lib/idleMemoryReclaim.ts";
import {
  buildSidebarSubagentIndex,
  sortPriorityThreadsForSidebar,
  sortThreadsForSidebar,
  type SidebarSection,
} from "../components/Sidebar.logic.ts";
import { isInSidebarProjectScope } from "../components/sidebar/projectScope.ts";
import {
  cardShell,
  isActiveBackgroundChild,
  remoteEnvironmentHuesOf,
  type Goat2SidebarCard,
} from "./cardShell.ts";
import {
  resolveLaunchDotState,
  type LaunchDotState,
} from "./Goat2SidebarLaunchGroup.tsx";
import { foldLaunchedThreadsByFamily, ownLaunchState } from "./launchFoldFamilies.ts";
import { compareSettledSidebarThreads, settledSidebarTimestamp, sortSettledSidebarThreads } from "./sidebarProjects.ts";

export interface SidebarShellsData {
  /** The cards map this was derived from. */
  readonly cards: Readonly<Record<string, Goat2SidebarCard>>;
  /** This machine's node id the shells were built with (cardShell localNodeId): another one builds them all again. */
  readonly localNodeId: string | null | undefined;
  /** Ids a card names as its launcher, parent or side-chat main thread: those cards' shells depend on other cards. */
  readonly relatedIds: ReadonlySet<string>;
  /** Root row key -> index in shells. */
  readonly indexByKey: ReadonlyMap<string, number>;
  /** What a shell can read of other cards, as of the last full build (linkedCardsOf): its per-map indexes (children, launchers)
   * are built once and answer for every card a delta takes. The whole map of that build is not kept. */
  readonly linkedCards: Readonly<Record<string, Goat2SidebarCard>>;
  /** Which derivation this is (a counter): a delta names its predecessor by it. */
  readonly generation: number;
  /** Set when this differs from the derivation previousGeneration only by plain cards changed in place (shellsDelta). It
   * holds no reference to that derivation or its cards map: through the shells cache (a WeakMap keyed by cards maps) a
   * reference would keep every earlier 10,000-card derivation alive (light check round 2, P1). */
  readonly delta?: { readonly previousGeneration: number; readonly changedKeys: ReadonlySet<string> };
  readonly cardCount: number;
  readonly shells: readonly EnvironmentThreadShell[];
  readonly subagentShells: readonly EnvironmentThreadShell[];
  readonly cardByKey: ReadonlyMap<string, Goat2SidebarCard>;
  readonly shellByKey: ReadonlyMap<string, EnvironmentThreadShell>;
  readonly allShells: readonly EnvironmentThreadShell[];
  readonly remoteHues: ReturnType<typeof remoteEnvironmentHuesOf>;
}

let shellsDataCache = new WeakMap<object, SidebarShellsData>();
let lastShellsData: SidebarShellsData | null = null;

// The next derivation is a full build; a mounted list keeps the rows it shows until then.
registerIdleReclaimer(({ reason }) => {
  if (reason !== "memory-watchdog" && reason !== "window-hidden" && globalThis.document?.visibilityState !== "hidden") return;
  shellsDataCache = new WeakMap();
  lastShellsData = null;
});

let shellsGeneration = 0;
/** Past this share of changed cards a full rebuild is as cheap. */
const MAX_DELTA_SHARE = 0.25;

/** A card whose shell depends on no other card: no launcher, parent or side-chat link, and no card links to it. */
const plainCard = (card: Goat2SidebarCard, relatedIds: ReadonlySet<string>) =>
  card.parent == null && card.launchedBy == null && card.organizedParentThreadId == null && card.sideChatOf == null && !relatedIds.has(card.id);

/**
 * The cards another card's shell reads: every card that names one (launcher, parent, organizer, side chat main), every card
 * one of them names, whichever machine holds it, and one card of each machine (a launcher is placed by the machines the map
 * holds, threadIdentity.ts resolveLauncherOwnerNode).
 */
function linkedCardsOf(cards: Readonly<Record<string, Goat2SidebarCard>>, relatedIds: ReadonlySet<string>): Record<string, Goat2SidebarCard> {
  const linked: Record<string, Goat2SidebarCard> = {};
  const machines = new Set<string>();
  for (const key in cards) {
    const card = cards[key];
    if (card === undefined) continue;
    const nodeId = card.machine?.nodeId;
    const firstOfMachine = nodeId !== undefined && !machines.has(nodeId);
    if (firstOfMachine) machines.add(nodeId);
    if (firstOfMachine || !plainCard(card, relatedIds)) linked[key] = card;
  }
  return linked;
}

/** Patched rows are folded into a new map past this share of the rows (and never below MIN_PATCH_FOLD). */
const MAX_PATCH_SHARE = 0.125;
const MIN_PATCH_FOLD = 32;

/**
 * A row map that shares its base with the derivations before it and holds only the rows changed since. Every patched key is
 * in the base, so the size and the order are the base's. It names no earlier derivation.
 */
class PatchedRows<V> implements ReadonlyMap<string, V> {
  readonly base: ReadonlyMap<string, V>;
  readonly patch: ReadonlyMap<string, V>;
  constructor(base: ReadonlyMap<string, V>, patch: ReadonlyMap<string, V>) {
    this.base = base;
    this.patch = patch;
  }
  get size() { return this.base.size; }
  has(key: string) { return this.base.has(key); }
  get(key: string) { return this.patch.has(key) ? this.patch.get(key) : this.base.get(key); }
  keys() { return this.base.keys(); }
  *entries(): Generator<[string, V], undefined> {
    for (const [key, value] of this.base) yield [key, this.patch.has(key) ? this.patch.get(key) as V : value];
    return undefined;
  }
  *values(): Generator<V, undefined> {
    for (const [, value] of this.entries()) yield value;
    return undefined;
  }
  [Symbol.iterator]() { return this.entries(); }
  forEach(run: (value: V, key: string, map: ReadonlyMap<string, V>) => void) {
    for (const [key, value] of this) run(value, key, this);
  }
}

/** rows with changes (rows it already has), without copying the ones that stay. */
function withRows<V>(rows: ReadonlyMap<string, V>, changes: ReadonlyMap<string, V>): ReadonlyMap<string, V> {
  const base = rows instanceof PatchedRows ? (rows.base as ReadonlyMap<string, V>) : rows;
  // A new patch each time: a partition still compares against the rows it came from.
  const patch = new Map<string, V>(rows instanceof PatchedRows ? rows.patch : []);
  for (const [key, value] of changes) patch.set(key, value);
  const next = new PatchedRows(base, patch);
  return patch.size > Math.max(MIN_PATCH_FOLD, base.size * MAX_PATCH_SHARE) ? new Map(next) : next;
}

const sameLaunchLink = (a: Goat2SidebarCard["launchedBy"], b: Goat2SidebarCard["launchedBy"]) =>
  a === b || (a != null && b != null && a.kind === b.kind && a.threadId === b.threadId && a.environmentId === b.environmentId &&
    a.environmentLabel === b.environmentLabel && a.threadTitle === b.threadTitle && a.via === b.via && a.workKind === b.workKind && a.runId === b.runId);

/**
 * A launcher or launched thread changed in place whose shell, and every other shell, still reads the same from the last
 * full build's map: no subagent or side chat, the same launch and organize links, a launcher keeps the title its
 * launched threads show, and a delegated thread keeps the active state and title its launcher lists as a background
 * task (cardShell.ts backgroundTasksOf). Streaming ticks of running launched threads are this case.
 */
function familyCardInPlace(card: Goat2SidebarCard, old: Goat2SidebarCard, relatedIds: ReadonlySet<string>): boolean {
  if (card.parent != null || old.parent != null || card.sideChatOf != null || old.sideChatOf != null) return false;
  if (card.organizedParentThreadId !== old.organizedParentThreadId || !sameLaunchLink(card.launchedBy, old.launchedBy)) return false;
  if (relatedIds.has(card.id) && card.title !== old.title) return false;
  if (card.launchedBy?.via === "delegate_task") {
    const active = isActiveBackgroundChild(card);
    if (active !== isActiveBackgroundChild(old) || (active && card.title !== old.title)) return false;
  }
  return true;
}

/**
 * The cards changed in place since previous (same keys, the same machine, plain cards or launch family cards whose
 * links hold, familyCardInPlace): their shells are rebuilt and every other shell, key and index is kept, so a card
 * frame costs its own cards instead of all of them (mesh-30: 10,000 cards, 500 changes a second). Anything else (a card
 * added or removed, a changed link, a subagent, a shell that appears or disappears) returns null: the full rebuild.
 */
function shellsDelta(
  previous: SidebarShellsData,
  cards: Readonly<Record<string, Goat2SidebarCard>>,
  keyOf: (thread: Pick<EnvironmentThreadShell, "environmentId" | "id">) => string,
): SidebarShellsData | null {
  const before = previous.cards;
  const changed: Goat2SidebarCard[] = [];
  const deltaKeys = changedCardKeys(
    before as Readonly<Record<string, ThreadCard>>,
    cards as Readonly<Record<string, ThreadCard>>,
  );
  if (deltaKeys !== null) {
    if (deltaKeys.length > Math.max(8, previous.cardCount * MAX_DELTA_SHARE)) return null;
    for (const k of deltaKeys) {
      const card = cards[k];
      const old = before[k];
      if (card === undefined || old === undefined) return null;
      if (card === old) continue;
      if (card.id !== old.id || card.machine?.nodeId !== old.machine?.nodeId) return null;
      if ((!plainCard(card, previous.relatedIds) || !plainCard(old, previous.relatedIds)) && !familyCardInPlace(card, old, previous.relatedIds)) return null;
      changed.push(card);
    }
  } else {
    let count = 0;
    for (const k in cards) {
      count++;
      const card = cards[k];
      const old = before[k];
      if (card === undefined || old === undefined) return null;
      if (card === old) continue;
      if (card.id !== old.id || card.machine?.nodeId !== old.machine?.nodeId) return null;
      if ((!plainCard(card, previous.relatedIds) || !plainCard(old, previous.relatedIds)) && !familyCardInPlace(card, old, previous.relatedIds)) return null;
      changed.push(card);
    }
    for (const _k in before) count--;
    if (count !== 0 || changed.length > Math.max(8, previous.cardCount * MAX_DELTA_SHARE)) return null;
  }
  const shells = [...previous.shells];
  const changedCards = new Map<string, Goat2SidebarCard>();
  const changedShells = new Map<string, EnvironmentThreadShell>();
  for (const card of changed) {
    // A plain card's shell reads no other card, and a family card's reads only what familyCardInPlace kept, so the last
    // full build's linked cards (their indexes already built) answer the same.
    const shell = cardShell(card, previous.linkedCards, previous.localNodeId);
    if (!shell || isSideChatThread(shell)) return null;
    const k = keyOf(shell);
    const index = previous.indexByKey.get(k);
    if (index === undefined) return null;
    shells[index] = shell;
    changedCards.set(k, card);
    changedShells.set(k, shell);
  }
  const cardByKey = withRows(previous.cardByKey, changedCards);
  const shellByKey = withRows(previous.shellByKey, changedShells);
  const changedKeys = new Set(changedShells.keys());
  const allShells = previous.subagentShells.length === 0 ? shells : [...shells, ...previous.subagentShells];
  return { ...previous, cards, shells, cardByKey, shellByKey, allShells, generation: ++shellsGeneration, delta: { previousGeneration: previous.generation, changedKeys } };
}

/** WeakMap-cached card -> v1 shell projection keyed by the cards map object reference; incremental from the last one.
 * localNodeId: this machine's node id (cardShell), part of the cache key. */
export function deriveSidebarShells(
  cards: Readonly<Record<string, Goat2SidebarCard>>,
  keyOf: (thread: Pick<EnvironmentThreadShell, "environmentId" | "id">) => string,
  { incremental: allowIncremental = true, localNodeId }: { readonly incremental?: boolean; readonly localNodeId?: string | null } = {},
): SidebarShellsData {
  const cached = allowIncremental ? shellsDataCache.get(cards) : undefined;
  const hit = cached?.localNodeId === localNodeId ? cached : undefined;
  if (hit !== undefined) return hit;
  const incremental = lastShellsData === null || !allowIncremental || lastShellsData.localNodeId !== localNodeId ? null : shellsDelta(lastShellsData, cards, keyOf);
  if (incremental !== null) {
    shellsDataCache.set(cards, incremental);
    lastShellsData = incremental;
    return incremental;
  }
  const cardList = Object.values(cards);
  const shells: EnvironmentThreadShell[] = [];
  const subagentShells: EnvironmentThreadShell[] = [];
  const cardByKey = new Map<string, Goat2SidebarCard>();
  const shellByKey = new Map<string, EnvironmentThreadShell>();
  const indexByKey = new Map<string, number>();
  const relatedIds = new Set<string>();
  for (const card of cardList) {
    if (card.parent) relatedIds.add(card.parent.threadId);
    if (card.launchedBy) relatedIds.add(card.launchedBy.threadId);
    if (card.organizedParentThreadId != null) relatedIds.add(card.organizedParentThreadId);
    if (card.sideChatOf) relatedIds.add(card.sideChatOf);
  }
  for (const card of cardList) {
    const shell = cardShell(card, cards, localNodeId);
    // Side chats live in their main thread's side chat tab, never as rows (v1 Sidebar.logic.ts:926, P3-T wp5b).
    if (!shell || isSideChatThread(shell)) continue;
    if (card.parent) {
      subagentShells.push(shell);
      continue;
    }
    const k = keyOf(shell);
    indexByKey.set(k, shells.length);
    shells.push(shell);
    cardByKey.set(k, card);
    shellByKey.set(k, shell);
  }
  const allShells = subagentShells.length === 0 ? shells : [...shells, ...subagentShells];
  const remoteHues = remoteEnvironmentHuesOf(cardList);
  const data: SidebarShellsData = {
    generation: ++shellsGeneration,
    cards,
    localNodeId,
    linkedCards: linkedCardsOf(cards, relatedIds),
    relatedIds,
    indexByKey,
    cardCount: cardList.length,
    shells,
    subagentShells,
    cardByKey,
    shellByKey,
    allShells,
    remoteHues,
  };
  // A forced full rebuild (incremental: false, a check) leaves the caches and the delta base alone.
  if (allowIncremental) {
    shellsDataCache.set(cards, data);
    lastShellsData = data;
  }
  return data;
}

export interface SidebarPartitionResult {
  readonly inputsKey: {
    readonly shellsData: SidebarShellsData;
    readonly projectScopeKey: string | null;
    readonly sidebarThreadSortOrder: SidebarThreadSortOrder;
    readonly releaseVersion: number;
    readonly heldUnread: ReadonlyMap<string, number>;
  };
  readonly signature: string;
  readonly now: string;
  readonly nowMs: number;
  readonly nextWakeMs: number;
  /** A folded parent can have live children outside its group until its snooze ends. */
  readonly nextFoldedWakeMs: number;
  readonly visible: readonly EnvironmentThreadShell[];
  readonly attentionByOwnerKey: ReturnType<typeof buildSidebarSubagentIndex>["attentionByOwnerKey"];
  readonly fold: ReturnType<typeof foldLaunchedThreadsByFamily<EnvironmentThreadShell>>;
  readonly dotStateByKey: ReadonlyMap<string, LaunchDotState>;
  readonly launchSummaryByParentKey: ReadonlyMap<string, SidebarLaunchSummary>;
  readonly rankOf: ReadonlyMap<string, ThreadPriorityRank>;
  readonly sectionByKey: ReadonlyMap<string, SidebarSection>;
  readonly priorityRows: readonly EnvironmentThreadShell[];
  readonly sortedPins: readonly EnvironmentThreadShell[];
  /** All non-snoozed pinned root threads (including priority-ranked pins), for views without a Priority section. */
  readonly allSortedPins: readonly EnvironmentThreadShell[];
  readonly snoozedRows: readonly EnvironmentThreadShell[];
  readonly activeRows: readonly EnvironmentThreadShell[];
  readonly threads: readonly EnvironmentThreadShell[];
  readonly settledTimestamps: ReadonlyMap<string, number>;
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

/** One visible row's part of the partition signature: everything its rank, section and sort position read. */
function signatureLine(
  thread: EnvironmentThreadShell,
  key: string,
  rowCard: Goat2SidebarCard | undefined,
  ctx: { readonly nowMs: number; readonly sortOrder: SidebarThreadSortOrder; readonly ownRank: SidebarPartitionInput["ownRank"]; readonly attention: unknown },
): string {
  const { nowMs, sortOrder: sidebarThreadSortOrder, ownRank } = ctx;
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
      ? `${rowCard?.createdAt ?? thread.createdAt}${rowCard?.updatedAt ?? thread.updatedAt}`
      : (rowCard?.updatedAt ?? thread.updatedAt)
    : "";
  const launch = launcher ? `${launcher.kind}:${launcher.via ?? ""}:${launcher.environmentId ?? ""}:${launcher.threadId}` : "";
  const organized = JSON.stringify(rowCard?.organizedParentThreadId) ?? "";
  return `${key}${organized}${r ?? ""}${threadLastPromptAt(thread)}${thread.pinnedAt ?? ""}${thread.pinOrderKey ?? ""}${thread.settledOverride ?? ""}${isSnoozed ? "1" : "0"}${thread.snoozedUntil ?? ""}${launch}${thread.runtime?.status ?? ""}${thread.hasPendingApprovals ? "1" : "0"}${thread.hasPendingUserInput ? "1" : "0"}${isFailed ? "1" : "0"}${rowCard?.unread ? "1" : "0"}${thread.pendingBackgroundTasks.length}${ctx.attention ?? ""}${settledTs}`;
}

/** One root row's rank and section, the same for the full pass and the incremental one (holds and releases included). */
function placeRoot(
  thread: EnvironmentThreadShell,
  key: string,
  ctx: Pick<SidebarPartitionInput, "holds" | "releasedKeys" | "releasingKeys" | "ownRank"> & {
    readonly cardByKey: ReadonlyMap<string, Goat2SidebarCard>;
    readonly nowMs: number;
    readonly lift: Parameters<typeof liftedPriorityRank>[1];
  },
): { readonly rank: ThreadPriorityRank | null; readonly section: SidebarSection } {
  const rowCard = ctx.cardByKey.get(key);
  const isSnoozed = rowCard !== undefined && cardSnoozed(rowCard, ctx.nowMs);
  const isPinned = thread.pinnedAt != null;
  const lifted = liftedPriorityRank(ctx.ownRank(thread), ctx.lift);
  if (lifted !== null && !ctx.releasingKeys.current.has(key)) ctx.releasedKeys.current.delete(key);
  // Pinned threads live in Pinned (above Priority), so Priority's post-read hold does not apply to them;
  // they keep only their live rank (lifted) so urgentKeys/badges stay accurate without leaking stale holds.
  const rank = isSnoozed
    ? null
    : isPinned
      ? lifted
      : holdThreadPriorityRank({
          rank: lifted,
          key,
          settledOverride: thread.settledOverride,
          holds: ctx.holds.current,
          released: ctx.releasedKeys.current.has(key),
        });
  const isSettled =
    !isPinned &&
    !isSnoozed &&
    (thread.settledOverride === "settled" || (thread.settledOverride !== "active" && rank === null));
  // Pinned renders at the very top of the web sidebar (above Priority in Activity, and isolated at
  // the top of Projects / Status / Flat), so non-snoozed pinned threads always stay in Pinned even
  // while active, running, unread, or holding a Priority rank (rankOf/urgentKeys still preserve their status).
  const section = isSnoozed
    ? "snoozed"
    : isPinned
      ? "pinned"
      : resolveThreadListSection({
          snoozed: false,
          settled: isSettled,
          pinned: false,
          priority: rank !== null,
        });
  return { rank, section };
}

const SECTIONED: ReadonlySet<SidebarSection> = new Set<SidebarSection>(["priority", "pinned", "snoozed", "active"]);

/**
 * The incremental pass (mesh-30: 10,000 cards, 500 changes a second): the cards changed threads in place (shellsDelta)
 * that kept their project scope. The launch fold and the subagent index stay; only the changed rows are placed again
 * (placeRoot), and only the sections they left or joined are rebuilt, in root order and with the same sorts as the full
 * pass, so the rows come out exactly as a full pass would order them. A launcher, launched thread or subagent owner
 * stays incremental only while its signature line is unchanged (one launched thread of a 1,344-thread launch streaming):
 * the full pass's own fast path, limited to the changed rows. Anything else returns null: the full pass.
 */
function partitionDelta(input: SidebarPartitionInput, previous: SidebarPartitionResult, changedKeys: ReadonlySet<string>): SidebarPartitionResult | null {
  const { shellsData, scopedKeys, admittedThreadKeys, holds, releasedKeys, releasingKeys, keyOf, ownRank, projectScopeKey, sidebarThreadSortOrder, releaseVersion, heldUnread = NONE_HELD } = input;
  const { shells, cardByKey, shellByKey } = shellsData;
  const before = previous.inputsKey.shellsData.shellByKey;
  let familyChanged = false;
  for (const key of changedKeys) {
    const next = shellByKey.get(key);
    const old = before.get(key);
    if (next === undefined || old === undefined) return null;
    if (
      scopedKeys !== null &&
      isInSidebarProjectScope(next, scopedKeys, admittedThreadKeys, key) !==
        isInSidebarProjectScope(old, scopedKeys, admittedThreadKeys, key)
    ) {
      return null;
    }
    // A launch family's rows (a launcher, a folded launched thread) fold together: kept only while nothing the fold,
    // ranks or sorts read changed (below), else the full pass.
    // A launched or organized thread outside its group (pinned, say) still joins one when it changes.
    const nextCard = cardByKey.get(key);
    const oldCard = previous.inputsKey.shellsData.cardByKey.get(key);
    const linked = (nextCard !== undefined && !plainCard(nextCard, shellsData.relatedIds)) || (oldCard !== undefined && !plainCard(oldCard, shellsData.relatedIds));
    if (linked || previous.fold.childrenByParentKey.has(key) || previous.fold.parentKeyByKey.has(key) || previous.fold.liftByKey.has(key) || previous.fold.unseenKeys.has(key) || previous.attentionByOwnerKey.has(key)) familyChanged = true;
  }
  const now = new Date().toISOString();
  const nowMs = Date.parse(now);
  const visible = scopedKeys === null ? shells : replaceShellsInPlace(previous.visible, shellByKey, keyOf);
  const roots = replaceShellsInPlace(previous.fold.roots, shellByKey, keyOf);
  const beforeCards = previous.inputsKey.shellsData.cardByKey;
  const line = (thread: EnvironmentThreadShell, key: string, card: Goat2SidebarCard | undefined) =>
    signatureLine(thread, key, card, { nowMs, sortOrder: sidebarThreadSortOrder, ownRank, attention: previous.attentionByOwnerKey.get(key) });
  const sortKeysKept = [...changedKeys].every((key) => {
    const next = shellByKey.get(key);
    const old = before.get(key);
    return next !== undefined && old !== undefined && line(next, key, cardByKey.get(key)) === line(old, key, beforeCards.get(key));
  });
  if (familyChanged && !sortKeysKept) return null;
  if (sortKeysKept) {
    // Nothing a rank, section or sort reads changed (a running row's streaming fields): the old rows with the new shells,
    // and the previous signature still describes them (the full pass's fast path, for the changed rows only).
    // Launched threads keep their place in their group; only the groups holding a changed thread get new arrays.
    let childrenByParentKey = previous.fold.childrenByParentKey;
    for (const key of changedKeys) {
      const parent = previous.fold.parentKeyByKey.get(key);
      const children = parent === undefined ? undefined : childrenByParentKey.get(parent);
      if (parent === undefined || children === undefined) continue;
      const replaced = replaceShellsInPlace(children, shellByKey, keyOf);
      if (replaced === children) continue;
      if (childrenByParentKey === previous.fold.childrenByParentKey) childrenByParentKey = new Map(childrenByParentKey);
      (childrenByParentKey as Map<string, readonly EnvironmentThreadShell[]>).set(parent, replaced);
    }
    const folded = familyChanged ? replaceShellsInPlace(previous.fold.folded, shellByKey, keyOf) : previous.fold.folded;
    return {
      ...previous,
      inputsKey: { shellsData, projectScopeKey, sidebarThreadSortOrder, releaseVersion, heldUnread },
      now, nowMs, visible,
      fold: roots === previous.fold.roots && childrenByParentKey === previous.fold.childrenByParentKey && folded === previous.fold.folded ? previous.fold : {
        ...previous.fold,
        roots,
        folded,
        childrenByParentKey,
      },
      priorityRows: replaceShellsInPlace(previous.priorityRows, shellByKey, keyOf),
      sortedPins: replaceShellsInPlace(previous.sortedPins, shellByKey, keyOf),
      allSortedPins: replaceShellsInPlace(previous.allSortedPins, shellByKey, keyOf),
      snoozedRows: replaceShellsInPlace(previous.snoozedRows, shellByKey, keyOf),
      activeRows: replaceShellsInPlace(previous.activeRows, shellByKey, keyOf),
      threads: replaceShellsInPlace(previous.threads, shellByKey, keyOf),
    };
  }
  const stateByKey = new Map(previous.fold.stateByKey);
  const dotStateByKey = new Map(previous.dotStateByKey);
  for (const key of changedKeys) {
    const thread = shellByKey.get(key);
    if (thread === undefined || !previous.fold.stateByKey.has(key)) continue;
    const state = ownLaunchState(thread, undefined);
    stateByKey.set(key, state);
    dotStateByKey.set(key, resolveLaunchDotState(thread, state, cardByKey.get(key)));
  }
  const fold = { ...previous.fold, roots, stateByKey };
  const rankOf = new Map(previous.rankOf);
  const sectionByKey = new Map(previous.sectionByKey);
  const touched = new Set<SidebarSection>();
  for (const key of changedKeys) {
    const oldSection = previous.sectionByKey.get(key);
    const thread = shellByKey.get(key);
    if (oldSection === undefined || thread === undefined) continue; // not a visible root before or now (scope unchanged)
    const { rank, section } = placeRoot(thread, key, { holds, releasedKeys, releasingKeys, ownRank, cardByKey, nowMs, lift: previous.attentionByOwnerKey.get(key) ?? previous.fold.liftByKey.get(key) });
    sectionByKey.set(key, section);
    if (rank !== null) rankOf.set(key, rank);
    else rankOf.delete(key);
    touched.add(oldSection);
    touched.add(section);
  }
  const rowsOf = (section: SidebarSection) => roots.filter((thread) => sectionByKey.get(keyOf(thread)) === section);
  const priorityRows = touched.has("priority") ? sortPriorityThreadsForSidebar(rowsOf("priority"), rankOf) : replaceShellsInPlace(previous.priorityRows, shellByKey, keyOf);
  if (touched.has("priority")) holds.current = new Map(priorityRows.map((thread) => [keyOf(thread), thread.settledOverride]));
  const sortedPins = touched.has("pinned") ? sortPinnedThreadsByOrderKey(rowsOf("pinned")) : replaceShellsInPlace(previous.sortedPins, shellByKey, keyOf);
  let allPinsChanged = false;
  for (const key of changedKeys) {
    const next = shellByKey.get(key);
    const old = before.get(key);
    const prevSection = previous.sectionByKey.get(key);
    const nextSection = sectionByKey.get(key);
    const wasAllPin = old?.pinnedAt != null && prevSection !== undefined && prevSection !== "snoozed";
    const isAllPin = next?.pinnedAt != null && nextSection !== undefined && nextSection !== "snoozed";
    if (
      wasAllPin !== isAllPin ||
      (isAllPin && (next?.pinOrderKey !== old?.pinOrderKey || next?.pinnedAt !== old?.pinnedAt))
    ) {
      allPinsChanged = true;
      break;
    }
  }
  const allSortedPins = allPinsChanged
    ? (() => {
        const nextAllPins = previous.allSortedPins
          .filter((thread) => !changedKeys.has(keyOf(thread)))
          .map((thread) => shellByKey.get(keyOf(thread)) ?? thread);
        for (const key of changedKeys) {
          const thread = shellByKey.get(key);
          const nextSection = sectionByKey.get(key);
          if (
            thread !== undefined &&
            thread.pinnedAt != null &&
            nextSection !== undefined &&
            nextSection !== "snoozed"
          ) {
            nextAllPins.push(thread);
          }
        }
        return sortPinnedThreadsByOrderKey(nextAllPins);
      })()
    : replaceShellsInPlace(previous.allSortedPins, shellByKey, keyOf);
  const snoozedRows = touched.has("snoozed") ? rowsOf("snoozed").toSorted((a, b) => wakeMs(a) - wakeMs(b)) : replaceShellsInPlace(previous.snoozedRows, shellByKey, keyOf);
  const activeRows = touched.has("active") ? sortThreadsForSidebar(rowsOf("active")) : replaceShellsInPlace(previous.activeRows, shellByKey, keyOf);
  let threads = replaceShellsInPlace(previous.threads, shellByKey, keyOf);
  let settledTimestamps = previous.settledTimestamps;
  if ([...touched].some((section) => !SECTIONED.has(section))) {
    const timestamps = new Map(previous.settledTimestamps);
    for (const key of changedKeys) timestamps.delete(key);
    const rows = previous.threads.filter((thread) => !changedKeys.has(keyOf(thread)));
    const added: EnvironmentThreadShell[] = [];
    for (const key of changedKeys) {
      const section = sectionByKey.get(key);
      const thread = shellByKey.get(key);
      if (section !== undefined && !SECTIONED.has(section) && thread !== undefined) {
        timestamps.set(key, settledSidebarTimestamp(thread, cardByKey.get(key), sidebarThreadSortOrder));
        added.push(thread);
      }
    }
    // Invalid timestamps yield NaN when compared together. That comparator is not a total order,
    // so binary insertion cannot reproduce the stable full sort in that case.
    if ([...previous.settledTimestamps.values(), ...timestamps.values()].some((value) => !Number.isFinite(value))) {
      const fullRows = roots.filter((thread) => !SECTIONED.has(sectionByKey.get(keyOf(thread)) ?? "priority"));
      timestamps.clear();
      sortSettledSidebarThreads(fullRows, cardByKey, keyOf, sidebarThreadSortOrder, timestamps);
      threads = fullRows;
    } else {
      const rootIndex = shellsData.indexByKey;
      for (const thread of added) {
        const key = keyOf(thread);
        const timestamp = timestamps.get(key);
        const index = rootIndex.get(key);
        if (timestamp === undefined || index === undefined) return null;
        let lo = 0;
        let hi = rows.length;
        while (lo < hi) {
          const mid = (lo + hi) >>> 1;
          const other = rows[mid];
          if (other === undefined) return null;
          const otherKey = keyOf(other);
          const otherTimestamp = timestamps.get(otherKey);
          const otherIndex = rootIndex.get(otherKey);
          if (otherTimestamp === undefined || otherIndex === undefined) return null;
          const order = compareSettledSidebarThreads(thread, timestamp, other, otherTimestamp);
          const stableOrder = order || (index - otherIndex);
          if (stableOrder > 0) lo = mid + 1;
          else hi = mid;
        }
        rows.splice(lo, 0, thread);
      }
      threads = rows;
    }
    settledTimestamps = timestamps;
  }
  const urgentKeys = new Set([...rankOf.entries()].filter(([, r]) => r === 0 || r === 1).map(([k]) => k));
  const nextWakeMs = snoozedRows.reduce((earliest, row) => Math.min(earliest, wakeMs(row)), previous.nextFoldedWakeMs);
  return {
    ...previous,
    inputsKey: { shellsData, projectScopeKey, sidebarThreadSortOrder, releaseVersion, heldUnread },
    // No signature: the next full pass compares against none and folds and sorts afresh.
    signature: "",
    now, nowMs, nextWakeMs, visible, fold, dotStateByKey, rankOf, sectionByKey, priorityRows, sortedPins, allSortedPins, snoozedRows, activeRows, threads, settledTimestamps, urgentKeys,
  };
}

const NONE_HELD: ReadonlyMap<string, number> = new Map();

export interface SidebarPartitionInput {
  readonly previous: SidebarPartitionResult | null;
  readonly shellsData: SidebarShellsData;
  readonly scopedKeys: ReadonlySet<string> | null;
  readonly admittedThreadKeys?: ReadonlySet<string> | null;
  readonly projectScopeKey: string | null;
  readonly sidebarThreadSortOrder: SidebarThreadSortOrder;
  readonly releaseVersion: number;
  /** Unread threads the host holds back under each launcher row (heldLaunches.ts): the same map while unchanged. */
  readonly heldUnread?: ReadonlyMap<string, number>;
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
    admittedThreadKeys,
    projectScopeKey,
    sidebarThreadSortOrder,
    releaseVersion,
    heldUnread = NONE_HELD,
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
    previous.inputsKey.heldUnread === heldUnread &&
    (previous.nextWakeMs === Number.POSITIVE_INFINITY || Date.now() < previous.nextWakeMs)
  ) {
    return previous;
  }

  const delta = shellsData.delta;
  if (
    previous !== null &&
    delta !== undefined &&
    delta.previousGeneration === previous.inputsKey.shellsData.generation &&
    previous.inputsKey.projectScopeKey === projectScopeKey &&
    previous.inputsKey.sidebarThreadSortOrder === sidebarThreadSortOrder &&
    previous.inputsKey.releaseVersion === releaseVersion &&
    previous.inputsKey.heldUnread === heldUnread &&
    (previous.nextWakeMs === Number.POSITIVE_INFINITY || Date.now() < previous.nextWakeMs)
  ) {
    const incremental = partitionDelta(input, previous, delta.changedKeys);
    if (incremental !== null) return incremental;
  }

  const inputsKey = { shellsData, projectScopeKey, sidebarThreadSortOrder, releaseVersion, heldUnread };
  const { shells, subagentShells, cardByKey, shellByKey, allShells } = shellsData;
  const visible =
    scopedKeys === null
      ? shells
      : shells.filter((thread) => isInSidebarProjectScope(thread, scopedKeys, admittedThreadKeys, keyOf(thread)));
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
    sigParts.push(signatureLine(thread, key, cardByKey.get(key), { nowMs, sortOrder: sidebarThreadSortOrder, ownRank, attention: attentionByOwnerKey.get(key) }));
  }
  for (const [key, unread] of heldUnread) sigParts.push(`held\x1f${key}\x1f${unread}`);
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
      allSortedPins: replaceShellsInPlace(previous.allSortedPins, shellByKey, keyOf),
      snoozedRows: replaceShellsInPlace(previous.snoozedRows, shellByKey, keyOf),
      activeRows: replaceShellsInPlace(previous.activeRows, shellByKey, keyOf),
      threads: replaceShellsInPlace(previous.threads, shellByKey, keyOf),
    };
  }

  const fold = foldLaunchedThreadsByFamily(
    {
      previous: previous?.fold,
      visible,
      all: allShells,
      now,
      delegatedAttentionByKey: attentionByOwnerKey,
      unseen: (thread) => ownRank(thread) === 2,
      heldUnseen: heldUnread.size === 0 ? undefined : (thread) => heldUnread.has(keyOf(thread)),
      snoozed: (thread) => {
        const c = cardByKey.get(keyOf(thread));
        return c !== undefined && cardSnoozed(c, nowMs);
      },
    },
    keyOf,
  );
  const { dotStateByKey, launchSummaryByParentKey } = summarizeSidebarLaunches(fold, input);

  const rankOf = new Map<string, ThreadPriorityRank>();
  const sectionByKey = new Map<string, SidebarSection>();
  const pinned: EnvironmentThreadShell[] = [];
  const allPinned: EnvironmentThreadShell[] = [];
  const priority: EnvironmentThreadShell[] = [];
  const active: EnvironmentThreadShell[] = [];
  const threads: EnvironmentThreadShell[] = [];
  const snoozed: EnvironmentThreadShell[] = [];
  for (const thread of fold.roots) {
    const key = keyOf(thread);
    const { rank, section } = placeRoot(thread, key, { holds, releasedKeys, releasingKeys, ownRank, cardByKey, nowMs, lift: attentionByOwnerKey.get(key) ?? fold.liftByKey.get(key) });
    sectionByKey.set(key, section);
    if (rank !== null) rankOf.set(key, rank);
    if (section !== "snoozed" && thread.pinnedAt != null) {
      allPinned.push(thread);
    }
    if (section === "priority") priority.push(thread);
    else if (section === "pinned") pinned.push(thread);
    else if (section === "snoozed") snoozed.push(thread);
    else if (section === "active") active.push(thread);
    else threads.push(thread);
  }
  holds.current = new Map(priority.map((thread) => [keyOf(thread), thread.settledOverride]));
  const sortedPins = sortPinnedThreadsByOrderKey(pinned);
  const allSortedPins = allPinned.length === pinned.length ? sortedPins : sortPinnedThreadsByOrderKey(allPinned);
  const snoozedRows = snoozed.toSorted((a, b) => wakeMs(a) - wakeMs(b));
  const priorityRows = sortPriorityThreadsForSidebar(priority, rankOf);
  const activeRows = sortThreadsForSidebar(active);
  const settledTimestamps = new Map<string, number>();
  sortSettledSidebarThreads(threads, cardByKey, keyOf, sidebarThreadSortOrder, settledTimestamps);
  const urgentKeys = new Set([...rankOf.entries()].filter(([, r]) => r === 0 || r === 1).map(([k]) => k));

  let nextFoldedWakeMs = Number.POSITIVE_INFINITY;
  for (const row of fold.folded) {
    if (row.snoozedUntil == null) continue;
    const card = cardByKey.get(keyOf(row));
    if (card && cardSnoozed(card, nowMs)) nextFoldedWakeMs = Math.min(nextFoldedWakeMs, wakeMs(row));
  }
  const nextWakeMs = snoozedRows.reduce((earliest, row) => Math.min(earliest, wakeMs(row)), nextFoldedWakeMs);

  return {
    inputsKey,
    signature,
    now,
    nowMs,
    nextWakeMs,
    nextFoldedWakeMs,
    visible,
    attentionByOwnerKey,
    fold,
    dotStateByKey,
    launchSummaryByParentKey,
    rankOf,
    sectionByKey,
    priorityRows,
    sortedPins,
    allSortedPins,
    snoozedRows,
    activeRows,
    threads,
    settledTimestamps,
    urgentKeys,
  };
}

export type SidebarLaunchSummary = ReturnType<typeof summarizeLaunchGroup> & {
  readonly dotStates: readonly LaunchDotState[];
  /** An external job counts threads that are not loaded: how many of its children are here, and its page size. */
  readonly loaded?: number;
  readonly page?: number;
};

function summarizeSidebarLaunches(fold: SidebarPartitionResult["fold"], input: SidebarPartitionInput) {
  const { previous, keyOf, shellsData: { shellByKey, cardByKey } } = input;
  const dotStateByKey = new Map<string, LaunchDotState>();
  for (const [key, state] of fold.stateByKey) {
    const shell = shellByKey.get(key);
    dotStateByKey.set(key, shell ? resolveLaunchDotState(shell, state, cardByKey.get(key)) : state);
  }
  // decide() records edges bottom-up. An unread failure stays visible through closed
  // ancestors unless a request or live work already takes precedence on that dot.
  const changedDots = new Set<string>();
  for (const [child, parent] of fold.parentKeyByKey) {
    const dot = dotStateByKey.get(child);
    if (dot === "failed" && dotStateByKey.get(parent) === "finished") dotStateByKey.set(parent, dot);
    if (previous && dot !== previous.dotStateByKey.get(child)) changedDots.add(parent);
  }
  // Failed and finished share the same rank. The fold already ordered each group.
  const launchSummaryByParentKey = new Map<string, SidebarLaunchSummary>();
  for (const [parent, children] of fold.childrenByParentKey) {
    const prior = previous?.launchSummaryByParentKey.get(parent);
    const old = previous?.fold.childrenByParentKey.get(parent);
    // A rename can refresh the shell while keeping all summary inputs identical.
    if (prior && !changedDots.has(parent) && old?.length === children.length &&
        (old === children || children.every((child, index) => {
          const before = old[index];
          return before === child || (before !== undefined && keyOf(before) === keyOf(child));
        }))) {
      launchSummaryByParentKey.set(parent, prior);
      continue;
    }
    const states = children.map((child) => fold.stateByKey.get(keyOf(child)) ?? "finished");
    const dotStates = children.map((child) => dotStateByKey.get(keyOf(child)) ?? "finished");
    launchSummaryByParentKey.set(parent, { ...summarizeLaunchGroup(states), dotStates });
  }
  // The sidebar list's extraData holds this map: an unchanged one keeps its identity, so a full pass that changed no
  // launch group does not re-render every mounted row.
  const priorSummaries = previous?.launchSummaryByParentKey;
  const summariesKept = priorSummaries !== undefined && priorSummaries.size === launchSummaryByParentKey.size &&
    [...launchSummaryByParentKey].every(([parent, summary]) => priorSummaries.get(parent) === summary);
  return { dotStateByKey, launchSummaryByParentKey: summariesKept ? priorSummaries : launchSummaryByParentKey };
}
