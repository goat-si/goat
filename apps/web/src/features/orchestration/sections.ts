// Sidebar sections backed by thread groups (P15-6, issue #5498): which groups show inside a project and which of its
// threads they hold, the collapse state remembered on this device, and the member a row's card names.
import type { ThreadGroup } from "@goat2/contracts-rs";

/** What a section needs of a sidebar card. */
export interface SectionCard {
  readonly id: string;
  readonly machine?: { readonly nodeId: string } | null | undefined;
  /** The card's project on its own machine (a new section made from a local thread belongs to it). */
  readonly projectId?: string | null | undefined;
}

export interface ThreadSection<T> {
  readonly group: ThreadGroup;
  readonly threads: readonly T[];
}

/** Whether `card` is a member of `group` (a local card is on the group's owner machine). */
export function groupHoldsCard(group: ThreadGroup, card: SectionCard): boolean {
  const machineId = card.machine?.nodeId ?? group.ownerMachine;
  return group.members.some((m) => m.threadId === card.id && m.machineId === machineId);
}

/**
 * The sections of one project: every group made for it (`projectId`) or holding one of its threads, in the groups'
 * order, each with the threads of the project it holds. A thread shows in its first section only; `sectioned` names
 * the threads the sections took, which the project's own list leaves out.
 */
export function projectSections<T>(
  groups: readonly ThreadGroup[],
  threads: readonly T[],
  keyOf: (thread: T) => string,
  cardOf: (key: string) => SectionCard | undefined,
  projectIds: readonly string[],
): { readonly sections: ReadonlyArray<ThreadSection<T>>; readonly sectioned: ReadonlySet<string> } {
  const sectioned = new Set<string>();
  const sections: ThreadSection<T>[] = [];
  const projects = new Set(projectIds);
  for (const group of groups) {
    const held: T[] = [];
    for (const thread of threads) {
      const key = keyOf(thread);
      if (sectioned.has(key)) continue;
      const card = cardOf(key);
      if (card && groupHoldsCard(group, card)) held.push(thread);
    }
    const forProject = group.projectId !== undefined && projects.has(group.projectId);
    if (held.length === 0 && !forProject) continue;
    for (const thread of held) sectioned.add(keyOf(thread));
    sections.push({ group, threads: held });
  }
  return { sections, sectioned };
}

const COLLAPSED_KEY = "goat2:sidebar:collapsed-thread-groups";

export function readCollapsedGroups(): ReadonlySet<string> {
  try {
    const raw = globalThis.localStorage?.getItem(COLLAPSED_KEY);
    const parsed: unknown = raw ? JSON.parse(raw) : [];
    return new Set(Array.isArray(parsed) ? parsed.filter((v): v is string => typeof v === "string") : []);
  } catch {
    return new Set();
  }
}

export function writeCollapsedGroups(collapsed: ReadonlySet<string>): void {
  try {
    globalThis.localStorage?.setItem(COLLAPSED_KEY, JSON.stringify([...collapsed].sort()));
  } catch {
    // Storage full or blocked: the state lasts for this page only.
  }
}

/** The group's members, without a thread's member (the remove side of 'Move to section'). */
export function memberRefOf(card: SectionCard): { readonly threadId: string; readonly machineId?: string } {
  return card.machine ? { threadId: card.id, machineId: card.machine.nodeId } : { threadId: card.id };
}
