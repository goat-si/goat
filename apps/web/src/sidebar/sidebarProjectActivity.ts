import type { SidebarProjectSortOrder } from "@goat2/contracts/settings";
import { getThreadSortTimestamp, toSortableTimestamp } from "@goat2/client/thread-sort";
import type { SidebarProjectSnapshot } from "../sidebarProjectGrouping";
import { changedCardKeys } from "../host/cardRevisions.ts";
import type { ThreadCard } from "../host/wire.ts";
import { GOAT2_ENVIRONMENT_ID } from "../environment";
import type { Goat2SidebarCard } from "./cardShell";

type CardWithTimestamps = Goat2SidebarCard & {
  readonly createdAt?: string | null | undefined;
  readonly latestUserMessageAt?: string | null | undefined;
};

// An indexed max heap supports deletion and decreased timestamps without retaining stale entries.
class ActivityHeap {
  private nodes: { key: string; timestamp: number }[] = [];
  private positions = new Map<string, number>();
  get maximum(): number | undefined { return this.nodes[0]?.timestamp; }
  private node(index: number) {
    const node = this.nodes[index];
    if (!node) throw new Error("Invalid project activity heap index");
    return node;
  }
  private swap(a: number, b: number) {
    const left = this.node(a), right = this.node(b);
    this.nodes[a] = right; this.nodes[b] = left;
    this.positions.set(left.key, b); this.positions.set(right.key, a);
  }
  private up(index: number): number {
    while (index > 0) {
      const parent = (index - 1) >> 1;
      if (this.node(parent).timestamp >= this.node(index).timestamp) break;
      this.swap(parent, index); index = parent;
    }
    return index;
  }
  private down(index: number) {
    for (;;) {
      const left = index * 2 + 1, right = left + 1;
      let largest = index;
      if (left < this.nodes.length && this.node(left).timestamp > this.node(largest).timestamp) largest = left;
      if (right < this.nodes.length && this.node(right).timestamp > this.node(largest).timestamp) largest = right;
      if (largest === index) return;
      this.swap(index, largest); index = largest;
    }
  }
  remove(key: string) {
    const index = this.positions.get(key);
    if (index === undefined) return;
    const last = this.nodes.pop();
    if (!last) throw new Error("Invalid project activity heap membership");
    this.positions.delete(key);
    if (index < this.nodes.length) {
      this.nodes[index] = last; this.positions.set(last.key, index);
      this.down(this.up(index));
    }
  }
  set(key: string, timestamp: number) {
    this.remove(key);
    const index = this.nodes.length;
    this.nodes.push({ key, timestamp }); this.positions.set(key, index); this.up(index);
  }
}

type Cards = Readonly<Record<string, Goat2SidebarCard>>;
type ActivityOrder = Exclude<SidebarProjectSortOrder, "manual">;
interface ActivityIndex {
  cards: WeakRef<Cards>;
  order: ActivityOrder;
  groupKeyByProjectRef: ReadonlyMap<string, string>;
  membership: Map<string, string>;
  heaps: Map<string, ActivityHeap>;
  groups: SidebarProjectSnapshot[];
}
// Each stream has its own mutable index, handed forward only to a direct published successor.
// Neither the weak reference nor the index retains any card or earlier snapshot.
const activityCache = new WeakMap<readonly SidebarProjectSnapshot[], ActivityIndex[]>();

