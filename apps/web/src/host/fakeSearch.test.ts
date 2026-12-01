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
    item: { id: "i", threadId: "t", ordinal: 0, status: "completed", updatedAt: at, body: { type: "assistant_message", messageId: "m-" + runId, text, streaming: false } },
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
});
