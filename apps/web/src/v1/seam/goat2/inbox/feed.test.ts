import { describe, expect, it } from "vitest";
import { goat2InboxFeed } from "./feed.ts";
import type { Goat2InboxSource } from "./source.ts";

const card = (id: string) => ({ id, title: "Thread " + id }) as unknown as Goat2InboxSource["cards"][string];
const approval = (requestId: string, at: string) => ({ type: "request.opened", requestId, runId: "r", itemId: null, kind: "approval", summary: "Run it?", at }) as unknown as Goat2InboxSource["threads"][string]["open"][number];

describe("GOAT 2 inbox feed", () => {
  it("lists each open request of the waiting threads, so two approvals in one thread count two", () => {
    const source: Goat2InboxSource = {
      connected: true,
      waiting: ["a"],
      cards: { a: card("a") },
      threads: { a: { open: [approval("req-1", "2026-11-29T00:00:00Z"), approval("req-2", "2026-11-29T00:01:00Z")], items: {}, caughtUp: true } },
    };
    const feed = goat2InboxFeed(source);
    expect(feed?.items.map((i) => i.pending?.requestId)).toEqual(["req-1", "req-2"]);
    expect(feed?.items.every((i) => i.status === "open" && i.routedTo === "person" && i.source === "pending_request")).toBe(true);
  });
  it("is not complete (null) while a waiting thread has not loaded", () => {
    expect(goat2InboxFeed({ connected: true, waiting: ["a"], cards: { a: card("a") }, threads: {} })).toBeNull();
    expect(goat2InboxFeed({ connected: true, waiting: ["a"], cards: { a: card("a") }, threads: { a: { open: [], items: {}, caughtUp: false } } })).toBeNull();
  });
});
