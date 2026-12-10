import { describe, expect, it } from "@effect/vitest";
import * as Effect from "effect/Effect";
import { GOAT2_HISTORY_SEARCH_METHOD, historySearchRequest } from "@goat2/client/history-search";
import { registerGoat2HistorySearchMethods, searchGoat2History } from "./historySearchMethods.ts";
import { makeHostDouble } from "./testing/hostDouble.ts";
import { makeGoat2Wire } from "./wire.ts";

type Wire = Effect.Success<ReturnType<typeof makeGoat2Wire>>;
const scoped = <A, E>(
  fn: (host: ReturnType<typeof makeHostDouble>, wire: Wire) => Effect.Effect<A, E>,
  host = makeHostDouble(),
) =>
  Effect.runPromise(
    Effect.scoped(
      Effect.gen(function* () {
        const wire = yield* makeGoat2Wire(host.socket);
        return yield* fn(host, wire);
      }),
    ),
  );

const hit = (extra: Record<string, unknown>) => ({
  threadId: "t-1",
  title: "Fix mobile",
  status: "idle",
  updatedAt: "2026-12-10T10:00:00.000Z",
  archived: false,
  source: "assistant",
  snippet: "the find bar steps",
  messageId: "m-1",
  messageCreatedAt: "2026-12-10T09:59:00.000Z",
  ...extra,
});

describe("goat2.history.search (W4-1 on the phone)", () => {
  it("asks This thread with W4-1's scope, thread, hits per thread and context", () => {
    expect(historySearchRequest({ query: " find bar ", scope: "thread", threadId: "t-1" })).toEqual({
      type: "search_threads",
      query: "find bar",
      scope: "thread",
      threadId: "t-1",
      hitsPerThread: 5,
      contextMessages: 1,
      limit: 30,
    });
    expect(historySearchRequest({ query: "find", scope: "subtree", threadId: "t-1" })).toMatchObject({
      scope: "subtree",
      threadId: "t-1",
    });
    expect(historySearchRequest({ query: "find", scope: "all", threadId: "t-1" })).toEqual({
      type: "search_threads",
      query: "find",
      scope: "all",
      limit: 30,
    });
  });

  it("sends nothing for one character, a missing thread or another machine's thread", () => {
    expect(historySearchRequest({ query: " a ", scope: "all" })).toBeNull();
    expect(historySearchRequest({ query: "find", scope: "thread" })).toBeNull();
    expect(historySearchRequest({ query: "find", scope: "thread", threadId: "goat2-remote:studio:t-1" })).toBeNull();
    // Two characters count by code point, as the web dialog does.
    expect(historySearchRequest({ query: "검색", scope: "all" })).not.toBeNull();
  });

  it("sends the frame and maps hits, keeping a peer's machine in the thread id", async () => {
    const host = makeHostDouble({
      command: (frame) =>
        frame.type !== "search_threads"
          ? { type: "command_result", ok: true }
          : {
              type: "command_result",
              ok: true,
              value: {
                searchThreads: {
                  matches: [
                    hit({}),
                    hit({ threadId: "t-9", host: "node-b", hostName: "Studio", source: "user", messageId: undefined }),
                  ],
                  total: 2,
                  hasMore: false,
                  nextOffset: null,
                  truncated: true,
                  indexComplete: false,
                  localOnly: true,
                },
              },
            },
    });
    const { result, sent } = await scoped(
      (h, wire) =>
        Effect.map(searchGoat2History(wire, { query: "find", scope: "thread", threadId: "t-1" }), (result) => ({
          result,
          sent: h.sent,
        })),
      host,
    );
    expect(sent).toEqual([expect.objectContaining({ type: "search_threads", scope: "thread", threadId: "t-1" })]);
    expect(result).toEqual({
      hits: [
        {
          threadId: "t-1",
          title: "Fix mobile",
          source: "assistant",
          snippet: "the find bar steps",
          messageId: "m-1",
          messageCreatedAt: "2026-12-10T09:59:00.000Z",
          hostName: null,
        },
        {
          threadId: "goat2-remote:node-b:t-9",
          title: "Fix mobile",
          source: "user",
          snippet: "the find bar steps",
          messageId: null,
          messageCreatedAt: "2026-12-10T09:59:00.000Z",
          hostName: "Studio",
        },
      ],
      localOnly: true,
      truncated: true,
      indexComplete: false,
    });
  });

  it("is registered under goat2.history.search and fails when the host answers without results", async () => {
    const method = registerGoat2HistorySearchMethods()[GOAT2_HISTORY_SEARCH_METHOD];
    const host = makeHostDouble({ command: () => ({ type: "command_result", ok: true }) });
    const outcome = await scoped(
      (_h, wire) => Effect.flip(method(wire, { query: "find", scope: "all" })),
      host,
    );
    expect(String(outcome)).toContain("search results");
  });
});
