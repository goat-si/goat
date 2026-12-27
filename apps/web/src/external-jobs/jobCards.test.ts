import { expect, test } from "vitest";
import type { ThreadCard } from "@goat2/contracts-rs";
import { blankCard } from "../host/fakeHost.ts";
import { threadKey } from "../host/threadIdentity.ts";
import { createJobCards } from "./jobCards.ts";
import { jobCardId, NO_JOBS, type ExternalJob, type JobsState } from "./model.ts";

const AT = "2026-12-24T10:00:00.000Z";
const job = (id: string, counts: Partial<ExternalJob["counts"]> = {}, more: Partial<ExternalJob> = {}): ExternalJob => ({
  id, title: "Job " + id, client: { kind: "claude", label: "Claude Code" }, projectId: "goat", repo: null, branch: "main",
  counts: { total: 3, running: 1, needsYou: 0, done: 2, failed: 0, unavailable: 0, unread: 0, ...counts }, archived: false, createdAt: AT, updatedAt: AT, ...more,
});
const card = (id: string, more: Partial<ThreadCard> & { externalJobId?: string } = {}): ThreadCard =>
  ({ ...blankCard(id, "user", id, AT, { botId: null, parent: null, model: "gpt-6", cwd: "/repo", projectId: "goat" }), ...more }) as ThreadCard;
const map = (...cards: ThreadCard[]) => Object.fromEntries(cards.map((c) => [c.machine ? c.machine.nodeId + "/" + c.id : c.id, c]));
const state = (active: ExternalJob[], more: Partial<JobsState> = {}): JobsState => ({ complete: true, active, pastCount: 0, archivedCount: 0, ...more });
const plain = { openThreadId: null, searching: false, sections: [] };

test("a host without jobs keeps the same map", () => {
  const cards = map(card("a"), card("b", { externalJobId: "j1" }));
  expect(createJobCards()(cards, NO_JOBS, plain)).toBe(cards);
});

test("an active job is one launcher card, and its threads name it as their launcher on every machine", () => {
  const remote = card("r", { externalJobId: "j1", machine: { nodeId: "mac", name: "Mac" } });
  const rows = createJobCards()(map(card("a", { externalJobId: "j1", status: "running" }), remote, card("other")), state([job("j1")]), plain);
  const launcher = rows[jobCardId("j1")];
  expect(launcher).toMatchObject({ id: jobCardId("j1"), kind: "external_job", title: "Job j1", status: "running", projectId: "goat" });
  for (const key of ["a", "mac/r"]) {
    expect(rows[key]?.launchedBy).toMatchObject({ kind: "launch", via: "thread_launch", threadId: jobCardId("j1"), environmentId: "goat2-local" });
  }
  expect(rows["other"]?.launchedBy).toBeUndefined();
});

test("the job card says what the job waits for", () => {
  const rows = createJobCards()(map(card("a")), state([job("ask", { needsYou: 1 }), job("run")]), plain);
  expect(rows[jobCardId("ask")]?.status).toBe("needs_you");
  expect(rows[jobCardId("run")]?.status).toBe("running");
});

test("a finished job's threads leave the rows, except the open one, a pinned one and while searching", () => {
  const cards = map(card("done", { externalJobId: "old" }), card("open", { externalJobId: "old" }), card("pin", { externalJobId: "old", pinnedAt: AT }));
  const project = createJobCards();
  expect(Object.keys(project(cards, state([]), { ...plain, openThreadId: "open" })).sort()).toEqual(["open", "pin"]);
  expect(Object.keys(project(cards, state([]), { ...plain, searching: true })).sort()).toEqual(["done", "open", "pin"]);
});

test("a thread that works or waits is never hidden with a finished job", () => {
  const cards = map(card("run", { externalJobId: "old", status: "running" }), card("ask", { externalJobId: "old", status: "needs_you", needsYou: { kind: "question", summary: "?" } }), card("quiet", { externalJobId: "old", unread: true }));
  expect(Object.keys(createJobCards()(cards, state([]), plain)).sort()).toEqual(["ask", "run"]);
});

test("before the host has sent every active job, a thread of an unlisted job is a normal row", () => {
  const cards = map(card("a", { externalJobId: "j9" }));
  expect(createJobCards()(cards, state([job("j1")], { complete: false }), plain)["a"]).toBe(cards["a"]);
});

test("a thread launched by a listed thread, a moved one and a subagent keep their own place", () => {
  const launchedBy = { kind: "launch", threadId: "a", environmentId: null, environmentLabel: null, threadTitle: null } as const;
  const cards = map(
    card("a", { externalJobId: "j1" }),
    card("nested", { externalJobId: "j1", launchedBy }),
    card("lost", { externalJobId: "j1", launchedBy: { ...launchedBy, threadId: "gone" } }),
    card("moved", { externalJobId: "j1", organizedParentThreadId: null }),
    card("sub", { externalJobId: "j1", parent: { threadId: "a", byItemId: "i" } }),
  );
  const rows = createJobCards()(cards, state([job("j1")]), plain);
  for (const key of ["nested", "moved", "sub"]) expect(rows[key]).toBe(cards[key]);
  expect(rows["lost"]?.launchedBy?.threadId).toBe(jobCardId("j1"));
});

