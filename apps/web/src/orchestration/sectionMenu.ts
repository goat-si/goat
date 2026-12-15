// 'Move to section' in a thread row's menu (issue #5498): add the thread to a section, start a new section with it, or
// take it out of the section it is in. The commands are orchestration_change frames (P15-6).
import type { ContextMenuItem } from "@goat2/contracts";
import type { OrchestrationRequest, ThreadGroup } from "@goat2/contracts-rs";
import { changeTopSections, readTopSections } from "../sidebar/topSections.ts";
import "../i18n/groups/orchestration.ts";
import { webT } from "../i18n/index.ts";
import { groupHoldsCard, memberRefOf, type SectionCard } from "../features/orchestration/index.ts";

const PREFIX = "thread-section:";
export const THREAD_SECTION_MENU_ID = PREFIX + "menu";

export interface SectionCommandPort {
  readonly changeOrchestration: (request: OrchestrationRequest) => Promise<{ readonly ok: boolean; readonly error?: { readonly message?: string } }>;
}

export function sectionTitle(group: ThreadGroup): string {
  return group.title?.trim() || webT("orchestration.section.untitled");
}

/** The submenu for `card`; null when the host keeps no groups. */
export function threadSectionMenuItem(card: SectionCard, groups: readonly ThreadGroup[] | null): ContextMenuItem | null {
  if (groups === null) return null;
  const children: ContextMenuItem[] = [];
  for (const group of groups) {
    if (groupHoldsCard(group, card)) continue;
    children.push({ id: PREFIX + "add:" + group.groupId, label: sectionTitle(group) });
  }
  children.push({ id: PREFIX + "new", label: webT("orchestration.section.newWithThread"), separatorBefore: children.length > 0 });
  for (const group of groups) {
    if (!groupHoldsCard(group, card)) continue;
    children.push({ id: PREFIX + "remove:" + group.groupId, label: webT("orchestration.section.removeFrom", { title: sectionTitle(group) }) });
  }
  return { id: THREAD_SECTION_MENU_ID, label: webT("orchestration.section.moveTo"), icon: "folder", children };
}

/**
 * Runs a picked section item; false when `picked` is not one. Moving a thread into a section (an existing one or a new
 * one) takes it out of the person-made section it was in; an agent's group (a spawn) keeps it.
 */
export function runThreadSectionPick(
  picked: string,
  card: SectionCard,
  groups: readonly ThreadGroup[],
  port: SectionCommandPort,
  onError: (message: string) => void,
): boolean {
  if (!picked.startsWith(PREFIX) || picked === THREAD_SECTION_MENU_ID) return false;
  const member = memberRefOf(card);
  const rest = picked.slice(PREFIX.length);
  let request: OrchestrationRequest | null = null;
  let target: string | null = null;
  if (rest === "new") {
    const projectId = card.machine ? null : card.projectId;
    request = { op: "create_group", input: { title: webT("orchestration.section.defaultTitle"), members: [member], rollbackOnEmpty: false, ...(projectId ? { projectId } : {}) } };
  } else if (rest.startsWith("add:")) {
    const group = groups.find((g) => g.groupId === rest.slice(4));
    if (group) {
      target = group.groupId;
      request = { op: "update_group", input: { groupId: group.groupId, addMembers: [member] } };
    }
  } else if (rest.startsWith("remove:")) {
    const group = groups.find((g) => g.groupId === rest.slice(7));
    if (group) request = { op: "update_group", input: { groupId: group.groupId, removeMembers: [member] } };
  }
  if (!request) return true;
  const moving = request.op === "create_group" || target !== null;
  const left = moving ? groups.filter((g) => g.groupId !== target && g.createdBy === "person" && groupHoldsCard(g, card)) : [];
  void (async () => {
    const answer = await port.changeOrchestration(request);
    if (!answer.ok) return onError(answer.error?.message ?? webT("orchestration.error.changeFailed"));
    for (const group of left) {
      const out = await port.changeOrchestration({ op: "update_group", input: { groupId: group.groupId, removeMembers: [member] } });
      if (!out.ok) onError(out.error?.message ?? webT("orchestration.error.changeFailed"));
    }
  })();
  return true;
}

/** Local shortcuts stay available even on hosts without orchestration. */
export function topSectionItem(member: string): ContextMenuItem {
  const children: ContextMenuItem[] = [];
  const sections = readTopSections().sections;
  const held = sections.find(s => s.members.includes(member));
  for (const section of sections) {
    if (section !== held) children.push({ id: "top-add:" + section.id, label: section.title });
  }
  children.push({ id: "top-new", label: webT("orchestration.section.newWithThread"), separatorBefore: children.length > 0 });
  if (held) children.push({ id: "top-remove:" + held.id, label: webT("orchestration.section.removeFrom", { title: held.title }) });
  return { id: "top-menu", label: webT("orchestration.top.add"), icon: "folder", children };
}

export function runTopSectionPick(picked: string, member: string, create: (member: string) => void): boolean {
  if (picked === "top-new") create(member);
  else if (picked.startsWith("top-add:")) changeTopSections({ type: "add", id: picked.slice(8), member });
  else if (picked.startsWith("top-remove:")) changeTopSections({ type: "remove", id: picked.slice(11), member });
  else return false;
  return true;
}
