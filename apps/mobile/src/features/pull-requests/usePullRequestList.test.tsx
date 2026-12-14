import { RegistryContext } from "@effect/atom-react";
import {
  EnvironmentId,
  type PullRequestListInput,
  type PullRequestListResult,
} from "@goat2/contracts";
import { AtomRegistry } from "effect/reactivity";
import { act, useLayoutEffect } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vite-plus/test";

const mocks = vi.hoisted(() => ({ failPage: false, cacheReads: 0 }));

vi.mock("../../connection/catalog", async () => {
  const { Atom } = await import("effect/reactivity");
  return {
    environmentCatalog: {
      sessionGenerationAtom: Atom.family((_environmentId: string) => Atom.make(0)),
    },
  };
});

vi.mock("../../state/pull-requests", async () => {
  const { AsyncResult, Atom } = await import("effect/reactivity");
  const Effect = await import("effect/Effect");
  const { ConnectionTransientError, ConnectionBlockedError } =
    await import("@goat2/client-runtime/connection");
  const page = (nextCursors: PullRequestListResult["nextCursors"]): PullRequestListResult => ({
    entries: [],
    nextCursors,
    truncated: false,
    viewers: {},
    providers: [],
    errors: [],
  });
  const list = Atom.family((key: string) => {
    const target: { environmentId: string; input: PullRequestListInput } = JSON.parse(key);
    const response = page(target.input.cursors ? {} : { "github.com org/repo": "next" });
    return Atom.make(
      Effect.suspend(() => {
        if (
          target.environmentId === "endpoint" ||
          target.environmentId === "host" ||
          target.environmentId === "transport" ||
          target.environmentId === "relay"
        )
          return Effect.fail(
            new ConnectionTransientError({
              reason: (
                {
                  endpoint: "endpoint-unavailable",
                  host: "host-unreachable",
                  transport: "transport",
                  relay: "relay-unavailable",
                } as const
              )[target.environmentId],
              detail: "offline",
            }),
          );
        if (target.environmentId === "auth" || target.environmentId === "permission")
          return Effect.fail(
            new ConnectionBlockedError({
              reason: target.environmentId === "auth" ? "authentication" : "permission",
              detail: "offline",
            }),
          );
        if (target.environmentId.startsWith("unreachable"))
          return Effect.fail(
            new ConnectionTransientError({ reason: "network", detail: "offline" }),
          );
        if (target.environmentId === "other-error") return Effect.fail(new Error("offline"));
        if (target.environmentId === "offline")
          return Effect.fail(new Error("Environment is not connected."));
        if (target.input.cursors && mocks.failPage) return Effect.fail(new Error("Page failed."));
        return Effect.succeed(response);
      }),
    );
  });
  const { pullRequestListHead } = await import("./pullRequestList");
  const pages = Atom.family((_key: string) =>
    Atom.make<ReturnType<typeof pullRequestListHead> | null>(null),
  );
  return {
    cachedPullRequestList: Atom.family((_key: string) => Atom.make(() => {
      mocks.cacheReads++;
      return AsyncResult.success(page({}));
    })),
    pullRequestListPagesKey: (target: unknown) => JSON.stringify(target),
    pullRequestListPagesFamily: pages,
    pullRequestListStatsFamily: Atom.family((_key: string) => Atom.make(new Map())),
    composerPullRequests: {
      list: (target: unknown) => list(JSON.stringify(target)),
      listStats: Atom.family(() => Atom.make(AsyncResult.success({ stats: [] }))),
      invalidate: {
        run: async () => AsyncResult.success({}),
      },
    },
  };
});

import { usePullRequestList } from "./usePullRequestList";

function setup(ids: readonly string[], labels = new Map<EnvironmentId, string>(), cacheOnly = false) {
  mocks.failPage = false;
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  const registry = AtomRegistry.make();
  const targets = ids.map((id) => ({
    ...(cacheOnly ? { cacheOnly } : {}),
    environmentId: EnvironmentId.make(id),
    input: { state: "open" as const },
  }));
  let latest: ReturnType<typeof usePullRequestList>;
  function Probe() {
    const result = usePullRequestList(targets, labels);
    useLayoutEffect(() => {
      latest = result;
    });
    return null;
  }
  const root = createRoot(document.createElement("div"));
  act(() => {
    root.render(
      <RegistryContext.Provider value={registry}>
        <Probe />
      </RegistryContext.Provider>,
    );
  });
  return {
    get latest() {
      return latest;
    },
    [Symbol.dispose]() {
      act(() => root.unmount());
      registry.dispose();
    },
  };
}

