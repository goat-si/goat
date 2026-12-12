// 'Move to section' in a thread row's menu (issue #5498): add the thread to a section, start a new section with it, or
// take it out of the section it is in. The commands are orchestration_change frames (P15-6).
import type { ContextMenuItem } from "@goat2/contracts";
import type { OrchestrationRequest, ThreadGroup } from "@goat2/contracts-rs";
import "../../i18n/groups/orchestration.ts";
import { webT } from "../../i18n/index.ts";
import { groupHoldsCard, memberRefOf, type SectionCard } from "./sections.ts";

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

/** Runs a picked section item; false when `picked` is not one. */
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
  if (rest === "new") {
    request = { op: "create_group", input: { title: webT("orchestration.section.defaultTitle"), members: [member], rollbackOnEmpty: false } };
  } else if (rest.startsWith("add:")) {
    const group = groups.find((g) => g.groupId === rest.slice(4));
    if (group) request = { op: "update_group", input: { groupId: group.groupId, addMembers: [member] } };
  } else if (rest.startsWith("remove:")) {
    const group = groups.find((g) => g.groupId === rest.slice(7));
    if (group) request = { op: "update_group", input: { groupId: group.groupId, removeMembers: [member] } };
  }
  if (request) {
    void port.changeOrchestration(request).then((answer) => {
      if (!answer.ok) onError(answer.error?.message ?? webT("orchestration.error.changeFailed"));
    });
  }
  return true;
}
