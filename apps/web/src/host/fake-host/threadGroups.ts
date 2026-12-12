// FakeHost thread groups (P15-6): the owner machine's groups as goat2-host keeps them (crates/goat2-host-store
// thread_groups.rs), for the orchestration scene and the web tests. Pure: the caller emits the snapshot after a change.
import type { CommandValue, OrchestrationRequest, ThreadGroup, ThreadGroupMemberInput } from "@goat2/contracts-rs";

export const FAKE_GROUP_OWNER = "local";

export type GroupChange =
  | { readonly ok: true; readonly groups: ThreadGroup[]; readonly value: CommandValue }
  | { readonly ok: false; readonly reason: "invalid_request" | "not_allowed"; readonly message: string };

const member = (input: ThreadGroupMemberInput) => ({ machineId: input.machineId ?? FAKE_GROUP_OWNER, threadId: input.threadId, role: input.role ?? "member" });

/** Sidebar order, lower first (ties by creation, as the store keeps them). */
export function orderedGroups(groups: readonly ThreadGroup[]): ThreadGroup[] {
  return [...groups].sort((a, b) => a.position - b.position || a.createdAt.localeCompare(b.createdAt));
}

/** A group change of the person's `orchestration_change` (force_stop is the caller's: it touches threads). */
export function applyGroupChange(groups: readonly ThreadGroup[], request: Exclude<OrchestrationRequest, { op: "force_stop" }>, now: string, groupId: string): GroupChange {
  switch (request.op) {
    case "create_group": {
      const input = request.input;
      const group: ThreadGroup = {
        groupId, ownerMachine: FAKE_GROUP_OWNER, createdBy: "person", rollbackOnEmpty: input.rollbackOnEmpty ?? false,
        position: groups.length, revision: 1, createdAt: now, updatedAt: now,
        members: (input.members ?? []).map(member),
        ...(input.title?.trim() ? { title: input.title.trim() } : {}),
        ...(input.projectId ? { projectId: input.projectId } : {}),
      };
      return { ok: true, groups: [...groups, group], value: { threadGroup: group } };
    }
    case "update_group": {
      const input = request.input;
      const old = groups.find((g) => g.groupId === input.groupId);
      if (!old) return { ok: false, reason: "invalid_request", message: "no thread group " + input.groupId };
      if (input.expectedRevision !== undefined && input.expectedRevision !== old.revision) {
        return { ok: false, reason: "not_allowed", message: "the thread group changed meanwhile" };
      }
      const removed = (m: ThreadGroup["members"][number]) => (input.removeMembers ?? []).some((r) => r.threadId === m.threadId && (r.machineId ?? FAKE_GROUP_OWNER) === m.machineId);
      const added = (input.addMembers ?? []).map(member).filter((m) => !old.members.some((o) => o.threadId === m.threadId && o.machineId === m.machineId));
      const { title: _title, ...rest } = old;
      const title = input.title === undefined ? old.title : input.title.trim() || undefined;
      const changed: ThreadGroup = { ...rest, ...(title ? { title } : {}), members: [...old.members.filter((m) => !removed(m)), ...added], revision: old.revision + 1, updatedAt: now };
      let next = groups.map((g) => (g.groupId === old.groupId ? changed : g));
      if (input.position !== undefined) {
        const order = orderedGroups(next).filter((g) => g.groupId !== old.groupId);
        order.splice(Math.max(0, Math.min(order.length, input.position)), 0, changed);
        next = order.map((g, position) => (g.position === position ? g : { ...g, position }));
      }
      return { ok: true, groups: next, value: { threadGroup: next.find((g) => g.groupId === old.groupId) ?? changed } };
    }
    case "delete_group": {
      const input = request.input;
      const old = groups.find((g) => g.groupId === input.groupId);
      if (old && input.expectedRevision !== undefined && input.expectedRevision !== old.revision) {
        return { ok: false, reason: "not_allowed", message: "the thread group changed meanwhile" };
      }
      return { ok: true, groups: groups.filter((g) => g.groupId !== input.groupId), value: { threadGroupDeleted: { groupId: input.groupId, deleted: old !== undefined } } };
    }
  }
}
