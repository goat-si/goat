// GOAT 2 (owner request, L1 S4): the sidebar's navigation tree. v1's launch fold (launchFoldFamilies.ts) decides
// priority, attention and which launched threads fold under their launcher; this adds every local task.create child
// (card.parent) and every thread.launch / delegate_task child (card.launchedBy) under its parent, so a parent row's
// dropdown lists all its children. A child that v1 keeps as its own top-level row (pinned, or a live child of a
// settled/snoozed launcher) stays there and is not drawn a second time under its parent.
import type { EnvironmentThreadShell } from "@goat/client-runtime/state/models";
import { cardEnvironmentId, type Goat2SidebarCard } from "./cardShell.ts";

type Key = (thread: Pick<EnvironmentThreadShell, "environmentId" | "id">) => string;

export interface ChildNavigationInput {
  readonly fold: { readonly roots: ReadonlyArray<EnvironmentThreadShell>; readonly childrenByParentKey: ReadonlyMap<string, ReadonlyArray<EnvironmentThreadShell>>; readonly parentKeyByKey: ReadonlyMap<string, string> };
  /** Top-level shells (no card.parent). */
  readonly shells: ReadonlyArray<EnvironmentThreadShell>;
  /** task.create children (card.parent set). */
  readonly subagentShells: ReadonlyArray<EnvironmentThreadShell>;
  readonly cards: Readonly<Record<string, Goat2SidebarCard>>;
  /** Filled with the child cards drawn under a parent. */
  readonly cardByKey: Map<string, Goat2SidebarCard>;
  readonly keyOf: Key;
}

export function buildChildNavigation(input: ChildNavigationInput) {
  const { fold, cards, cardByKey, keyOf } = input;
  const childrenByParentKey = new Map<string, ReadonlyArray<EnvironmentThreadShell>>(fold.childrenByParentKey);
  const parentKeyByKey = new Map<string, string>(fold.parentKeyByKey);
  const rootKeys = new Set(fold.roots.map(keyOf));
  const cardKey = (card: Goat2SidebarCard) => keyOf({ environmentId: cardEnvironmentId(card), id: card.id as never });
  // Walks up from parentKey; true when childKey is already an ancestor (adding the edge would close a loop).
  const closesLoop = (childKey: string, parentKey: string) => {
    const seen = new Set([childKey]);
    let ancestor: string | undefined = parentKey;
    while (ancestor !== undefined && !seen.has(ancestor)) { seen.add(ancestor); ancestor = parentKeyByKey.get(ancestor); }
    return ancestor !== undefined;
  };
  const attach = (child: EnvironmentThreadShell, childKey: string, parentKey: string) => {
    const previous = parentKeyByKey.get(childKey);
    if (previous && previous !== parentKey) childrenByParentKey.set(previous, (childrenByParentKey.get(previous) ?? []).filter((sibling) => keyOf(sibling) !== childKey));
    const siblings = childrenByParentKey.get(parentKey) ?? [];
    if (!siblings.some((sibling) => keyOf(sibling) === childKey)) childrenByParentKey.set(parentKey, [...siblings, child]);
    parentKeyByKey.set(childKey, parentKey);
  };
  for (const child of input.subagentShells) {
    const childCard = cards[child.id as string];
    const parentCard = childCard?.parent ? cards[childCard.parent.threadId] : undefined;
    if (!childCard || !parentCard || childCard.archivedAt) continue;
    const childKey = keyOf(child);
    const parentKey = cardKey(parentCard);
    if (closesLoop(childKey, parentKey)) continue;
    cardByKey.set(childKey, childCard);
    attach(child, childKey, parentKey);
  }
  for (const child of input.shells) {
    const childCard = cards[child.id as string];
    const launcher = childCard?.launchedBy;
    const launcherCard = launcher ? cards[launcher.threadId] : undefined;
    if (!launcher || !launcherCard || launcherCard.archivedAt || !["thread_launch", "delegate_task"].includes(launcher.via ?? "")) continue;
    const childKey = keyOf(child);
    if (rootKeys.has(childKey)) continue;
    const launcherKey = cardKey(launcherCard);
    if (closesLoop(childKey, launcherKey)) continue;
    attach(child, childKey, launcherKey);
  }
  return { childrenByParentKey, parentKeyByKey };
}

const STATUS_LABEL: Readonly<Record<string, string>> = { running: "Working", queued: "Queued", needs_you: "Needs you", failed: "Failed", idle: "Idle" };

/** The right-aligned status of a child row. */
export function childRowStatus(card: Pick<Goat2SidebarCard, "fenced" | "status">): string {
  return card.fenced ? "Failed" : STATUS_LABEL[card.status] ?? card.status;
}

/** GOAT 2 can stop queued work as well as active and blocked task children. */
export function canStopTaskChild(card: Goat2SidebarCard): boolean {
  return card.parent != null && card.fenced == null && card.workspace?.preparation !== "failed" &&
    (card.status === "running" || card.status === "queued" || card.status === "needs_you");
}
