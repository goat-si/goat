// Keyboard slots for Cmd+1..9 (inner sidebar) and Cmd+Option+1..9 (far-left rail), read from the DOM in visual order.
import { splitScopedKey, scopeThreadRef, scopedThreadKey } from "@goat2/client/scoped-refs";
import { cardSnoozed, cloudThreadKeyParts } from "@goat2/client";
import { launchAncestorKeys, liftedPriorityRank, shownLaunchChildren } from "@goat2/client/runtime/state/launchFold";
import { resolveThreadPriorityRank, type ThreadPriorityRank } from "@goat2/client/runtime/state/threadListPriority";
import { isActiveThreadWork } from "@goat2/client/runtime/state/threadInbox";
import { cardShell } from "../sidebar/cardShell.ts";
import { foldLaunchedThreadsByFamily } from "../sidebar/launchFoldFamilies.ts";
import { launchPages } from "../sidebar/launchGroupShowMore.ts";
import { readLaunchGroupExpansion } from "../components/sidebar/useLaunchGroups.ts";
import type { ThreadCard } from "@goat2/contracts-rs";
import { LOCAL_HOST_ENVIRONMENT_ID, resolveLauncherOwnerKey, threadKey } from "../host/threadIdentity.ts";
import { JOB_KEY_PREFIX } from "./uiState.ts";

/** Marks a far-left rail destination with its 0-based keyboard slot (Workspace numbers them top to bottom). */
export const RAIL_SLOT_ATTR = "data-rail-slot";

const SPACE_ROW_SELECTOR = "[data-sidebar-spaces] [data-space-row]";

/** Mark sidebar rows with data-sidebar-jump to assign Cmd+1 through Cmd+9 in DOM order outside Threads and Bots. */
export const INNER_SIDEBAR_JUMP_SELECTOR = [
  "[data-sidebar-jump]",
  "button[data-artifact-row]",
  "button[data-inbox-item]",
  "button[data-inbox-card]",
  "button[data-routine-sidebar-item]",
  "button[data-pulls-sidebar-status-item]",
  "button[data-pulls-sidebar-project]",
  "[data-usage-sidebar] button.us-sb-row",
  "button[data-settings-section]",
].join(",");

type QueryDoc = Pick<Document, "querySelectorAll">;

function isUsable(el: HTMLElement): boolean {
  if (el.closest('[hidden], [inert], [aria-hidden="true"]') !== null) return false;
  if ((el as HTMLButtonElement).disabled === true) return false;
  return typeof el.checkVisibility !== "function" || el.checkVisibility({ visibilityProperty: true });
}

function usable(doc: QueryDoc | null | undefined, selector: string): HTMLElement[] {
  if (!doc) return [];
  return Array.from(doc.querySelectorAll<HTMLElement>(selector)).filter(isUsable);
}

/** The Spaces rows the Threads sidebar shows, top to bottom (Cmd+1.. before Pinned and Priority). */
export function visibleSpaceRows(doc: QueryDoc | null | undefined): HTMLElement[] {
  return usable(doc, SPACE_ROW_SELECTOR);
}

/** Keep the section toggle discoverable under aria-hidden because the
 * command palette hides the app while collecting actions. */
export function topSectionsToggle(doc: QueryDoc | null | undefined): HTMLElement | null {
  const shown = (el: HTMLElement) => el.closest("[hidden], [inert]") === null
    && (typeof el.checkVisibility !== "function" || el.checkVisibility({ visibilityProperty: true }));
  return Array.from(doc?.querySelectorAll<HTMLElement>("[data-top-toggle-all]") ?? []).find(shown) ?? null;
}

export function innerSidebarJumpItems(doc: QueryDoc | null | undefined): HTMLElement[] {
  return usable(doc, INNER_SIDEBAR_JUMP_SELECTOR);
}

/** The rail destination at a 0-based slot, or null when the rail has no such slot on screen. */
export function railSlotElement(doc: QueryDoc | null | undefined, index: number): HTMLElement | null {
  return usable(doc, `[${RAIL_SLOT_ATTR}="${index}"]`)[0] ?? null;
}

