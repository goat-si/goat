// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ProjectId } from "@goat/contracts";
import type { ThreadSearchScope } from "@goat/client-runtime/state/thread-search";
import { HostClient } from "../../../host/client.ts";
import { demoWorld } from "../../../host/demoWorld.ts";
import { FakeHost } from "../../../host/fakeHost.ts";
import { HostProvider } from "../../../host/HostProvider.tsx";
import { memoryStorage } from "../../../host/outbox.ts";
import { OfflineTransport } from "../../../host/transport.ts";
import { GOAT2_ENVIRONMENT_ID } from "../goat2/environment.ts";
import { clearPalettePortStateForTests, installPalettePort } from "../goat2/palette/palettePort.ts";
import type {
  HostThreadSearcher,
  PaletteThreadSearchRequest,
} from "../goat2/palette/search.ts";
import { useThreadSearch } from "./queries.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const ENVS = [GOAT2_ENVIRONMENT_ID] as const;

type SearchOutput = ReturnType<typeof useThreadSearch>;

describe("useThreadSearch seam (queries.ts)", () => {
  let container: HTMLDivElement;
  let root: Root;

  beforeEach(() => {
    vi.useFakeTimers();
    clearPalettePortStateForTests();
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
  });

  afterEach(async () => {
    await act(async () => {
      root.unmount();
    });
    container.remove();
    clearPalettePortStateForTests();
    vi.useRealTimers();
    vi.restoreAllMocks();
  });

  async function makeConnectedClient(searcher?: HostThreadSearcher): Promise<HostClient> {
    const fake = new FakeHost(demoWorld(), { connect: "open" });
    const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: null });
    if (searcher) {
      (client as unknown as { searchThreads: HostThreadSearcher }).searchThreads = searcher;
    }
    await vi.advanceTimersByTimeAsync(20);
    return client;
  }

  async function renderAndSettle(element: ReturnType<typeof createElement>): Promise<void> {
    await act(async () => {
      root.render(element);
    });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(250);
    });
  }

  it("works directly via HostClient even when V1CommandPalette is unmounted (palettePort is null)", async () => {
    const requests: PaletteThreadSearchRequest[] = [];
    const client = await makeConnectedClient(async (request) => {
      requests.push(request);
      return {
        matches: [
          {
            threadId: "t-host-1",
            projectId: "proj-alpha",
            title: "Alpha thread",
            updatedAt: "2026-11-30T12:00:00.000Z",
            source: "user_message",
            snippet: "Matched via direct host client",
            messageId: "m-1",
          },
        ],
      };
    });

    let latest: SearchOutput | null = null;
    function Harness({ query, options }: { query: string; options?: ThreadSearchScope }) {
      latest = useThreadSearch(ENVS, query, options);
      return null;
    }

    await renderAndSettle(
      createElement(HostProvider, {
        value: { client, now: () => new Date(), desktop: false, build: null },
        children: createElement(Harness, { query: "direct" }),
      }),
    );

    expect(requests).toHaveLength(1);
    expect(requests[0]?.query).toBe("direct");
    expect(latest?.matches).toHaveLength(1);
    expect(latest?.matches[0]?.threadId).toBe("t-host-1");
    expect(latest?.matches[0]?.source).toBe("user");
    expect(latest?.matches[0]?.snippet).toBe("Matched via direct host client");
    expect(latest?.isPending).toBe(false);
    expect(latest?.failed).toBe(false);
  });

  it("forwards single and multi projectIds on the wire and filters out out-of-scope / ungrouped hits", async () => {
    const requests: PaletteThreadSearchRequest[] = [];
    const client = await makeConnectedClient(async (request) => {
      requests.push(request);
      return {
        matches: [
          {
            threadId: "t-p1",
            projectId: "proj-1",
            title: "Project 1",
            updatedAt: "2026-11-30T12:00:00.000Z",
            source: "assistant_message",
            snippet: "Billing match in proj-1",
          },
          {
            threadId: "t-p2",
            projectId: "proj-2",
            title: "Project 2",
            updatedAt: "2026-11-30T12:00:00.000Z",
            source: "assistant_message",
            snippet: "Billing match in proj-2",
          },
          {
            threadId: "t-p3",
            projectId: "proj-3",
            title: "Project 3",
            updatedAt: "2026-11-30T12:00:00.000Z",
            source: "assistant_message",
            snippet: "Billing match in proj-3",
          },
          {
            threadId: "t-ungrouped",
            title: "Ungrouped",
            updatedAt: "2026-11-30T12:01:00.000Z",
            source: "assistant_message",
            snippet: "Billing match without projectId",
          },
        ],
      };
    });

    let latest: SearchOutput | null = null;
    function Harness({ query, options }: { query: string; options?: ThreadSearchScope }) {
      latest = useThreadSearch(ENVS, query, options);
      return null;
    }

    // 1. Single project scope forwards wire projectIds: ["proj-1"], drops ungrouped & other projects.
    await renderAndSettle(
      createElement(HostProvider, {
        value: { client, now: () => new Date(), desktop: false, build: null },
        children: createElement(Harness, {
          query: "billing",
          options: { projectIds: [ProjectId.make("proj-1")] },
        }),
      }),
    );

    expect(requests).toHaveLength(1);
    expect(requests[0]?.projectIds).toEqual(["proj-1"]);
    expect(requests[0]?.projectId).toBeUndefined();
    expect(latest?.matches.map((m) => m.threadId)).toEqual(["t-p1"]);

    // 2. Multi-project scope forwards all projectIds on the wire and keeps only scoped matches.
    await renderAndSettle(
      createElement(HostProvider, {
        value: { client, now: () => new Date(), desktop: false, build: null },
        children: createElement(Harness, {
          query: "billing",
          options: { projectIds: [ProjectId.make("proj-2"), ProjectId.make("proj-1")] },
        }),
      }),
    );

    expect(requests).toHaveLength(2);
    expect(requests[1]?.projectIds).toEqual(["proj-1", "proj-2"]);
    expect(requests[1]?.projectId).toBeUndefined();
    expect(latest?.matches.map((m) => m.threadId)).toEqual(["t-p1", "t-p2"]);
  });

  it("sends wire projectIds through HostClient -> FakeHost so scoped matches survive >20 newer hits in other projects", async () => {
    const world = demoWorld();
    const template = Object.values(world.threads)[0]!;
    const makeMessageThread = (id: string, projectId: string | null, updatedAt: string, text: string) => ({
      ...template,
      card: {
        ...template.card,
        id,
        projectId,
        title: `Thread ${id}`,
        updatedAt,
        archivedAt: null,
      },
      lines: [
        {
          v: 1 as const,
          seq: 1,
          epoch: 1,
          at: updatedAt,
          type: "item.completed" as const,
          runId: `run-${id}`,
          item: {
            id: `item-${id}`,
            at: updatedAt,
            body: {
              type: "assistant_message" as const,
              messageId: `msg-${id}`,
              text,
              streaming: false,
            },
          },
        },
      ],
    });

    // 25 newer threads in proj-other + 1 ungrouped thread + 1 older target thread in proj-target.
    const threads: typeof world.threads = {};
    for (let i = 0; i < 25; i++) {
      const id = `other-${String(i).padStart(2, "0")}`;
      const ts = new Date(Date.parse("2026-12-01T12:00:00.000Z") + i * 60_000).toISOString();
      threads[id] = makeMessageThread(id, "proj-other", ts, `Other project invoice sentinel ${i}`);
    }
    threads["ungrouped-1"] = makeMessageThread(
      "ungrouped-1",
      null,
      "2026-12-01T13:00:00.000Z",
      "Ungrouped invoice sentinel",
    );
    threads["target-1"] = makeMessageThread(
      "target-1",
      "proj-target",
      "2026-11-30T08:00:00.000Z",
      "Scoped target invoice sentinel",
    );

    const fake = new FakeHost({ ...world, threads }, { connect: "open" });
    const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: null });
    await vi.advanceTimersByTimeAsync(20);

    let latest: SearchOutput | null = null;
    function Harness() {
      latest = useThreadSearch(ENVS, "sentinel", { projectIds: [ProjectId.make("proj-target")] });
      return null;
    }

    await renderAndSettle(
      createElement(HostProvider, {
        value: { client, now: () => new Date(), desktop: false, build: null },
        children: createElement(Harness),
      }),
    );

    const sent = fake.received.filter((f) => (f as { type?: string }).type === "search_threads");
    expect(sent).toHaveLength(1);
    expect(sent[0]).toMatchObject({
      type: "search_threads",
      query: "sentinel",
      projectIds: ["proj-target"],
    });
    expect("projectId" in (sent[0] as Record<string, unknown>)).toBe(false);
    expect(latest?.matches.map((m) => m.threadId)).toEqual(["target-1"]);
    expect(latest?.matches[0]?.projectId).toBe("proj-target");
    expect(latest?.matches[0]?.snippet).toContain("Scoped target invoice sentinel");
  });

  it("filters out source === 'title' instead of coercing it into 'assistant'", async () => {
    const client = await makeConnectedClient(async () => ({
      matches: [
        {
          threadId: "t-title-only",
          projectId: "proj-1",
          title: "Billing",
          updatedAt: "2026-11-30T12:00:00.000Z",
          source: "title",
          snippet: "Billing",
        },
        {
          threadId: "t-msg",
          projectId: "proj-1",
          title: "Ops",
          updatedAt: "2026-11-30T12:00:00.000Z",
          source: "assistant_message",
          snippet: "Billing webhook verified",
        },
      ],
    }));

    let latest: SearchOutput | null = null;
    function Harness({ query }: { query: string }) {
      latest = useThreadSearch(ENVS, query);
      return null;
    }

    await renderAndSettle(
      createElement(HostProvider, {
        value: { client, now: () => new Date(), desktop: false, build: null },
        children: createElement(Harness, { query: "billing" }),
      }),
    );

    expect(latest?.matches.map((m) => [m.threadId, m.source])).toEqual([["t-msg", "assistant"]]);
  });

  it("skips 2-char Latin queries while triggering remote search for 2-char Korean/CJK and 3-char Latin", async () => {
    const queries: string[] = [];
    const client = await makeConnectedClient(async (request) => {
      queries.push(request.query);
      return {
        matches: [
          {
            threadId: "t-cjk",
            projectId: "proj-1",
            title: "CJK thread",
            updatedAt: "2026-11-30T12:00:00.000Z",
            source: "user_message",
            snippet: `Hit for ${request.query}`,
          },
        ],
      };
    });

    let latest: SearchOutput | null = null;
    function Harness({ query }: { query: string }) {
      latest = useThreadSearch(ENVS, query);
      return null;
    }

    const renderQuery = async (query: string) => {
      await renderAndSettle(
        createElement(HostProvider, {
          value: { client, now: () => new Date(), desktop: false, build: null },
          children: createElement(Harness, { query }),
        }),
      );
    };

    // 2-char Latin -> skipped (no host RPC spam)
    await renderQuery("ab");
    expect(queries).toEqual([]);
    expect(latest?.matches).toEqual([]);
    expect(latest?.isPending).toBe(false);

    // 2-char Korean -> triggers remote search
    await renderQuery("검색");
    expect(queries).toEqual(["검색"]);
    expect(latest?.matches).toHaveLength(1);
    expect(latest?.matches[0]?.snippet).toBe("Hit for 검색");

    // 3-char Latin -> triggers remote search
    await renderQuery("abc");
    expect(queries).toEqual(["검색", "abc"]);
    expect(latest?.matches[0]?.snippet).toBe("Hit for abc");
  });

  it("still honors an explicit palettePort.searcher override in tests", async () => {
    const offlineClient = new HostClient(new OfflineTransport(), {
      outbox: memoryStorage(),
      cache: null,
      demo: null,
    });
    const overrideSearcher = vi.fn<HostThreadSearcher>(async () => ({
      matches: [
        {
          threadId: "t-override",
          projectId: "proj-1",
          title: "Override",
          updatedAt: "2026-11-30T12:00:00.000Z",
          source: "assistant_message",
          snippet: "Served by palettePort override",
        },
      ],
    }));

    installPalettePort({
      browse: async () => ({ error: { message: "unused" } }),
      openProjectFolder: async () => ({ error: "unused" }),
      cards: () => ({}),
      openThread: () => {},
      openNewThread: () => {},
      openBot: () => {},
      projectsUnavailable: () => null,
      connected: true,
      bots: [],
      searcher: overrideSearcher,
    });

    let latest: SearchOutput | null = null;
    function Harness() {
      latest = useThreadSearch(ENVS, "override");
      return null;
    }

    await renderAndSettle(
      createElement(HostProvider, {
        value: { client: offlineClient, now: () => new Date(), desktop: false, build: null },
        children: createElement(Harness),
      }),
    );

    expect(overrideSearcher).toHaveBeenCalledTimes(1);
    expect(latest?.matches[0]?.threadId).toBe("t-override");
  });

  it("treats explicit empty projectIds: [] as an empty scope and fires zero remote RPCs", async () => {
    const searcher = vi.fn<HostThreadSearcher>(async () => ({
      matches: [
        {
          threadId: "t-should-not-search",
          projectId: "proj-1",
          title: "Unscoped",
          updatedAt: "2026-11-30T12:00:00.000Z",
          source: "assistant_message",
          snippet: "Should never be returned",
        },
      ],
    }));
    const client = await makeConnectedClient(searcher);

    let latest: SearchOutput | null = null;
    function Harness() {
      latest = useThreadSearch(ENVS, "billing", { projectIds: [] });
      return null;
    }

    await renderAndSettle(
      createElement(HostProvider, {
        value: { client, now: () => new Date(), desktop: false, build: null },
        children: createElement(Harness),
      }),
    );

    expect(searcher).not.toHaveBeenCalled();
    expect(latest?.matches).toEqual([]);
    expect(latest?.query).toBe("");
    expect(latest?.isPending).toBe(false);
    expect(latest?.failed).toBe(false);
  });

  it("never treats offline results as settled on reconnect (connected: false -> true) and clears stale hits on searcher swap", async () => {
    const offlineClient = new HostClient(new OfflineTransport(), {
      outbox: memoryStorage(),
      cache: null,
      demo: null,
    });
    const searcherA = vi.fn<HostThreadSearcher>(async (req) => ({
      matches: [
        {
          threadId: "t-from-a",
          projectId: "proj-1",
          title: "From A",
          updatedAt: "2026-11-30T12:00:00.000Z",
          source: "assistant_message",
          snippet: `A hit for ${req.query}`,
        },
      ],
    }));
    const searcherB = vi.fn<HostThreadSearcher>(async (req) => ({
      matches: [
        {
          threadId: "t-from-b",
          projectId: "proj-1",
          title: "From B",
          updatedAt: "2026-11-30T12:00:00.000Z",
          source: "assistant_message",
          snippet: `B hit for ${req.query}`,
        },
      ],
    }));

    const install = (connected: boolean, searcher: HostThreadSearcher) => {
      installPalettePort({
        browse: async () => ({ error: { message: "unused" } }),
        openProjectFolder: async () => ({ error: "unused" }),
        cards: () => ({}),
        openThread: () => {},
        openNewThread: () => {},
        openBot: () => {},
        projectsUnavailable: () => null,
        connected,
        bots: [],
        searcher,
      });
    };

    let latest: SearchOutput | null = null;
    function Harness() {
      latest = useThreadSearch(ENVS, "billing");
      return null;
    }

    // 1. Start offline -> no RPC, not pending, empty matches.
    install(false, searcherA);
    await renderAndSettle(
      createElement(HostProvider, {
        value: { client: offlineClient, now: () => new Date(), desktop: false, build: null },
        children: createElement(Harness),
      }),
    );
    expect(searcherA).not.toHaveBeenCalled();
    expect(latest?.matches).toEqual([]);
    expect(latest?.isPending).toBe(false);

    // 2. Reconnect (false -> true): render-1 must immediately enter pending (NOT settled empty!).
    await act(async () => {
      install(true, searcherA);
    });
    expect(latest?.isPending).toBe(true);
    expect(latest?.matches).toEqual([]);

    await act(async () => {
      await vi.advanceTimersByTimeAsync(250);
    });
    expect(searcherA).toHaveBeenCalledTimes(1);
    expect(latest?.isPending).toBe(false);
    expect(latest?.matches.map((m) => m.threadId)).toEqual(["t-from-a"]);

    // 3. Swap searcher (A -> B): render-1 immediately drops stale matches from A and enters pending.
    await act(async () => {
      install(true, searcherB);
    });
    expect(latest?.isPending).toBe(true);
    expect(latest?.matches).toEqual([]);

    await act(async () => {
      await vi.advanceTimersByTimeAsync(250);
    });
    expect(searcherB).toHaveBeenCalledTimes(1);
    expect(latest?.isPending).toBe(false);
    expect(latest?.matches.map((m) => m.threadId)).toEqual(["t-from-b"]);
  });
});
