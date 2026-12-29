// @vitest-environment jsdom
import { act, type ReactElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { EnvironmentId, ProjectId, type ProjectEntry } from "@goat2/contracts";
import type { ProjectSearchEntriesInput } from "@goat2/contracts-rs";
import type { ThreadSearchScope } from "~/threads/threadSearch.ts";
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
  PaletteThreadSearchMatch,
} from "../palette/search.ts";
import {
  useProjectPathSearch,
  useThreadSearch,
  type ProjectPathSearchTarget,
} from "./queries.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const ENVS = [GOAT2_ENVIRONMENT_ID] as const;

function renderSearch(root: Root, client: HostClient | null, probe: ReactElement) {
  return act(async () => {
    root.render(client ? (
      <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>
        {probe}
      </HostProvider>
    ) : probe);
  });
}

function advance(ms: number) {
  return act(async () => {
    await vi.advanceTimersByTimeAsync(ms);
  });
}

describe("useThreadSearch seam (queries.ts)", () => {
  let container: HTMLDivElement;
  let root: Root;
  let latest: ReturnType<typeof useThreadSearch> | null;

  beforeEach(() => {
    latest = null;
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

  type Scope = ThreadSearchScope | (() => ThreadSearchScope);

  function ThreadSearch({ query, options }: { query: string; options: Scope | undefined }) {
    latest = useThreadSearch(ENVS, query, typeof options === "function" ? options() : options);
    return null;
  }

  async function renderQuery(client: HostClient | null, query: string, options?: Scope) {
    await renderSearch(root, client, <ThreadSearch query={query} options={options} />);
    await advance(250);
  }

  function offlineClient() {
    return new HostClient(new OfflineTransport(), { outbox: memoryStorage(), cache: null, demo: null });
  }

  function installSearcher(connected: boolean, searcher: HostThreadSearcher) {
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
  }

  function hit(threadId: string, title: string, snippet: string, fields: Partial<PaletteThreadSearchMatch>) {
    return {
      threadId,
      title,
      snippet,
      updatedAt: "2026-11-30T12:00:00.000Z",
      source: "assistant_message",
      ...fields,
    } satisfies PaletteThreadSearchMatch;
  }

  it("works directly via HostClient even when V1CommandPalette is unmounted (palettePort is null)", async () => {
    const requests: PaletteThreadSearchRequest[] = [];
    const client = await makeConnectedClient(async (request) => {
      requests.push(request);
      return {
        matches: [hit("t-host-1", "Alpha thread", "Matched via direct host client", {
          projectId: "proj-alpha",
          source: "user_message",
          messageId: "m-1",
        })],
      };
    });

    await renderQuery(client, "direct");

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
          ...[1, 2, 3].map((n) =>
            hit(`t-p${n}`, `Project ${n}`, `Billing match in proj-${n}`, { projectId: `proj-${n}` }),
          ),
          hit("t-ungrouped", "Ungrouped", "Billing match without projectId", {
            updatedAt: "2026-11-30T12:01:00.000Z",
          }),
        ],
      };
    });

    // 1. Single project scope forwards wire projectIds: ["proj-1"], drops ungrouped & other projects.
    await renderQuery(client, "billing", { projectIds: [ProjectId.make("proj-1")] });

    expect(requests).toHaveLength(1);
    expect(requests[0]?.projectIds).toEqual(["proj-1"]);
    expect(requests[0]?.projectId).toBeUndefined();
    expect(latest?.matches.map((m) => m.threadId)).toEqual(["t-p1"]);

    // 2. Multi-project scope forwards all projectIds on the wire and keeps only scoped matches.
    await renderQuery(client, "billing", {
      projectIds: [ProjectId.make("proj-2"), ProjectId.make("proj-1")],
    });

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

    await renderQuery(client, "sentinel", () => ({ projectIds: [ProjectId.make("proj-target")] }));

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
        hit("t-title-only", "Billing", "Billing", { projectId: "proj-1", source: "title" }),
        hit("t-msg", "Ops", "Billing webhook verified", { projectId: "proj-1" }),
      ],
    }));

    await renderQuery(client, "billing");

    expect(latest?.matches.map((m) => [m.threadId, m.source])).toEqual([["t-msg", "assistant"]]);
  });

  it("skips 2-char Latin queries while triggering remote search for 2-char Korean/CJK and 3-char Latin", async () => {
    const queries: string[] = [];
    const client = await makeConnectedClient(async (request) => {
      queries.push(request.query);
      return {
        matches: [hit("t-cjk", "CJK thread", `Hit for ${request.query}`, {
          projectId: "proj-1",
          source: "user_message",
        })],
      };
    });

    // 2-char Latin -> skipped (no host RPC spam)
    await renderQuery(client, "ab");
    expect(queries).toEqual([]);
    expect(latest?.matches).toEqual([]);
    expect(latest?.isPending).toBe(false);

    // 2-char Korean -> triggers remote search
    await renderQuery(client, "검색");
    expect(queries).toEqual(["검색"]);
    expect(latest?.matches).toHaveLength(1);
    expect(latest?.matches[0]?.snippet).toBe("Hit for 검색");

    // 3-char Latin -> triggers remote search
    await renderQuery(client, "abc");
    expect(queries).toEqual(["검색", "abc"]);
    expect(latest?.matches[0]?.snippet).toBe("Hit for abc");
  });

  it("still honors an explicit palettePort.searcher override in tests", async () => {
    const client = offlineClient();
    const overrideSearcher = vi.fn<HostThreadSearcher>(async () => ({
      matches: [hit("t-override", "Override", "Served by palettePort override", { projectId: "proj-1" })],
    }));

    installSearcher(true, overrideSearcher);
    await renderQuery(client, "override");

    expect(overrideSearcher).toHaveBeenCalledTimes(1);
    expect(latest?.matches[0]?.threadId).toBe("t-override");
  });

  it("treats explicit empty projectIds: [] as an empty scope and fires zero remote RPCs", async () => {
    const searcher = vi.fn<HostThreadSearcher>(async () => ({
      matches: [hit("t-should-not-search", "Unscoped", "Should never be returned", { projectId: "proj-1" })],
    }));
    const client = await makeConnectedClient(searcher);

    await renderQuery(client, "billing", () => ({ projectIds: [] }));

    expect(searcher).not.toHaveBeenCalled();
    expect(latest?.matches).toEqual([]);
    expect(latest?.query).toBe("");
    expect(latest?.isPending).toBe(false);
    expect(latest?.failed).toBe(false);
  });

  it("never treats offline results as settled on reconnect (connected: false -> true) and clears stale hits on searcher swap", async () => {
    const client = offlineClient();
    const searcher = (label: "A" | "B") => vi.fn<HostThreadSearcher>(async (req) => ({
      matches: [hit(`t-from-${label.toLowerCase()}`, `From ${label}`, `${label} hit for ${req.query}`, {
        projectId: "proj-1",
      })],
    }));
    const searcherA = searcher("A");
    const searcherB = searcher("B");

    // 1. Start offline -> no RPC, not pending, empty matches.
    installSearcher(false, searcherA);
    await renderQuery(client, "billing");
    expect(searcherA).not.toHaveBeenCalled();
    expect(latest?.matches).toEqual([]);
    expect(latest?.isPending).toBe(false);
    expect(latest?.allHostsFailed).toBe(true);
    expect(latest?.failed).toBe(true);

    // 2. Reconnect (false -> true): render-1 must immediately enter pending (NOT settled empty!).
    await act(async () => {
      installSearcher(true, searcherA);
    });
    expect(latest?.isPending).toBe(true);
    expect(latest?.allHostsFailed).toBe(false);
    expect(latest?.matches).toEqual([]);

    await advance(250);
    expect(searcherA).toHaveBeenCalledTimes(1);
    expect(latest?.isPending).toBe(false);
    expect(latest?.matches.map((m) => m.threadId)).toEqual(["t-from-a"]);

    // 3. Swap searcher (A -> B): render-1 immediately drops stale matches from A and enters pending.
    await act(async () => {
      installSearcher(true, searcherB);
    });
    expect(latest?.isPending).toBe(true);
    expect(latest?.matches).toEqual([]);

    await advance(250);
    expect(searcherB).toHaveBeenCalledTimes(1);
    expect(latest?.isPending).toBe(false);
    expect(latest?.matches.map((m) => m.threadId)).toEqual(["t-from-b"]);
  });

  it("requests user non-side-chat hits, filters bot/worker/sideChat defensively, and preserves peer host as environmentId", async () => {
    const searcher = vi.fn<HostThreadSearcher>(async () => ({
      matches: [
        hit("t-remote", "Remote hit", "Peer answer matched billing query", {
          host: "m2",
          hostName: "Mac Studio",
          kind: "user",
        }),
        hit("t-bot", "Bot hit", "Bot billing reply", { kind: "bot" }),
        hit("t-worker", "Worker hit", "Worker billing reply", { kind: "worker" }),
        hit("t-side", "Side hit", "Side chat billing reply", { kind: "user", sideChat: true }),
      ],
    }));

    installSearcher(true, searcher);
    await renderQuery(null, "billing");
    await advance(250);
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

function fileResult(path: string, truncated = false) {
  const entries: ProjectEntry[] = [{ path, kind: "file" }];
  return { ok: true, value: { workspaceSearchEntries: { entries, truncated } } } as const;
}

describe("useProjectPathSearch seam (queries.ts)", () => {
  let container: HTMLDivElement;
  let root: Root;
  let latest: ReturnType<typeof useProjectPathSearch> | null;

  beforeEach(() => {
    latest = null;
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

  type PathQuery = {
    target: ProjectPathSearchTarget | string;
    limit: number;
    allowEmptyQuery?: boolean | undefined;
  };

  function PathSearch({ target, limit, allowEmptyQuery }: PathQuery) {
    latest = useProjectPathSearch(
      typeof target === "string" ? { environmentId: GOAT2_ENVIRONMENT_ID, cwd: "/repo", query: target } : target,
      limit,
      allowEmptyQuery === undefined ? undefined : { allowEmptyQuery },
    );
    return null;
  }

  function renderPath(client: HostClient | null, target: PathQuery["target"], limit = 200, allowEmptyQuery?: boolean) {
    return renderSearch(root, client, <PathSearch target={target} limit={limit} allowEmptyQuery={allowEmptyQuery} />);
  }

  it("skips RPC on empty/whitespace queries by default and supports allowEmptyQuery with kind/imageOnly", async () => {
    const { client, workspaceSearchEntries } = makeFakeSearchClient(async (input) =>
      fileResult(`match/${input.query || "recent"}.png`),
    );

    await renderPath(client, { environmentId: GOAT2_ENVIRONMENT_ID, cwd: "/repo", query: "   " });
    await advance(200);
    expect(workspaceSearchEntries).not.toHaveBeenCalled();
    expect(latest?.entries).toEqual([]);
    expect(latest?.error).toBeNull();
    expect(latest?.isPending).toBe(false);
    expect(latest?.truncated).toBe(false);

    await renderPath(
      client,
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
    await advance(150);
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
    const resolvers = new Map<string, (value: ReturnType<typeof fileResult>) => void>();
    const { client, workspaceSearchEntries } = makeFakeSearchClient(
      (input) =>
        new Promise((resolve) => {
          resolvers.set(input.query, resolve);
        }),
    );

    const renderQuery = (query: string) => renderPath(client, query);
    const resolveQuery = (query: string, path: string, truncated = false) =>
      act(async () => {
        resolvers.get(query)?.(fileResult(path, truncated));
      });

    // Rapid typing within 120ms only sends the final query.
    await renderQuery("a");
    expect(latest?.isPending).toBe(true);
    await advance(50);
    await renderQuery("ap");
    await advance(50);
    await renderQuery("app");
    expect(workspaceSearchEntries).not.toHaveBeenCalled();

    await advance(120);
    expect(workspaceSearchEntries).toHaveBeenCalledTimes(1);
    expect(workspaceSearchEntries).toHaveBeenLastCalledWith({
      cwd: "/repo",
      query: "app",
      limit: 200,
    });
    expect(latest?.isPending).toBe(true);

    // Start a second query while "app" is still in flight.
    await renderQuery("button");
    await advance(120);
    expect(workspaceSearchEntries).toHaveBeenCalledTimes(2);

    // Resolve the newer "button" query first, then the stale "app" query.
    await resolveQuery("button", "src/Button.tsx", true);
    expect(latest?.isPending).toBe(false);
    expect(latest?.entries).toEqual([{ path: "src/Button.tsx", kind: "file" }]);
    expect(latest?.truncated).toBe(true);
    expect(latest?.searchedQuery).toBe("button");

    await resolveQuery("app", "src/App.tsx");
    // Stale "app" result must NOT overwrite "button".
    expect(latest?.entries).toEqual([{ path: "src/Button.tsx", kind: "file" }]);
    expect(latest?.searchedQuery).toBe("button");

    // Start a third query and clear it before it resolves.
    await renderQuery("ghost");
    await advance(120);
    await renderQuery("");
    expect(latest?.isPending).toBe(false);
    expect(latest?.entries).toEqual([]);
    expect(latest?.error).toBeNull();
    await resolveQuery("ghost", "src/Ghost.tsx");
    expect(latest?.entries).toEqual([]);
  });

  it("reports host errors, retries immediately on refresh(), and rejects unknown environments", async () => {
    let shouldFail = true;
    const { client, workspaceSearchEntries } = makeFakeSearchClient(async () =>
      shouldFail
        ? { ok: false, error: { message: "Index busy" } }
        : fileResult("src/index.ts"),
    );

    // Unknown environment returns access error without firing RPC.
    await renderPath(client, { environmentId: EnvironmentId.make("other-env"), cwd: "/repo", query: "index" });
    await advance(200);
    expect(workspaceSearchEntries).not.toHaveBeenCalled();
    expect(latest?.error).toBe("This environment is not connected.");
    expect(latest?.isPending).toBe(false);

    // Live environment surfaces error, then refresh() retries immediately without waiting for debounce.
    await renderPath(client, "index");
    await advance(120);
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

    await renderPath(null, longQuery, 100);
    await advance(120);
    expect(workspaceSearchEntries).toHaveBeenCalledWith({
      cwd: "/repo",
      query: "a".repeat(255),
      limit: 100,
    });
    expect(latest?.isPending).toBe(false);
  });
});