/** The rail destinations Cmd+Option+1..9 reaches right now, top to bottom (the command palette lists them). */
export function railSlotEntries(doc: QueryDoc | null | undefined): Array<{ readonly index: number; readonly name: string }> {
  const entries: Array<{ index: number; name: string }> = [];
  for (const el of usable(doc, `[${RAIL_SLOT_ATTR}]`)) {
    const index = Number(el.getAttribute(RAIL_SLOT_ATTR));
    const name = el.getAttribute("data-rail-slot-name") ?? "";
    if (Number.isInteger(index) && index >= 0 && index < 9 && name !== "") entries.push({ index, name });
  }
  return entries.toSorted((a, b) => a.index - b.index);
}

const SIDEBAR_THREAD_ORDER_SYMBOL = Symbol.for("goat2.sidebarThreadOrder");

export function sidebarSortFields(card: ThreadCard) {
  return {
    id: card.id,
    card,
    environmentId: card.machine?.nodeId ?? LOCAL_HOST_ENVIRONMENT_ID,
    createdAt: card.createdAt ?? card.lastActivityAt ?? card.updatedAt,
    latestUserMessageAt: card.latestUserMessageAt ?? (card.createdAt ? null : card.updatedAt),
    pinOrderKey: card.pinOrderKey,
    unsettledAt: card.unsettledAt,
  };
}

export const sidebarSortKey = (row: { environmentId: string; id: string }): string =>
  scopedThreadKey(scopeThreadRef(row.environmentId, row.id));

const cardKey = (card: ThreadCard) => scopedThreadKey(scopeThreadRef(card.machine?.nodeId ?? LOCAL_HOST_ENVIRONMENT_ID, card.id));

/** Use the sidebar's fold only for families. Unrelated cards need no shell decoding on a key press. */
export function groupSidebarCards(
  ranked: ReadonlyMap<ThreadCard, ThreadPriorityRank | null>, cards: Readonly<Record<string, ThreadCard>>,
  active: string | null, nowMs: number, localNodeId: string | null,
  childAttention: ReadonlyMap<string, "approval" | "input">,
  scopedProjectIds: ReadonlySet<string> | null,
) {
  const related = new Set<ThreadCard>();
  for (const card of ranked.keys()) {
    if (card.pinnedAt != null || card.organizedParentThreadId === null) continue;
    const parentKey = card.organizedParentThreadId !== undefined
      ? threadKey(card.organizedParentThreadId, card.machine)
      : card.launchedBy && resolveLauncherOwnerKey(card, card.launchedBy, cards, localNodeId);
    if (!parentKey) continue;
    related.add(card);
    // A hidden subagent can launch a visible thread under its owner's row.
    let parent = cards[parentKey];
    while (parent && !related.has(parent)) {
      related.add(parent);
      if (!parent.parent) break;
      parent = cards[threadKey(parent.parent.threadId, parent.machine)];
    }
  }
  if (!related.size && !scopedProjectIds) return null;
  const ownRanks = new Map<ThreadCard, ThreadPriorityRank | null>();
  const working = new Set<ThreadCard>();
  const delegatedAttentionByKey = new Map<string, "approval" | "input">();
  const family = [...related].flatMap(card => {
    const unread = ranked.get(card) === 2;
    const shell = cardShell(unread === Boolean(card.unread) ? card : { ...card, unread }, cards, localNodeId);
    if (!shell) return [];
    if (isActiveThreadWork(shell)) working.add(card);
    const attention = childAttention.get(threadKey(card.id, card.machine));
    if (attention) delegatedAttentionByKey.set(cardKey(card), attention);
    ownRanks.set(card, resolveThreadPriorityRank({ thread: shell, wokeAt: null, hasChildAttention: attention !== undefined }));
    return [{ ...shell, card }];
  });
  const visible = (card: ThreadCard) => {
    const rank = ranked.get(card);
    return rank !== undefined && (scopedProjectIds === null || rank === 0 || rank === 1 || working.has(card) ||
      (card.projectId !== null && scopedProjectIds.has(card.projectId)));
  };
  const fold = foldLaunchedThreadsByFamily({
    visible: family.filter(row => visible(row.card)),
    all: family, now: new Date(nowMs).toISOString(),
    delegatedAttentionByKey,
    snoozed: row => cardSnoozed(row.card, nowMs), unseen: row => ownRanks.get(row.card) === 2,
  });
  const routeCard = active ? cards[active] : undefined;
  const route = routeCard ? cardKey(routeCard) : null;
  const ancestors = route ? launchAncestorKeys(fold, route) : [];
  const routeKeys = new Set(route ? [route, ...ancestors] : []);
  const expanded = readLaunchGroupExpansion(route, ancestors);
  const summaries = new Map<string, { attention: number }>();
  for (const [key, children] of fold.childrenByParentKey) {
    const firstQuiet = children.findIndex(child => fold.stateByKey.get(sidebarSortKey(child)) !== "attention");
    summaries.set(key, { attention: firstQuiet === -1 ? children.length : firstQuiet });
  }
  const shown = launchPages(fold, {
    ancestorKeys: () => ancestors,
    isExpanded: expanded,
    shownChildren: key => shownLaunchChildren(fold.childrenByParentKey.get(key) ?? [], { expanded: expanded(key), showAll: false, routeKeys }),
  }, route, summaries);
  const grouped = new Set(fold.folded.map(row => row.card));
  const order = (roots: readonly ThreadCard[]) => {
    const result: string[] = [];
    const visit = (card: ThreadCard) => {
      result.push(threadKey(card.id, card.machine));
      for (const row of shown(cardKey(card))) visit(row.card);
    };
    for (const root of roots) visit(root);
    return result;
  };
  const root = ancestors.at(-1);
  return {
    isRoot: (card: ThreadCard) => visible(card) && !grouped.has(card),
    order, activeRoot: root ? threadKeyFromSidebarRow(root) : active,
    rank: (card: ThreadCard, own: ThreadPriorityRank | null) =>
      liftedPriorityRank(ownRanks.has(card) ? ownRanks.get(card) ?? null : own, fold.liftByKey.get(cardKey(card))),
  };
}

