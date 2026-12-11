import { describe, expect, it } from "@effect/vitest";
import {
  ORCHESTRATION_V2_WS_METHODS,
  OrchestrationSearchThreadsError,
  ProjectId,
} from "@goat2/contracts";
import * as Effect from "effect/Effect";
import { registerGoat2SearchMethods, searchGoat2Threads } from "./searchMethods.ts";
import { recordGoat2ThreadCardMeta } from "./threadRegistry.ts";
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
  it("forwards real-only projectIds and limit to search_threads and maps hits", async () => {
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
              projectIds: [ProjectId.make("proj-1")],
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

  it("queries host unfiltered and filters accurately for folder-only synthetic projectIds", async () => {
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
                  threadId: "t-real",
                  projectId: "proj-1",
                  title: "Real project hit",
                  status: "idle",
                  updatedAt: "2026-12-01T10:00:00.000Z",
                  archived: false,
                  source: "user",
                  snippet: "Should be excluded in folder-only search",
                },
                {
                  threadId: "t-repo-a",
                  title: "Repo A hit",
                  status: "idle",
                  updatedAt: "2026-12-01T10:00:00.000Z",
                  archived: false,
                  source: "assistant",
                  snippet: "Matched inside /repo-a",
                  messageId: "m-a",
                  messageCreatedAt: "2026-12-01T09:50:00.000Z",
                },
                {
                  threadId: "t-repo-other",
                  title: "Repo C hit",
                  status: "idle",
                  updatedAt: "2026-12-01T10:00:00.000Z",
                  archived: false,
                  source: "user",
                  snippet: "Matched inside /repo-c",
                },
                {
                  threadId: "t-folderless-unknown",
                  title: "Unknown folderless hit",
                  status: "idle",
                  updatedAt: "2026-12-01T10:00:00.000Z",
                  archived: false,
                  source: "title",
                  snippet: "Thread not in registry",
                },
              ],
              total: 4,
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
        (h, wire) => {
          recordGoat2ThreadCardMeta(wire, {
            threadId: "t-repo-a",
            appliedSeq: 1,
            cwd: "/repo-a",
            projectId: null,
          });
          recordGoat2ThreadCardMeta(wire, {
            threadId: "t-repo-other",
            appliedSeq: 1,
            cwd: "/repo-c",
            projectId: null,
          });
          return Effect.map(
            searchGoat2Threads(wire, {
              query: "sidebar",
              limit: 2,
              projectIds: [
                ProjectId.make("goat2-folder:/repo-a"),
                ProjectId.make("goat2-folder:/repo-b"),
              ],
            }),
            (res) => ({ res, sent: h.sent }),
          );
        },
        host,
      ),
    );
    expect(sent).toHaveLength(1);
    expect(sent[0]).toMatchObject({ type: "search_threads", query: "sidebar" });
    expect(sent[0]).not.toHaveProperty("projectIds");
    expect(sent[0]).not.toHaveProperty("limit");
    expect(res).toEqual({
      matches: [
        {
          threadId: "t-repo-a",
          projectId: "goat2-folder:/repo-a",
          source: "assistant",
          snippet: "Matched inside /repo-a",
          messageCreatedAt: "2026-12-01T09:50:00.000Z",
          messageId: "m-a",
        },
      ],
    });
  });

  it("queries host unfiltered and retains both matching real projects and synthetic folders in mixed search", async () => {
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
                  threadId: "t-p1",
                  projectId: "proj-1",
                  title: "Project 1",
                  status: "idle",
                  updatedAt: "2026-12-01T10:00:00.000Z",
                  archived: false,
                  source: "assistant",
                  snippet: "Included real project",
                },
                {
                  threadId: "t-p2",
                  projectId: "proj-2",
                  title: "Project 2",
                  status: "idle",
                  updatedAt: "2026-12-01T10:00:00.000Z",
                  archived: false,
                  source: "user",
                  snippet: "Excluded real project",
                },
                {
                  threadId: "t-folder-hit",
                  title: "Folder hit",
                  status: "idle",
                  updatedAt: "2026-12-01T10:00:00.000Z",
                  archived: false,
                  source: "user",
                  snippet: "Included folder hit",
                },
                {
                  threadId: "t-folder-miss",
                  title: "Other folder hit",
                  status: "idle",
                  updatedAt: "2026-12-01T10:00:00.000Z",
                  archived: false,
                  source: "user",
                  snippet: "Excluded folder hit",
                },
              ],
              total: 4,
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
        (h, wire) => {
          recordGoat2ThreadCardMeta(wire, {
            threadId: "t-folder-hit",
            appliedSeq: 1,
            cwd: "/repo",
            projectId: null,
          });
          recordGoat2ThreadCardMeta(wire, {
            threadId: "t-folder-miss",
            appliedSeq: 1,
            cwd: "/other",
            projectId: null,
          });
          return Effect.map(
            searchGoat2Threads(wire, {
              query: "sidebar",
              limit: 10,
              titlesOnly: false,
              projectIds: [ProjectId.make("proj-1"), ProjectId.make("goat2-folder:/repo")],
            }),
            (res) => ({ res, sent: h.sent }),
          );
        },
        host,
      ),
    );
    expect(sent).toHaveLength(1);
    expect(sent[0]).toMatchObject({ type: "search_threads", query: "sidebar", titlesOnly: false });
    expect(sent[0]).not.toHaveProperty("projectIds");
    expect(res).toEqual({
      matches: [
        {
          threadId: "t-p1",
          projectId: "proj-1",
          source: "assistant",
          snippet: "Included real project",
          messageCreatedAt: null,
        },
        {
          threadId: "t-folder-hit",
          projectId: "goat2-folder:/repo",
          source: "user",
          snippet: "Included folder hit",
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
});

describe("GOAT 2 search: hits from other machines", () => {
  it("keeps a federated hit's machine in its thread id, so opening it reaches the owner", async () => {
    const hit = (threadId: string, extra: Record<string, unknown> = {}) => ({ threadId, title: "Same", status: "idle", updatedAt: "2026-12-04T00:00:00.000Z", archived: false, source: "title", snippet: "Same", ...extra });
    const host = makeHostDouble({
      command: (frame) => frame.type !== "search_threads"
        ? { type: "command_result", ok: true }
        : { type: "command_result", ok: true, value: { searchThreads: { matches: [hit("t-1"), hit("t-1", { host: "mbp-hub", hostName: "jun's MacBook Pro" })], total: 2, hasMore: false, nextOffset: null, truncated: false, indexComplete: true } } },
    });
    const res = await run(scoped((_h, wire) => searchGoat2Threads(wire, { query: "same" }), host));
    expect(res.matches.map((m) => m.threadId)).toEqual(["t-1", "goat2-remote:mbp-hub:t-1"]);
  });
});


describe("GOAT 2 search: a remote hit's folder", () => {
  it("never takes the folder of a local thread with the same id", async () => {
    const hit = (extra: Record<string, unknown> = {}) => ({ threadId: "t-1", title: "Same", status: "idle", updatedAt: "2026-12-04T00:00:00.000Z", archived: false, source: "title", snippet: "Same", ...extra });
    const host = makeHostDouble({
      command: (frame) => frame.type !== "search_threads"
        ? { type: "command_result", ok: true }
        : { type: "command_result", ok: true, value: { searchThreads: { matches: [hit(), hit({ host: "mbp-hub", hostName: "jun's MacBook Pro" })], total: 2, hasMore: false, nextOffset: null, truncated: false, indexComplete: true } } },
    });
    const res = await run(scoped((_h, wire) => {
      recordGoat2ThreadCardMeta(wire, { threadId: "t-1", appliedSeq: 1, cwd: "/local", projectId: null });
      return searchGoat2Threads(wire, { query: "same", projectIds: [ProjectId.make("goat2-folder:/local")] });
    }, host));
    expect(res.matches.map((m) => m.threadId)).toEqual(["t-1"]);
  });
});

