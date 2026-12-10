import { describe, expect, it } from "vitest";
import type { LogLine, ThreadCard } from "@goat2/contracts-rs";
import type { FakeThread } from "./fakeHost.ts";
import { searchFakeThreads } from "./fakeSearch.ts";

function thread(id: string, title: string, updatedAt: string, projectId: string | undefined, lines: LogLine[]): FakeThread {
  return { card: { id, title, updatedAt, status: "idle", ...(projectId ? { projectId } : {}) } as unknown as ThreadCard, lines };
}

function answer(runId: string, text: string, at: string): LogLine {
  return {
    v: 1, seq: 2, at, type: "item.completed", runId,
    item: { id: "i", threadId: "t", ordinal: 0, status: "completed", updatedAt: at, type: "assistant_message", messageId: "m-" + runId, text, streaming: false },
  } as unknown as LogLine;
}

describe("demo host search_threads", () => {
  const threads = [
    thread("a", "Plover notes", "2026-12-01T00:00:01Z", "p1", [answer("r1", "the plover nests", "2026-12-01T00:00:01Z")]),
    thread("b", "Other", "2026-12-01T00:00:02Z", "p2", []),
    thread("c", "plover again", "2026-12-01T00:00:03Z", "p3", []),
  ];

  it("answers newest first with the host's hit fields, scoped and paged", () => {
    const all = searchFakeThreads(threads, { type: "search_threads", reqId: "r", clientRequestId: "k", query: " PLOVER " });
    expect(all.matches.map((m) => [m.threadId, m.source])).toEqual([["c", "title"], ["a", "assistant"]]);
    expect(all.matches[1]).toMatchObject({ runId: "r1", messageId: "m-r1", projectId: "p1", snippet: "the plover nests" });
    expect(all).toMatchObject({ total: 2, hasMore: false, nextOffset: null, indexComplete: true });
    const scoped = searchFakeThreads(threads, { type: "search_threads", reqId: "r", clientRequestId: "k", query: "plover", projectIds: ["p1"] });
    expect(scoped.matches.map((m) => m.threadId)).toEqual(["a"]);
    const titles = searchFakeThreads(threads, { type: "search_threads", reqId: "r", clientRequestId: "k", query: "plover", titlesOnly: true });
    expect(titles.matches.map((m) => m.source)).toEqual(["title", "title"]);
    const page = searchFakeThreads(threads, { type: "search_threads", reqId: "r", clientRequestId: "k", query: "plover", limit: 1 });
    expect(page).toMatchObject({ total: 2, hasMore: true, nextOffset: 1 });
  });

  it("keeps a thread or subtree scope and several hits per thread (W4-1)", () => {
    const at = (n: number) => "2026-12-02T00:00:0" + n + "Z";
    const family = [
      { ...thread("root", "Root", at(1), "p1", [answer("r1", "petrel one", at(1)), answer("r2", "petrel two", at(2))]) },
      { ...thread("child", "Child", at(3), "p1", [answer("r3", "petrel child", at(3))]) },
      { ...thread("other", "Other", at(4), "p1", [answer("r4", "petrel other", at(4))]) },
    ];
    (family[1]!.card as { parent?: unknown }).parent = { threadId: "root", byItemId: "i" };
    const base = { type: "search_threads", reqId: "r", clientRequestId: "k", query: "petrel" } as const;
    const one = searchFakeThreads(family, { ...base, scope: "thread", threadId: "root", hitsPerThread: 5 });
    expect(one.matches.map((m) => m.snippet)).toEqual(["petrel two", "petrel one"]);
    const tree = searchFakeThreads(family, { ...base, scope: "subtree", threadId: "root" });
    expect(tree.matches.map((m) => m.threadId).sort()).toEqual(["child", "root"]);
  });

  it("filters messages by role and day as the host does, leaving titles out", () => {
    const asked = (runId: string, text: string, at: string): LogLine =>
      ({
        v: 1, seq: 1, at, type: "item.completed", runId,
        item: { id: "u", threadId: "t", ordinal: 0, status: "completed", updatedAt: at, type: "user_message", messageId: "u-" + runId, text, createdBy: "user" },
      }) as unknown as LogLine;
    const world = [
      thread("t", "gannet title", "2026-12-05T00:00:00Z", "p1", [
        asked("r1", "gannet question", "2026-12-01T10:00:00Z"),
        answer("r2", "gannet answer", "2026-12-03T10:00:00Z"),
      ]),
      thread("u", "gannet only in title", "2026-12-06T00:00:00Z", "p1", []),
    ];
    const base = { type: "search_threads", reqId: "r", clientRequestId: "k", query: "gannet" } as const;
    // The newest hit is the agent's; a user filter still finds the person's older message.
    const mine = searchFakeThreads(world, { ...base, roles: ["user"] });
    expect(mine.matches.map((m) => [m.threadId, m.snippet])).toEqual([["t", "gannet question"]]);
    // until as a bare date covers that whole day; since is inclusive.
    const day = searchFakeThreads(world, { ...base, since: "2026-12-03", until: "2026-12-03" });
    expect(day.matches.map((m) => m.snippet)).toEqual(["gannet answer"]);
    const before = searchFakeThreads(world, { ...base, until: "2026-12-02" });
    expect(before.matches.map((m) => m.snippet)).toEqual(["gannet question"]);
  });
});