/** The header reads the same result order as Enter and opens the selected thread through ThreadMode. */
export const sidebarNavigation = new WeakMap<Document, {
  search: ((index: number) => boolean) | null;
  open: (key: string) => void;
}>();

export function jumpToSidebarSlot(
  doc: Document | null, slot: number, threadIds: () => readonly string[], open: (key: string) => void,
): boolean {
  const spaces = visibleSpaceRows(doc);
  const space = spaces[slot];
  if (space) {
    space.click();
    return true;
  }
  const index = slot - spaces.length;
  const sidebar = doc ? sidebarNavigation.get(doc) : undefined;
  if (sidebar?.search) return sidebar.search(index);
  const key = threadIds()[index];
  if (!key) return false;
  (sidebar?.open ?? open)(key);
  return true;
}

function threadKeyFromSidebarRow(raw: string): string {
  if (raw.startsWith(JOB_KEY_PREFIX) || cloudThreadKeyParts(raw) !== null) return raw;
  const ref = splitScopedKey(raw);
  if (!ref) return raw;
  return threadKey(ref.localId, ref.environmentId === LOCAL_HOST_ENVIRONMENT_ID ? null : { nodeId: ref.environmentId });
}

export function hasMountedSidebarThreadList(
  doc: Pick<Document, "querySelectorAll"> | null | undefined,
): boolean {
  if (!doc) return false;
  const querySelector = (doc as Partial<Document>).querySelector;
  return typeof querySelector === "function" && querySelector.call(doc, "[data-goat2-thread-list]") !== null;
}

/** Reads visible sidebar thread IDs in display order for Cmd+1..9 thread jumping (v1 THREAD_JUMP_KEYBINDING_COMMANDS). */
export function visibleSidebarThreadIds(doc: Pick<Document, "querySelectorAll"> | null | undefined): string[] {
  if (!doc) return [];
  const listRoot = (doc as Partial<Document>).querySelector?.<HTMLElement>("[data-goat2-thread-list]");
  const virtualOrder = listRoot
    ? (listRoot as unknown as Record<symbol, unknown>)[SIDEBAR_THREAD_ORDER_SYMBOL]
    : undefined;
  if (Array.isArray(virtualOrder)) {
    return virtualOrder.filter((id): id is string => typeof id === "string" && id.length > 0);
  }
  const rows = doc.querySelectorAll<HTMLElement>("[data-goat2-thread-list] :is([data-sidebar-row], [data-top-member], [data-archived-open])");
  const ids = new Set<string>();
  for (const row of rows) {
    if (row.closest('[hidden], [inert], [aria-hidden="true"]')) continue;
    const key = row.dataset.topMember ?? row.dataset.archivedOpen;
    if (key) ids.add(key);
    const raw = row.dataset.sidebarRow;
    if (!raw || raw.endsWith(":more") || raw === "settled:less" || raw.startsWith("shelf:")) continue;
    ids.add(threadKeyFromSidebarRow(raw));
  }
  return [...ids];
}
