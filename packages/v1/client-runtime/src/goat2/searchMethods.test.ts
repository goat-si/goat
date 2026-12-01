import { describe, expect, it } from "@effect/vitest";
import {
  ORCHESTRATION_V2_WS_METHODS,
  OrchestrationSearchThreadsError,
  ProjectId,
} from "@goat/contracts";
import * as Effect from "effect/Effect";
import { registerGoat2SearchMethods, searchGoat2Threads } from "./searchMethods.ts";
import { makeHostDouble } from "./testing/hostDouble.ts";
import { makeGoat2Wire } from "./wire.ts";

type Wire = Effect.Success<ReturnType<typeof makeGoat2Wire>>;
const run = <A, E>(effect: Effect.Effect<A, E>) => Effect.runPromise(effect);
const scoped = <A, E>(
  fn: (host: ReturnType<typeof makeHostDouble>, wire: Wire) => Effect.Effect<A, E>,
  host = makeHostDouble(),
) =>
  Effect.scoped(
    Effect.gen(function* () {
      const wire = yield* makeGoat2Wire(host.socket);
      return yield* fn(host, wire);
    }),
  );

describe("GOAT 2 search methods", () => {
  it("forwards search_threads and maps hits to OrchestrationV2SearchThreadsResult", async () => {
    const host = makeHostDouble({
      command: (frame) => {
        if (frame.type !== "search_threads") return { type: "command_result", ok: true };
        return {
          type: "command_result",
          ok: true,
          value: {
            searchThreads: {
              matches: [
                {
                  threadId: "t-1",
                  projectId: "proj-1",
                  title: "Fix mobile",
                  status: "idle",
                  updatedAt: "2026-12-01T10:00:00.000Z",
                  archived: false,
                  source: "assistant",
                  snippet: "Fixed the Android sidebar",
                  messageId: "m-9",
                  messageCreatedAt: "2026-12-01T09:59:00.000Z",
                },
                {
                  threadId: "t-2",
                  title: "Title match",
                  status: "idle",
                  updatedAt: "2026-12-01T10:00:00.000Z",
                  archived: false,
                  source: "title",
                  snippet: "Title match",
                },
              ],
              total: 2,
              hasMore: false,
              nextOffset: null,
              truncated: false,
              indexComplete: true,
            },
          },
        };
      },
    });
    const { res, sent } = await run(
      scoped(
        (h, wire) =>
          Effect.map(
            searchGoat2Threads(wire, {
              query: "sidebar",
              limit: 10,
              titlesOnly: false,
              projectIds: [ProjectId.make("proj-1"), ProjectId.make("goat2-folder:/repo")],
            }),
            (res) => ({ res, sent: h.sent }),
          ),
        host,
      ),
    );
    expect(sent).toEqual([
      expect.objectContaining({
        type: "search_threads",
        query: "sidebar",
        limit: 10,
        titlesOnly: false,
        projectIds: ["proj-1"],
      }),
    ]);
    expect(res).toEqual({
      matches: [
        {
          threadId: "t-1",
          projectId: "proj-1",
          source: "assistant",
          snippet: "Fixed the Android sidebar",
          messageCreatedAt: "2026-12-01T09:59:00.000Z",
          messageId: "m-9",
        },
        {
          threadId: "t-2",
          projectId: "goat2-folder:",
          source: "user",
          snippet: "Title match",
          messageCreatedAt: null,
        },
      ],
    });
  });

  it("maps failures to OrchestrationSearchThreadsError and registers searchThreads", async () => {
    expect(Object.keys(registerGoat2SearchMethods())).toContain(ORCHESTRATION_V2_WS_METHODS.searchThreads);
    const host = makeHostDouble({
      command: () => ({
        type: "command_result",
        ok: false,
        error: { code: "unavailable", reason: "index_unavailable", message: "Index offline", retryable: true },
      }),
    });
    const err = await run(scoped((_h, wire) => Effect.flip(searchGoat2Threads(wire, { query: "test" })), host));
    expect(err).toBeInstanceOf(OrchestrationSearchThreadsError);
    expect(err.message).toBe("Index offline");
  });

  it("returns empty matches without querying the host when filtered only to synthetic folder project IDs", async () => {
    const { res, sent } = await run(
      scoped((host, wire) =>
        Effect.map(
          searchGoat2Threads(wire, {
            query: "sidebar",
            projectIds: [ProjectId.make("goat2-folder:/repo-a"), ProjectId.make("goat2-folder:/repo-b")],
          }),
          (res) => ({ res, sent: host.sent }),
        ),
      ),
    );
    expect(res).toEqual({ matches: [] });
    expect(sent).toHaveLength(0);
  });
});
