import { expect, test, vi } from "vitest";
import type { EnvironmentThreadShell } from "@goat2/client/runtime/state/models";
import { buildSidebarVirtualItems } from "../sidebar/ThreadSidebarVirtualList.tsx";
import { canNestThread } from "../sidebar/threadParent.ts";
import type { Goat2SidebarCard } from "../sidebar/cardShell.ts";
import { machineNameOf, reasonOf } from "./jobActions.ts";
import { jobCallbacks } from "./jobCallbacks.ts";
import { withJobSummaries } from "./jobSummaries.ts";
import { jobCardId, workingThreads, type ExternalJob, type JobCounts } from "./model.ts";

const counts = (more: Partial<JobCounts> = {}): JobCounts => ({ total: 33, running: 3, needsYou: 1, done: 30, failed: 0, unavailable: 0, unread: 0, ...more });
const job = (id: string, more: Partial<JobCounts> = {}): ExternalJob =>
  ({ id, title: id, client: { kind: "codex", label: "Codex" }, projectId: null, repo: null, branch: null, counts: counts(more), archived: false, createdAt: "a", updatedAt: "b" });
const keyOf = (id: string) => "k:" + id;

test("a thread that runs and waits for the person counts once", () => {
  expect(workingThreads(counts())).toBe(2);
  // Nothing overlaps: a waiting thread without a run.
  expect(workingThreads(counts({ total: 34 }))).toBe(3);
  expect(workingThreads(counts({ total: 1, running: 1, needsYou: 1, done: 0 }))).toBe(0);
});

test("the fold bar uses the host's counts with no thread loaded, and keeps its map while nothing changed", () => {
  const base = new Map();
  const children = new Map();
  const jobs = { complete: true, active: [job("j1")], pastCount: 0, archivedCount: 0 };
  const rows = withJobSummaries(base, children, jobs, keyOf);
  expect(rows.get(keyOf(jobCardId("j1")))).toMatchObject({ count: 33, running: 2, attention: 1, loaded: 0, page: 25 });
  expect(withJobSummaries(base, children, jobs, keyOf)).toBe(rows);
  expect(withJobSummaries(base, children, { ...jobs, active: [job("j1", { done: 31, total: 34 })] }, keyOf)).not.toBe(rows);
  expect(withJobSummaries(base, children, { ...jobs, active: [] }, keyOf)).toBe(base);
});

test("the long list keeps an open job open before its threads are here, and offers the ones left", () => {
  const thread = { id: jobCardId("j1"), environmentId: "e" } as unknown as EnvironmentThreadShell;
  const build = (open: boolean, remaining: number) => buildSidebarVirtualItems({
    priorityRows: [thread], pinnedRows: [], activeRows: [], snoozedRows: [], visibleSnoozed: [], snoozedOpen: false, settledRows: [], settledCount: 0, foldOpen: false,
    keyOf: (row) => row.id, isUnread: () => false,
    launch: { layout: "card" as never, childrenByParentKey: new Map(), shownChildren: () => [], sectionOf: () => "active", remaining: () => remaining, isExpanded: () => open },
  }).items.filter((item) => item.kind === "thread" || item.kind === "launch-more");
  expect(build(false, 5)).toMatchObject([{ kind: "thread", expanded: false }]);
  expect(build(true, 0)).toMatchObject([{ kind: "thread", expanded: true }]);
  expect(build(true, 5)).toMatchObject([{ kind: "thread", expanded: true }, { kind: "launch-more", hidden: 5 }]);
});

test("no thread nests under a job or a job under a thread, and a job's thread can hold others", () => {
  const card = (id: string, more: object = {}) => ({ id, archivedAt: null, parent: null, launchedBy: null, ...more }) as unknown as Goat2SidebarCard;
  const row = card(jobCardId("j1"));
  const child = card("child", { launchedBy: { kind: "launch", via: "thread_launch", threadId: row.id, environmentId: "goat2-local", environmentLabel: null, threadTitle: null } });
  const plain = card("plain");
  const lookup = (id: string) => [row, child, plain].find((entry) => entry.id === id);
  expect(canNestThread(plain, row, lookup)).toBe(false);
  expect(canNestThread(row, plain, lookup)).toBe(false);
  expect(canNestThread(plain, child, lookup)).toBe(true);
});

test("a job's row reaches no thread command", async () => {
  const props = Object.fromEntries(["onOpenThread", "onOpenJob", "onMarkThreadsRead", "onMarkUnread", "onPin", "onUnpin", "onReorderPinned", "onRename", "onSettle", "onUnsettle", "onSnooze", "onUnsnooze", "onSetAutoSettle", "onArchive", "onRegenerateTitle", "onDelete"].map((name) => [name, vi.fn()]));
  const command = vi.fn(async (_frame: object) => ({ ok: true, value: { externalJobAction: { jobId: "j1", affected: 2 } } }));
  const calls = jobCallbacks({ command } as never, props as never) as unknown as Record<string, (id: string | string[]) => unknown>;
  props["onMarkThreadsRead"]!.mockResolvedValue(new Set(["t9"]));
  for (const name of Object.keys(calls)) if (name !== "onMarkThreadsRead") await calls[name]?.(jobCardId("j1"));
  expect(command).not.toHaveBeenCalled();
  expect(await calls["onMarkThreadsRead"]?.(["t1", jobCardId("j1"), "t9"])).toEqual(new Set(["t9"]));
  expect(props["onMarkThreadsRead"]).toHaveBeenCalledWith(["t1", "t9"]);
  expect(props["onOpenJob"]).toHaveBeenCalledWith("j1");
  expect(command.mock.calls.map(([frame]) => frame)).toEqual([{ type: "external_job_mark_read", jobId: "j1" }]);
  expect(Object.keys(props).filter((name) => props[name]!.mock.calls.length > 0)).toEqual(["onOpenJob", "onMarkThreadsRead"]);
  calls["onPin"]?.("t1");
  expect(props["onPin"]).toHaveBeenCalledTimes(1);
});

test("a thread on a machine that is away is named in the person's words", () => {
  const text = "This host does not see the thread on 7f3a now, so it was not stopped. Try again when that machine is connected.";
  expect(reasonOf(text)).toBe("Not connected now, so it was not stopped.");
  expect(reasonOf("Something else.")).toBe("Something else.");
  expect(machineNameOf({ nodeId: "7f3a", name: "7f3a" })).toBe("another machine");
  expect(machineNameOf({ nodeId: "7f3a", name: "Mac Studio" })).toBe("Mac Studio");
  expect(machineNameOf(undefined)).toBeNull();
});
