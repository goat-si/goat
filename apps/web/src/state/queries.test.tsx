// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { EnvironmentId, ProjectId, type ProjectEntry } from "@goat2/contracts";
import type { ProjectSearchEntriesInput } from "@goat2/contracts-rs";
import type { ThreadSearchScope } from "@goat2/client-runtime/state/thread-search";
import { HostClient } from "../host/client.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { FakeHost } from "../host/fakeHost.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import { OfflineTransport } from "../host/transport.ts";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";
import { setGoat2FilesClient } from "../files/hostFiles.ts";
import { clearPalettePortStateForTests, installPalettePort } from "../palette/palettePort.ts";
import type {
  HostThreadSearcher,
  PaletteThreadSearchRequest,
} from "../palette/search.ts";
import {
  useProjectPathSearch,
  useThreadSearch,
  type ProjectPathSearchTarget,
} from "./queries.ts";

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

    let latest: SearchOutput | null = null as SearchOutput | null;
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

    let latest: SearchOutput | null = null as SearchOutput | null;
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
        kind: "user" as const,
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
          // A line's item is the flattened wire TurnItem: its kind's fields sit beside the common ones.
          item: {
            id: `item-${id}`,
            at: updatedAt,
            type: "assistant_message" as const,
            messageId: `msg-${id}`,
            text,
            streaming: false,
          },
        },
      ],
    } as unknown as typeof template);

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

    let latest: SearchOutput | null = null as SearchOutput | null;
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

    let latest: SearchOutput | null = null as SearchOutput | null;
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

    let latest: SearchOutput | null = null as SearchOutput | null;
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

    let latest: SearchOutput | null = null as SearchOutput | null;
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

    let latest: SearchOutput | null = null as SearchOutput | null;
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

    let latest: SearchOutput | null = null as SearchOutput | null;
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
    expect(latest?.allHostsFailed).toBe(true);
    expect(latest?.failed).toBe(true);

    // 2. Reconnect (false -> true): render-1 must immediately enter pending (NOT settled empty!).
    await act(async () => {
      install(true, searcherA);
    });
    expect(latest?.isPending).toBe(true);
    expect(latest?.allHostsFailed).toBe(false);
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

  it("requests user non-side-chat hits, filters bot/worker/sideChat defensively, and preserves peer host as environmentId", async () => {
    const searcher = vi.fn<HostThreadSearcher>(async () => ({
      matches: [
        {
          threadId: "t-remote",
          host: "m2",
          hostName: "Mac Studio",
          kind: "user",
          title: "Remote hit",
          updatedAt: "2026-11-30T12:00:00.000Z",
          source: "assistant_message",
          snippet: "Peer answer matched billing query",
        },
        {
          threadId: "t-bot",
          kind: "bot",
          title: "Bot hit",
          updatedAt: "2026-11-30T12:00:00.000Z",
          source: "assistant_message",
          snippet: "Bot billing reply",
        },
        {
          threadId: "t-worker",
          kind: "worker",
          title: "Worker hit",
          updatedAt: "2026-11-30T12:00:00.000Z",
          source: "assistant_message",
          snippet: "Worker billing reply",
        },
        {
          threadId: "t-side",
          kind: "user",
          sideChat: true,
          title: "Side hit",
          updatedAt: "2026-11-30T12:00:00.000Z",
          source: "assistant_message",
          snippet: "Side chat billing reply",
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
      searcher,
    });

    let latest: SearchOutput | null = null as SearchOutput | null;
    function Harness() {
      latest = useThreadSearch(ENVS, "billing");
      return null;
    }

    await renderAndSettle(createElement(Harness));
    await act(async () => {
      await vi.advanceTimersByTimeAsync(250);
    });
    expect(searcher).toHaveBeenCalledWith(
      expect.objectContaining({ query: "billing", kinds: ["user"], excludeSideChats: true }),
      expect.any(AbortSignal),
    );
    expect(latest?.matches).toHaveLength(1);
    expect(latest?.matches[0]).toMatchObject({
      environmentId: "m2",
      threadId: "t-remote",
      snippet: "Peer answer matched billing query",
    });
  });
});

type PathSearchOutput = ReturnType<typeof useProjectPathSearch>;

describe("useProjectPathSearch seam (queries.ts)", () => {
  let container: HTMLDivElement;
  let root: Root;

  beforeEach(() => {
    vi.useFakeTimers();
    clearPalettePortStateForTests();
    setGoat2FilesClient(null);
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
  });

  afterEach(async () => {
    await act(async () => {
      root.unmount();
    });
    container.remove();
    setGoat2FilesClient(null);
    clearPalettePortStateForTests();
    vi.useRealTimers();
    vi.restoreAllMocks();
  });

  function makeFakeSearchClient(
    impl: (input: ProjectSearchEntriesInput) => Promise<{
      readonly ok: boolean;
      readonly value?: {
        readonly workspaceSearchEntries?: {
          readonly entries: ReadonlyArray<ProjectEntry>;
          readonly truncated: boolean;
        };
      };
      readonly error?: { readonly message?: string };
    }>,
  ) {
    const workspaceSearchEntries = vi.fn(impl);
    return {
      client: { workspaceSearchEntries, setDocumentHidden: () => {} } as unknown as HostClient,
      workspaceSearchEntries,
    };
  }

  it("skips RPC on empty/whitespace queries by default and supports allowEmptyQuery with kind/imageOnly", async () => {
    const { client, workspaceSearchEntries } = makeFakeSearchClient(async (input) => ({
      ok: true,
      value: {
        workspaceSearchEntries: {
          entries: [{ path: `match/${input.query || "recent"}.png`, kind: "file" }],
          truncated: false,
        },
      },
    }));

    let latest: PathSearchOutput | null = null as PathSearchOutput | null;
    function Harness({
      target,
      limit,
      allowEmptyQuery,
    }: {
      target: ProjectPathSearchTarget;
      limit: number;
      allowEmptyQuery?: boolean | undefined;
    }) {
      latest = useProjectPathSearch(
        target,
        limit,
        allowEmptyQuery !== undefined ? { allowEmptyQuery } : undefined,
      );
      return null;
    }

    const renderWith = async (
      target: ProjectPathSearchTarget,
      limit = 200,
      allowEmptyQuery?: boolean,
    ) => {
      await act(async () => {
        root.render(
          createElement(HostProvider, {
            value: { client, now: () => new Date(), desktop: false, build: null },
            children: createElement(Harness, { target, limit, allowEmptyQuery }),
          }),
        );
      });
    };

    await renderWith({ environmentId: GOAT2_ENVIRONMENT_ID, cwd: "/repo", query: "   " });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(200);
    });
    expect(workspaceSearchEntries).not.toHaveBeenCalled();
    expect(latest?.entries).toEqual([]);
    expect(latest?.error).toBeNull();
    expect(latest?.isPending).toBe(false);
    expect(latest?.truncated).toBe(false);

    await renderWith(
      {
        environmentId: GOAT2_ENVIRONMENT_ID,
        cwd: "/repo",
        query: "",
        kind: "file",
        imageOnly: true,
      },
      50,
      true,
    );
    expect(latest?.isPending).toBe(true);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(150);
    });
    expect(workspaceSearchEntries).toHaveBeenCalledTimes(1);
    expect(workspaceSearchEntries).toHaveBeenCalledWith({
      cwd: "/repo",
      query: "",
      limit: 50,
      kind: "file",
      imageOnly: true,
    });
    expect(latest?.entries).toEqual([{ path: "match/recent.png", kind: "file" }]);
    expect(latest?.isPending).toBe(false);
    expect(latest?.error).toBeNull();
  });

  it("debounces rapid queries, discards stale out-of-order responses, and cancels when cleared", async () => {
    const resolvers = new Map<
      string,
      (value: {
        readonly ok: true;
        readonly value: {
          readonly workspaceSearchEntries: {
            readonly entries: ReadonlyArray<ProjectEntry>;
            readonly truncated: boolean;
          };
        };
      }) => void
    >();
    const { client, workspaceSearchEntries } = makeFakeSearchClient(
      (input) =>
        new Promise((resolve) => {
          resolvers.set(input.query, resolve);
        }),
    );

    let latest: PathSearchOutput | null = null as PathSearchOutput | null;
    function Harness({ query }: { query: string }) {
      latest = useProjectPathSearch({ environmentId: GOAT2_ENVIRONMENT_ID, cwd: "/repo", query }, 200);
      return null;
    }
    const renderQuery = async (query: string) => {
      await act(async () => {
        root.render(
          createElement(HostProvider, {
            value: { client, now: () => new Date(), desktop: false, build: null },
            children: createElement(Harness, { query }),
          }),
        );
      });
    };

    // Rapid typing within 120ms only sends the final query.
    await renderQuery("a");
    expect(latest?.isPending).toBe(true);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(50);
    });
    await renderQuery("ap");
    await act(async () => {
      await vi.advanceTimersByTimeAsync(50);
    });
    await renderQuery("app");
    expect(workspaceSearchEntries).not.toHaveBeenCalled();

    await act(async () => {
      await vi.advanceTimersByTimeAsync(120);
    });
    expect(workspaceSearchEntries).toHaveBeenCalledTimes(1);
    expect(workspaceSearchEntries).toHaveBeenLastCalledWith({
      cwd: "/repo",
      query: "app",
      limit: 200,
    });
    expect(latest?.isPending).toBe(true);

    // Start a second query while "app" is still in flight.
    await renderQuery("button");
    await act(async () => {
      await vi.advanceTimersByTimeAsync(120);
    });
    expect(workspaceSearchEntries).toHaveBeenCalledTimes(2);

    // Resolve the newer "button" query first, then the stale "app" query.
    await act(async () => {
      resolvers.get("button")?.({
        ok: true,
        value: {
          workspaceSearchEntries: {
            entries: [{ path: "src/Button.tsx", kind: "file" }],
            truncated: true,
          },
        },
      });
    });
    expect(latest?.isPending).toBe(false);
    expect(latest?.entries).toEqual([{ path: "src/Button.tsx", kind: "file" }]);
    expect(latest?.truncated).toBe(true);
    expect(latest?.searchedQuery).toBe("button");

    await act(async () => {
      resolvers.get("app")?.({
        ok: true,
        value: {
          workspaceSearchEntries: {
            entries: [{ path: "src/App.tsx", kind: "file" }],
            truncated: false,
          },
        },
      });
    });
    // Stale "app" result must NOT overwrite "button".
    expect(latest?.entries).toEqual([{ path: "src/Button.tsx", kind: "file" }]);
    expect(latest?.searchedQuery).toBe("button");

    // Start a third query and clear it before it resolves.
    await renderQuery("ghost");
    await act(async () => {
      await vi.advanceTimersByTimeAsync(120);
    });
    await renderQuery("");
    expect(latest?.isPending).toBe(false);
    expect(latest?.entries).toEqual([]);
    expect(latest?.error).toBeNull();
    await act(async () => {
      resolvers.get("ghost")?.({
        ok: true,
        value: {
          workspaceSearchEntries: {
            entries: [{ path: "src/Ghost.tsx", kind: "file" }],
            truncated: false,
          },
        },
      });
    });
    expect(latest?.entries).toEqual([]);
  });

  it("reports host errors, retries immediately on refresh(), and rejects unknown environments", async () => {
    let shouldFail = true;
    const { client, workspaceSearchEntries } = makeFakeSearchClient(async () =>
      shouldFail
        ? { ok: false, error: { message: "Index busy" } }
        : {
            ok: true,
            value: {
              workspaceSearchEntries: {
                entries: [{ path: "src/index.ts", kind: "file" }],
                truncated: false,
              },
            },
          },
    );

    let latest: PathSearchOutput | null = null as PathSearchOutput | null;
    function Harness({ envId, query }: { envId: EnvironmentId; query: string }) {
      latest = useProjectPathSearch({ environmentId: envId, cwd: "/repo", query }, 200);
      return null;
    }

    // Unknown environment returns access error without firing RPC.
    await act(async () => {
      root.render(
        createElement(HostProvider, {
          value: { client, now: () => new Date(), desktop: false, build: null },
          children: createElement(Harness, { envId: EnvironmentId.make("other-env"), query: "index" }),
        }),
      );
    });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(200);
    });
    expect(workspaceSearchEntries).not.toHaveBeenCalled();
    expect(latest?.error).toBe("This environment is not connected.");
    expect(latest?.isPending).toBe(false);

    // Live environment surfaces error, then refresh() retries immediately without waiting for debounce.
    await act(async () => {
      root.render(
        createElement(HostProvider, {
          value: { client, now: () => new Date(), desktop: false, build: null },
          children: createElement(Harness, { envId: GOAT2_ENVIRONMENT_ID, query: "index" }),
        }),
      );
    });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(120);
    });
    expect(latest?.error).toBe("Index busy");
    expect(latest?.entries).toEqual([]);
    expect(latest?.isPending).toBe(false);

    shouldFail = false;
    await act(async () => {
      latest?.refresh();
    });
    expect(workspaceSearchEntries).toHaveBeenCalledTimes(2);
    expect(latest?.error).toBeNull();
    expect(latest?.entries).toEqual([{ path: "src/index.ts", kind: "file" }]);
    expect(latest?.isPending).toBe(false);
  });

  it("clamps queries over 256 characters cleanly without splitting surrogate pairs and works via filesClient fallback", async () => {
    const { client, workspaceSearchEntries } = makeFakeSearchClient(async () => ({
      ok: true,
      value: {
        workspaceSearchEntries: { entries: [], truncated: false },
      },
    }));
    setGoat2FilesClient(client);

    // 255 'a' + 2-code-unit emoji = 257 UTF-16 code units; slice(0, 256) ends on high surrogate.
    const longQuery = `${"a".repeat(255)}🚀`;

    let latest: PathSearchOutput | null = null as PathSearchOutput | null;
    function Harness() {
      latest = useProjectPathSearch({ environmentId: GOAT2_ENVIRONMENT_ID, cwd: "/repo", query: longQuery }, 100);
      return null;
    }

    await act(async () => {
      root.render(createElement(Harness));
    });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(120);
    });
    expect(workspaceSearchEntries).toHaveBeenCalledWith({
      cwd: "/repo",
      query: "a".repeat(255),
      limit: 100,
    });
    expect(latest?.isPending).toBe(false);
  });
});