it("retires the mounted cache-only reader when its pairing is cleared", async () => {
  const { installDisplayStore, clearDisplayData } = await import("../../persistence/pairedDisplayCache");
  const { createMemoryKvBackend } = await import("../../persistence/hot-shell-store");
  const stop = installDisplayStore({ kv: createMemoryKvBackend(), now: Date.now, scopes: async () => [],
    seal: async (s) => s, open: async (s) => s });
  try {
    using probe = setup(["machine"], undefined, true);
    expect(probe.latest.entries).toEqual([]);
    expect(mocks.cacheReads).toBe(1);
    await act(async () => clearDisplayData("machine"));
    expect(mocks.cacheReads).toBe(2);
  } finally {
    stop();
  }
});

it("summarizes unreachable environments in empty PR list details while retaining other errors (#2464)", async () => {
  using probe = setup(
    ["unreachable-one", "unreachable-two", "other-error"],
    new Map([
      [EnvironmentId.make("unreachable-one"), "Laptop"],
      [EnvironmentId.make("unreachable-two"), "Desktop"],
    ]),
  );
  await act(async () => probe.latest.onRefresh());
  expect(probe.latest.entries).toEqual([]);
  expect(probe.latest.error).toBe("Couldn't reach environments: Laptop, Desktop\noffline");
});

it("marks unreachable environments by failure type for the PR list summary (#2464)", async () => {
  using probe = setup(["unreachable-one", "unreachable-two", "other-error"]);
  await act(async () => probe.latest.onRefresh());
  expect(
    probe.latest.data.errors.map(({ environmentId, ...error }) => ({ environmentId, ...error })),
  ).toEqual([
    { environmentId: "unreachable-one", projectTitle: "", message: "offline", unreachable: true },
    { environmentId: "unreachable-two", projectTitle: "", message: "offline", unreachable: true },
    { environmentId: "other-error", projectTitle: "", message: "offline" },
  ]);
});

it("groups unreachable connection failures while retaining authentication and permission errors (#2464)", async () => {
  using probe = setup(["endpoint", "host", "transport", "relay", "auth", "permission"]);
  await act(async () => probe.latest.onRefresh());
  expect(probe.latest.data.errors).toEqual([
    ...["endpoint", "host", "transport", "relay"].map((environmentId) => ({
      environmentId,
      projectTitle: "",
      message: "offline",
      unreachable: true,
    })),
    ...["auth", "permission"].map((environmentId) => ({
      environmentId,
      projectTitle: "",
      message: "offline",
    })),
  ]);
});

it("keeps a refresh failure in the source errors and allows healthy pagination", async () => {
  using probe = setup(["healthy", "offline"]);
  await act(async () => probe.latest.onRefresh());
  expect(probe.latest.data.errors.map((error) => error.message)).toEqual([
    "Environment is not connected.",
  ]);
  expect(probe.latest.refreshing).toBe(false);
  expect(probe.latest.loadMoreError).toBeNull();

  await act(async () => probe.latest.loadMore());
  expect(probe.latest.continued).toBe(true);
  expect(probe.latest.hasMore).toBe(false);
  expect(probe.latest.loadMoreError).toBeNull();
});

it("keeps load-more failures retryable", async () => {
  using probe = setup(["healthy"]);
  await act(async () => probe.latest.onRefresh());
  mocks.failPage = true;
  await act(async () => probe.latest.loadMore());
  expect(probe.latest.loadMoreError).toBe("Page failed.");
  expect(probe.latest.hasMore).toBe(true);
  expect(probe.latest.continued).toBe(false);

  mocks.failPage = false;
  await act(async () => probe.latest.loadMore(true));
  expect(probe.latest.loadMoreError).toBeNull();
  expect(probe.latest.hasMore).toBe(false);
  expect(probe.latest.continued).toBe(true);
});