test("unchanged cards and jobs keep their identity, so the list derives only what changed", () => {
  const project = createJobCards();
  const jobs = state([job("j1")]);
  const cards = map(card("a", { externalJobId: "j1" }), card("b"));
  const first = project(cards, jobs, plain);
  expect(project(cards, jobs, plain)).toBe(first);
  const second = project({ ...cards, b: card("b", { title: "Renamed" }) }, jobs, plain);
  expect(second["a"]).toBe(first["a"]);
  expect(second[jobCardId("j1")]).toBe(first[jobCardId("j1")]);
});

test("a finished job's thread stays where a person put it", () => {
  const cards = map(card("mine", { externalJobId: "old" }), card("moved", { externalJobId: "old", organizedParentThreadId: null }), card("later", { externalJobId: "old", snoozedUntil: "2026-12-25T09:00:00.000Z" }), card("quiet", { externalJobId: "old" }));
  const sections = [{ id: "s", title: "Mine", collapsed: false, showAll: false, members: ["mine"] }];
  expect(Object.keys(createJobCards()(cards, state([]), { ...plain, sections })).sort()).toEqual(["later", "mine", "moved"]);
});

test("what a finished job's thread launched goes with it, and one thread that still works keeps everything above it", () => {
  const under = (threadId: string) => ({ launchedBy: { kind: "launch", threadId, environmentId: null, environmentLabel: null, threadTitle: null } as const });
  const quiet = map(card("lead", { externalJobId: "old" }), card("child", under("lead")), card("grandchild", under("child")), card("other", under("gone")));
  expect(Object.keys(createJobCards()(quiet, state([]), plain))).toEqual(["other"]);
  const working = { ...quiet, grandchild: card("grandchild", { ...under("child"), status: "running" }), sibling: card("sibling", under("lead")) };
  expect(Object.keys(createJobCards()(working, state([]), plain)).sort()).toEqual(["child", "grandchild", "lead", "other"]);
  expect(Object.keys(createJobCards()(quiet, state([]), { ...plain, openThreadId: "child" })).sort()).toEqual(["child", "lead", "other"]);
});

test("an unread result under a finished job stays with its launcher, and a row of its own neither goes nor brings its launcher back", () => {
  const under = (threadId: string, more: Partial<ThreadCard> = {}) => ({ launchedBy: { kind: "launch", threadId, environmentId: null, environmentLabel: null, threadTitle: null } as const, ...more });
  const keys = (...cards: ThreadCard[]) => Object.keys(createJobCards()(map(...cards), state([]), plain)).sort();
  const lead = card("lead", { externalJobId: "old" });
  expect(keys(lead, card("result", under("lead", { unread: true })), card("read", under("lead")))).toEqual(["lead", "result"]);
  // Not settled under a settled launcher: the list gives it its own row, so its launcher can go.
  expect(keys(card("lead", { externalJobId: "old", settledOverride: "settled" }), card("result", under("lead")))).toEqual(["result"]);
  expect(keys(lead, card("pin", under("lead", { pinnedAt: AT })), card("out", under("lead", { organizedParentThreadId: null })))).toEqual(["out", "pin"]);
});

test("a very long chain of launches is placed at once", () => {
  const chain = Array.from({ length: 5000 }, (_, i) => card("c" + i, i === 0 ? { externalJobId: "old" } : { launchedBy: { kind: "launch", threadId: "c" + (i - 1), environmentId: null, environmentLabel: null, threadTitle: null } }));
  const began = performance.now();
  expect(Object.keys(createJobCards()(map(...chain), state([]), plain))).toEqual([]);
  expect(performance.now() - began).toBeLessThan(2000);
});

test("a finished job's thread stays while the host holds an unread result under it", () => {
  const rows = (unreadCount: number, nodeId?: string) => {
    const machine = nodeId === undefined ? {} : { machine: { nodeId, name: "Mac" } };
    const lead = card("lead", { externalJobId: "old", ...machine });
    const held = [{ projectId: null, ...(nodeId === undefined ? {} : { nodeId }), parentThreadId: "lead", before: "b", totalCount: 3, remaining: 3, unreadCount }];
    return Object.keys(createJobCards()({ [threadKey("lead", lead.machine)]: lead, other: card("other") }, state([]), { ...plain, held: held as never })).sort();
  };
  expect(rows(2)).toEqual(["lead", "other"]);
  expect(rows(1, "mac")).toEqual([threadKey("lead", { nodeId: "mac" }), "other"].sort());
  expect(rows(0)).toEqual(["other"]);
});

test("a task that a thread gave to another machine goes with it, also when it is not settled", () => {
  const lead = card("lead", { externalJobId: "old", settledOverride: "settled" });
  const task = card("task", { machine: { nodeId: "mac", name: "Mac" }, launchedBy: { kind: "launch", via: "delegate_task", threadId: "lead", environmentId: "goat2-local", environmentLabel: null, threadTitle: null } });
  expect(Object.keys(createJobCards()(map(lead, task), state([]), plain))).toEqual([]);
});
