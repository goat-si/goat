// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { Project, ThreadCard } from "@goat2/contracts-rs";
import { threadKey } from "../../../../host/threadIdentity.ts";
import {
  fuzzyScore,
  mergeThreadSearchResults,
  resolveHostThreadSearcher,
  searchLocalThreads,
  usePaletteRemoteThreadSearch,
  type HostThreadSearcher,
  type RemoteThreadSearchState,
} from "./search.ts";

(globalThis as unknown as { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

function makeCard(id: string, title: string, overrides: Partial<ThreadCard> = {}): ThreadCard {
  return {
    id,
    kind: "user",
    botId: null,
    title,
    projectId: "proj-1",
    parent: null,
    engine: {
      providerInstanceId: "codex",
      modelSelection: { instanceId: "codex", model: "gpt-6" },
      runtimeMode: "full_access",
      cwd: "/Users/dev/app",
    },
    status: "idle",
    needsYou: null,
    latestAnswerExcerpt: "",
    archivedAt: null,
    updatedAt: "2026-11-30T12:00:00.000Z",
    appliedSeq: 1,
    ...overrides,
  };
}

const PROJECTS: Project[] = [
  {
    id: "proj-1",
    title: "goat-app",
    workspaceRoot: "/Users/dev/goat-app",
    defaultModelSelection: null,
    scripts: [],
    createdAt: "2026-11-28T00:00:00.000Z",
    updatedAt: "2026-11-28T00:00:00.000Z",
    deletedAt: null,
  },
];

describe("palette host search seam (search.ts)", () => {
  it("keeps equal thread IDs from different machines distinct in search results", () => {
    const machine = { nodeId: "peer", name: "Peer" };
    const remote = makeCard("same", "Remote thread", { machine });
    const local = makeCard("same", "Local thread");
    const hits = searchLocalThreads({ same: local, [threadKey(remote.id, machine)]: remote }, PROJECTS, "thread");
    expect(hits.map((hit) => hit.threadId).sort()).toEqual([threadKey("same", machine), "same"].sort());
  });
  beforeEach(() => {
    vi.useFakeTimers();
  });

  afterEach(() => {
    vi.useRealTimers();
  });

  it("scores fuzzy multi-token queries across local thread cards and merges remote hits", () => {
    expect(fuzzyScore("appst", "Appearance settings")).not.toBeNull();
    expect(fuzzyScore("zzz", "Appearance settings")).toBeNull();

    const cards: Record<string, ThreadCard> = {
      t1: makeCard("t1", "Fix OAuth redirect", { latestAnswerExcerpt: "Refreshed PKCE flow" }),
      t2: makeCard("t2", "Database migration", { updatedAt: "2026-11-30T11:00:00.000Z" }),
    };

    const local = searchLocalThreads(cards, PROJECTS, "oauth");
    expect(local.map((h) => h.threadId)).toEqual(["t1"]);

    const merged = mergeThreadSearchResults(
      local,
      [
        {
          threadId: "t1",
          title: "Fix OAuth redirect",
          updatedAt: "2026-11-30T12:00:00.000Z",
          source: "assistant_message",
          snippet: "The PKCE verifier matched the callback.",
          messageId: "m-1",
        },
        {
          threadId: "t2",
          title: "Database migration",
          updatedAt: "2026-11-30T11:00:00.000Z",
          source: "user_message",
          snippet: "Check oauth token table columns.",
          messageId: "m-2",
        },
      ],
      cards,
      PROJECTS,
    );
    expect(merged.map((h) => h.threadId)).toEqual(["t1", "t2"]);
    expect(merged[0]?.snippet).toBe("The PKCE verifier matched the callback.");
    expect(merged[1]?.snippet).toBe("Check oauth token table columns.");
  });

  it("detects searchThreads on HostClient and unwraps both direct and command_result shapes", async () => {
    expect(resolveHostThreadSearcher(null)).toBeNull();
    expect(resolveHostThreadSearcher({})).toBeNull();

    const directClient = {
      searchThreads: vi.fn(async () => ({
        matches: [
          {
            threadId: "t1",
            title: "Direct",
            updatedAt: "2026-11-30T12:00:00.000Z",
            source: "user_message",
            snippet: "direct hit",
          },
        ],
      })),
    };
    const directSearcher = resolveHostThreadSearcher(directClient);
    expect(directSearcher).not.toBeNull();
    const res1 = await directSearcher!({ query: "direct" });
    expect(res1.matches).toHaveLength(1);
    expect(res1.matches[0]?.snippet).toBe("direct hit");

    const wrappedClient = {
      searchThreads: vi.fn(async () => ({
        ok: true,
        value: {
          searchThreads: {
            matches: [
              {
                threadId: "t2",
                title: "Wrapped",
                updatedAt: "2026-11-30T12:00:00.000Z",
                source: "assistant_message",
                snippet: "wrapped hit",
              },
            ],
          },
        },
      })),
    };
    const wrappedSearcher = resolveHostThreadSearcher(wrappedClient);
    const res2 = await wrappedSearcher!({ query: "wrapped" });
    expect(res2.matches[0]?.threadId).toBe("t2");

    const failingClient = {
      searchThreads: vi.fn(async () => ({ ok: false, error: { message: "Index busy" } })),
    };
    const failingSearcher = resolveHostThreadSearcher(failingClient);
    await expect(failingSearcher!({ query: "err" })).rejects.toThrow("Index busy");

    // Normalizes legacy singular projectId and plural projectIds onto wire `projectIds` (never unknown `projectId`).
    const scopedClient = { searchThreads: vi.fn(async () => ({ matches: [] })) };
    const scopedSearcher = resolveHostThreadSearcher(scopedClient)!;
    await scopedSearcher({ query: "scope", projectId: "proj-legacy", limit: 20 });
    expect(scopedClient.searchThreads).toHaveBeenLastCalledWith(
      { query: "scope", projectIds: ["proj-legacy"], limit: 20 },
      undefined,
    );
    await scopedSearcher({ query: "scope", projectIds: ["proj-a", "proj-b", "proj-a"], limit: 20 });
    expect(scopedClient.searchThreads).toHaveBeenLastCalledWith(
      { query: "scope", projectIds: ["proj-a", "proj-b"], limit: 20 },
      undefined,
    );
    expect(await scopedSearcher({ query: "scope", projectIds: [] })).toEqual({ matches: [] });
    expect(scopedClient.searchThreads).toHaveBeenCalledTimes(2);
  });

  it("debounces remote searches, cancels stale requests, and never caches failures", async () => {
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root: Root = createRoot(container);

    let latest: RemoteThreadSearchState | null = null;
    function Harness(props: { query: string; connected: boolean; searcher: HostThreadSearcher }) {
      latest = usePaletteRemoteThreadSearch({
        query: props.query,
        active: true,
        connected: props.connected,
        searcher: props.searcher,
        debounceMs: 100,
      });
      return null;
    }

    let attempt = 0;
    const searcher = vi.fn<HostThreadSearcher>(async (req) => {
      attempt += 1;
      if (attempt === 1) throw new Error("Temporary search outage");
      return {
        matches: [
          {
            threadId: "t1",
            title: "Recovered",
            updatedAt: "2026-11-30T12:00:00.000Z",
            source: "assistant_message",
            snippet: `Matched ${req.query}`,
          },
        ],
      };
    });

    await act(async () => {
      root.render(createElement(Harness, { query: "pkce", connected: true, searcher }));
    });
    expect(latest!.loading).toBe(true);
    expect(searcher).not.toHaveBeenCalled();

    await act(async () => {
      await vi.advanceTimersByTimeAsync(110);
    });
    expect(searcher).toHaveBeenCalledTimes(1);
    expect(latest!.failed).toBe(true);
    expect(latest!.matches).toEqual([]);

    // Retyping retries cleanly without caching the prior failure.
    await act(async () => {
      root.render(createElement(Harness, { query: "pkce flow", connected: true, searcher }));
    });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(110);
    });
    expect(searcher).toHaveBeenCalledTimes(2);
    expect(latest!.failed).toBe(false);
    expect(latest!.matches[0]?.snippet).toBe("Matched pkce flow");

    await act(async () => {
      root.unmount();
    });
    container.remove();
  });
});
