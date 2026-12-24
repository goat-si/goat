import { expect, test } from "vitest";
import type { ThreadCard } from "@goat2/contracts-rs";
import { scopeThreadRef, scopedThreadKey } from "@goat2/client/scoped-refs";
import { resolveThreadPriorityRank } from "@goat2/client/runtime/state/threadListPriority";
import { blankCard } from "../host/fakeHost.ts";
import { deriveSidebarPartition, deriveSidebarShells } from "../sidebar/sidebarPartitionCache.ts";
import { threadKey } from "../host/threadIdentity.ts";
import { createJobCards } from "./jobCards.ts";
import { jobCardId, type ExternalJob } from "./model.ts";

const AT = "2026-12-24T10:00:00.000Z";
const job: ExternalJob = {
  id: "j1", title: "Move billing", client: { kind: "claude", label: "Claude Code" }, projectId: "goat", repo: null, branch: null,
  counts: { total: 9, running: 2, needsYou: 0, done: 7, failed: 0, unavailable: 0, unread: 0 }, archived: false, createdAt: AT, updatedAt: AT,
};
const card = (id: string, more: object = {}) =>
  ({ ...blankCard(id, "user", id, AT, { botId: null, parent: null, model: "gpt-6", cwd: "/repo", projectId: "goat" }), ...more }) as ThreadCard;
const keyOf = (thread: { environmentId: string; id: string }) => scopedThreadKey(scopeThreadRef(thread.environmentId as never, thread.id as never));

function partition(cards: ThreadCard[], jobs: ExternalJob[]) {
  const map = Object.fromEntries(cards.map((c) => [threadKey(c.id, c.machine), c]));
  const rows = createJobCards()(map, { complete: true, active: jobs, pastCount: 0, archivedCount: 0 }, { openThreadId: null, searching: false, sections: [] });
  return deriveSidebarPartition({
    previous: null, shellsData: deriveSidebarShells(rows, keyOf as never, { localNodeId: "this-node" }),
    scopedKeys: null, admittedThreadKeys: null, projectScopeKey: null, sidebarThreadSortOrder: "updated_at", releaseVersion: 0,
    holds: { current: new Map() }, releasedKeys: { current: new Set() }, releasingKeys: { current: new Map() }, keyOf: keyOf as never,
    ownRank: (thread) => resolveThreadPriorityRank({ thread, wokeAt: null, hasChildAttention: false }),
  });
}

test("the list folds local and remote threads of a job under one row in Priority", () => {
  const result = partition([
    card("a", { externalJobId: "j1", status: "running", activeRunId: "r1" }),
    card("b", { externalJobId: "j1", status: "running", activeRunId: "r2", machine: { nodeId: "mac", name: "Mac" } }),
    card("other"),
  ], [job]);
  const row = "goat2-local:" + jobCardId("j1");
  expect(result.priorityRows.map((thread) => thread.id)).toEqual([jobCardId("j1")]);
  expect(result.fold.childrenByParentKey.get(row)?.map((thread) => thread.id).sort()).toEqual(["a", "b"]);
});

test("a job keeps its row in Priority when none of its threads is loaded", () => {
  expect(partition([card("other")], [job]).priorityRows.map((thread) => thread.id)).toEqual([jobCardId("j1")]);
});

test("a finished job leaves Priority and its threads leave the list", () => {
  const result = partition([card("a", { externalJobId: "j1", unread: true }), card("other")], []);
  expect(result.priorityRows).toEqual([]);
  expect(result.fold.roots.map((thread) => thread.id)).toEqual(["other"]);
});