export function sortProjectSnapshots(
  projects: readonly SidebarProjectSnapshot[],
  cards: Cards | undefined,
  sortOrder: SidebarProjectSortOrder,
  remoteCardGroupOf: (card: Goat2SidebarCard, groups: readonly SidebarProjectSnapshot[]) => SidebarProjectSnapshot | null,
): SidebarProjectSnapshot[] {
  if (sortOrder === "manual") return [...projects];
  let entries = activityCache.get(projects);
  if (!entries) { entries = []; activityCache.set(projects, entries); }
  let index: ActivityIndex | undefined;
  let changes: readonly string[] | null = null;
  if (cards) {
    for (const candidate of entries) {
      const previous = candidate.cards.deref();
      if (!previous || candidate.order !== sortOrder) continue;
      if (previous === cards) return candidate.groups;
      const keys = changedCardKeys(previous as unknown as Readonly<Record<string, ThreadCard>>, cards as unknown as Readonly<Record<string, ThreadCard>>);
      if (keys) { index = candidate; changes = keys; break; }
    }
  }
  const current: ActivityIndex = index ?? {
    cards: new WeakRef(cards ?? {}),
    order: sortOrder,
    groupKeyByProjectRef: new Map(projects.flatMap((project) =>
      project.memberProjectRefs.map((ref) => [`${ref.environmentId}\0${ref.projectId}`, project.projectKey] as const))),
    membership: new Map(),
    heaps: new Map(),
    groups: [],
  };
  // Capture each affected project's maximum before its first mutation. A move
  // touches both heaps and a batch can change the same heap more than once.
  const previousMaxima = index ? new Map<string, number | undefined>() : null;
  const remember = (group: string, heap: ActivityHeap) => {
    if (previousMaxima && !previousMaxima.has(group)) previousMaxima.set(group, heap.maximum);
  };
  const update = (key: string, card: Goat2SidebarCard | undefined) => {
    const old = current.membership.get(key);
    if (old !== undefined) {
      const oldHeap = current.heaps.get(old);
      if (!oldHeap) throw new Error("Missing project activity heap");
      remember(old, oldHeap);
      oldHeap.remove(key);
      current.membership.delete(key);
    }
    if (!card || card.kind === "bot" || card.archivedAt !== null || card.sideChatOf || card.pinnedAt != null) return;
    const group = card.machine ? remoteCardGroupOf(card, projects)?.projectKey : card.projectId === null
      ? undefined : current.groupKeyByProjectRef.get(`${GOAT2_ENVIRONMENT_ID}\0${card.projectId}`);
    if (!group) return;
    const typed = card as CardWithTimestamps;
    const timestamp = getThreadSortTimestamp({ createdAt: typed.createdAt ?? typed.updatedAt, updatedAt: typed.updatedAt, latestUserMessageAt: typed.latestUserMessageAt ?? null }, sortOrder);
    let heap = current.heaps.get(group);
    if (!heap) { heap = new ActivityHeap(); current.heaps.set(group, heap); }
    remember(group, heap);
    heap.set(key, timestamp); current.membership.set(key, group);
  };
  if (!index) {
    if (cards) for (const [key, card] of Object.entries(cards)) update(key, card);
  } else if (cards && changes && previousMaxima) {
    for (const key of changes) update(key, cards[key]);
    current.cards = new WeakRef(cards);
    if (Array.from(previousMaxima).every(([key, maximum]) => current.heaps.get(key)?.maximum === maximum)) {
      return current.groups;
    }
  }
  const groups = projects.map((project) => ({ project, timestamp: current.heaps.get(project.projectKey)?.maximum ??
    (sortOrder === "created_at" ? toSortableTimestamp(project.createdAt) : toSortableTimestamp(project.updatedAt ?? project.createdAt)) ?? Number.NEGATIVE_INFINITY }))
    .sort((left, right) => {
      const byTimestamp = right.timestamp === left.timestamp ? 0 : right.timestamp > left.timestamp ? 1 : -1;
      return byTimestamp || left.project.title.localeCompare(right.project.title) || left.project.projectKey.localeCompare(right.project.projectKey);
    }).map(({ project }) => project);
  // A new maximum can still leave the project in the same position.
  if (index && groups.every((group, i) => group === current.groups[i])) return current.groups;
  current.groups = groups;
  if (cards && !entries.includes(current)) {
    entries = entries.filter((entry) => entry.cards.deref() !== undefined);
    entries.push(current);
    if (entries.length > 8) entries.shift();
    activityCache.set(projects, entries);
  }
  return groups;
}
