// P15-6 (#5498): "Move to section" in a thread row's menu, and the group changes the fake host applies for it.
import { describe, expect, it, vi } from "vitest";
import type { OrchestrationRequest, ThreadGroup } from "@goat2/contracts-rs";
import { setWebLocaleForTest } from "../i18n/index.ts";
import { applyGroupChange, orderedGroups } from "../host/fake-host/threadGroups.ts";
import { runThreadSectionPick, threadSectionMenuItem } from "./sectionMenu.ts";
import { groupHoldsCard, projectSections } from "../features/orchestration/index.ts";

const group = (groupId: string, position: number, members: ThreadGroup["members"], o: Partial<ThreadGroup> = {}): ThreadGroup => ({
  groupId, title: groupId, ownerMachine: "local", members, createdBy: "person", rollbackOnEmpty: false, position, revision: 1,
  createdAt: "2026-12-01T00:00:0" + position + "Z", updatedAt: "2026-12-01T00:00:00Z", ...o,
});
const settings = group("Settings", 0, [{ machineId: "local", threadId: "a", role: "member" }]);
const remote = group("Remote", 1, [{ machineId: "peer-studio", threadId: "a", role: "member" }]);

describe("sections", () => {
  it("matches a member by machine as well as id", () => {
    expect(groupHoldsCard(settings, { id: "a" })).toBe(true);
    expect(groupHoldsCard(settings, { id: "a", machine: { nodeId: "peer-studio" } })).toBe(false);
    expect(groupHoldsCard(remote, { id: "a", machine: { nodeId: "peer-studio" } })).toBe(true);
  });

  it("takes each thread into its first section only and keeps an empty section made for the project", () => {
    const writing = group("Writing", 2, [{ machineId: "local", threadId: "a", role: "member" }, { machineId: "local", threadId: "b", role: "member" }]);
    const empty = group("Cases", 3, [], { projectId: "p" });
    const other = group("Other project", 4, [], { projectId: "q" });
    const { sections, sectioned } = projectSections([settings, writing, empty, other], ["a", "b", "c"], (t) => t, (id) => ({ id }), ["p"]);
    expect(sections.map((s) => [s.group.groupId, s.threads])).toEqual([["Settings", ["a"]], ["Writing", ["b"]], ["Cases", []]]);
    expect([...sectioned].sort()).toEqual(["a", "b"]);
  });
});

describe("Move to section", () => {
  it("offers the other sections, a new one, and leaving the one it is in", () => {
    setWebLocaleForTest("en");
    const item = threadSectionMenuItem({ id: "a" }, [settings, group("Writing", 1, [])]);
    expect(item?.label).toBe("Move to section");
    expect(item?.children?.map((c) => c.label)).toEqual(["Writing", "New section", "Remove from Settings"]);
    expect(threadSectionMenuItem({ id: "a" }, null)).toBeNull();
    setWebLocaleForTest(null);
  });

  it("sends the change the pick asks for, with the member on its machine", async () => {
    const sent: OrchestrationRequest[] = [];
    const port = { changeOrchestration: vi.fn(async (request: OrchestrationRequest) => { sent.push(request); return { ok: true }; }) };
    const card = { id: "a", machine: { nodeId: "peer-studio" } };
    expect(runThreadSectionPick("thread-section:add:Settings", card, [settings], port, () => {})).toBe(true);
    expect(runThreadSectionPick("thread-section:remove:Settings", card, [settings], port, () => {})).toBe(true);
    expect(runThreadSectionPick("pin", card, [settings], port, () => {})).toBe(false);
    await vi.waitFor(() => expect(sent).toHaveLength(2));
    expect(sent).toEqual([
      { op: "update_group", input: { groupId: "Settings", addMembers: [{ threadId: "a", machineId: "peer-studio" }] } },
      { op: "update_group", input: { groupId: "Settings", removeMembers: [{ threadId: "a", machineId: "peer-studio" }] } },
    ]);
  });

  it("moves a thread out of the person's section it was in, never out of an agent's group", async () => {
    const sent: OrchestrationRequest[] = [];
    const port = { changeOrchestration: vi.fn(async (request: OrchestrationRequest) => { sent.push(request); return { ok: true }; }) };
    const spawn = group("Spawn", 2, [{ machineId: "local", threadId: "a", role: "child" }], { createdBy: "thr_lead" });
    const writing = group("Writing", 1, []);
    runThreadSectionPick("thread-section:add:Writing", { id: "a" }, [settings, writing, spawn], port, () => {});
    await vi.waitFor(() => expect(sent).toHaveLength(2));
    expect(sent).toEqual([
      { op: "update_group", input: { groupId: "Writing", addMembers: [{ threadId: "a" }] } },
      { op: "update_group", input: { groupId: "Settings", removeMembers: [{ threadId: "a" }] } },
    ]);
    // A new section made from a local thread belongs to its project, so it stays in that project once emptied.
    sent.length = 0;
    setWebLocaleForTest("en");
    runThreadSectionPick("thread-section:new", { id: "b", projectId: "p" }, [settings], port, () => {});
    await vi.waitFor(() => expect(sent).toHaveLength(1));
    expect(sent[0]).toEqual({ op: "create_group", input: { title: "New section", members: [{ threadId: "b" }], rollbackOnEmpty: false, projectId: "p" } });
    setWebLocaleForTest(null);
  });
});

describe("fake host group changes", () => {
  it("creates, renames, reorders and deletes under the revision the person saw", () => {
    const now = "2026-12-02T00:00:00Z";
    const created = applyGroupChange([settings], { op: "create_group", input: { title: " Writing ", members: [{ threadId: "b" }] } }, now, "tg-1");
    if (!created.ok) throw new Error(created.message);
    expect(created.value.threadGroup).toMatchObject({ groupId: "tg-1", title: "Writing", position: 1, members: [{ machineId: "local", threadId: "b", role: "member" }] });
    const moved = applyGroupChange(created.groups, { op: "update_group", input: { groupId: "tg-1", position: 0, expectedRevision: 1 } }, now, "unused");
    if (!moved.ok) throw new Error(moved.message);
    expect(orderedGroups(moved.groups).map((g) => [g.groupId, g.position])).toEqual([["tg-1", 0], ["Settings", 1]]);
    const stale = applyGroupChange(moved.groups, { op: "update_group", input: { groupId: "tg-1", title: "x", expectedRevision: 1 } }, now, "unused");
    expect(stale).toMatchObject({ ok: false, reason: "not_allowed" });
    const deleted = applyGroupChange(moved.groups, { op: "delete_group", input: { groupId: "tg-1", expectedRevision: 2 } }, now, "unused");
    expect(deleted.ok && deleted.groups.map((g) => g.groupId)).toEqual(["Settings"]);
  });
});
