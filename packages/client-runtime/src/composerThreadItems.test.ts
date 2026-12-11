import { EnvironmentId, ThreadId, type HubNode } from "@goat2/contracts";
import { expect, it } from "vite-plus/test";

import {
  matchComposerThreadItems,
  composerThreadHosts,
  composerThreadSearchEnvironments,
  type ComposerThreadCandidate,
} from "./composerThreadItems.ts";

const environmentId = EnvironmentId.make("env-composer");

it("admits only mounted online linked routes with unambiguous identity", () => {
  const remote = EnvironmentId.make("remote");
  const other = EnvironmentId.make("other");
  const node = (
    id: EnvironmentId | null,
    name: string,
    status: "online" | "offline" = "online",
  ): HubNode =>
    ({
      nodeId: `linked:${name}`,
      environmentId: id,
      label: name,
      kind: "linked",
      status,
      lastSeenAt: null,
      addedBy: null,
      routes: [
        {
          routeId: `linked:${name}`,
          source: "linked-host",
          status,
          checkedAt: null,
          lastSeenAt: null,
          lastError: null,
          target: {
            kind: "linked",
            name,
            baseUrl: "https://example.test",
            access: "read-only",
            expiresAt: "2027-01-01T00:00:00.000Z",
          },
        },
      ],
    }) as HubNode;
  const ssh = new Map([
    [other, "collision"],
    [remote, "same"],
  ]);
  const nodes = [
    node(remote, "build"),
    node(null, "unknown"),
    node(other, "offline", "offline"),
    node(remote, "collision"),
    node(remote, "same"),
  ];
  expect([
    ...composerThreadHosts({ nodes, mounted: new Set([remote, other]), sshHosts: ssh }),
  ]).toEqual([[remote, "same"]]);
  const routes = composerThreadHosts({ nodes, mounted: new Set([remote, other]), sshHosts: ssh });
  expect(composerThreadSearchEnvironments(environmentId, routes)).toEqual([environmentId, remote]);
  expect(composerThreadSearchEnvironments(remote, routes)).toEqual([remote]);
  expect(composerThreadSearchEnvironments(null, routes)).toEqual([]);
  expect(routes.allows(remote, "same")).toBe(true);
  expect(routes.allows(remote, "build")).toBe(true);
  expect(routes.resolve("build")).toBe(remote);
  expect(routes.resolve("collision")).toBeUndefined();
  expect(routes.resolve("unknown")).toBeUndefined();
  const linked = node(remote, "build");
  const withSsh = {
    ...linked,
    routes: [
      ...linked.routes,
      {
        ...linked.routes[0],
        routeId: "ssh:secondary",
        target: { kind: "ssh", alias: "secondary" },
      },
    ],
  } as HubNode;
  const secondaryHosts = composerThreadHosts({
    nodes: [withSsh],
    mounted: new Set([remote]),
    sshHosts: new Map(),
  });
  expect([...secondaryHosts]).toEqual([[remote, "build"]]);
  expect(secondaryHosts.resolve("secondary")).toBe(remote);
  const ambiguous = composerThreadHosts({
    nodes: [withSsh, node(other, "secondary")],
    mounted: new Set([remote, other]),
    sshHosts: new Map(),
  });
  expect(ambiguous.resolve("secondary")).toBeUndefined();
  expect(routes.allows(remote, "collision")).toBe(false);
  expect(routes.allows(remote, "unknown")).toBe(false);
  expect(routes.allows(other, "offline")).toBe(false);
  expect([
    ...composerThreadHosts({
      nodes: [node(remote, "build")],
      mounted: new Set([remote]),
      sshHosts: new Map(),
    }),
  ]).toEqual([[remote, "build"]]);
  expect([
    ...composerThreadHosts({
      nodes: [node(remote, "build")],
      mounted: new Set(),
      sshHosts: new Map(),
    }),
  ]).toEqual([]);
  expect(
    composerThreadHosts({
      nodes: [node(remote, "build")],
      mounted: new Set(),
      sshHosts: new Map(),
    }).allows(remote, "build"),
  ).toBe(false);
});

it("keeps remote title search off a mounted desktop environment with only a saved SSH alias", () => {
  const remote = EnvironmentId.make("saved-desktop-ssh");
  const hosts = composerThreadHosts({
    nodes: [],
    mounted: new Set([environmentId, remote]),
    sshHosts: new Map([[remote, "saved-box"]]),
  });
  expect(hosts.get(remote)).toBe("saved-box");
  expect(composerThreadSearchEnvironments(environmentId, hosts)).toEqual([environmentId]);
});

function shell(
  id: string,
  title: string,
  overrides: Partial<ComposerThreadCandidate> = {},
): ComposerThreadCandidate {
  return {
    environmentId,
    id: ThreadId.make(id),
    title,
    branch: null,
    createdAt: "2026-10-01T00:00:00.000Z",
    updatedAt: "2026-10-01T00:00:00.000Z",
    latestUserMessageAt: null,
    opens: null,
    archivedAt: null,
    lineage: { rootThreadId: ThreadId.make(id), parentThreadId: null, relationshipToParent: null },
    ...overrides,
  };
}

it("ranks thread mentions like the palette and leaves out subagent threads", () => {
  const items = matchComposerThreadItems({
    shells: [
      shell("newer-mid-word", "Remodel the settings page", {
        updatedAt: "2026-10-20T00:00:00.000Z",
      }),
      shell("word", "Fix model picker"),
      shell("subagent", "Model review", {
        lineage: {
          rootThreadId: ThreadId.make("word"),
          parentThreadId: ThreadId.make("word"),
          relationshipToParent: "subagent",
        },
      }),
      shell("other-environment", "Model docs", { environmentId: EnvironmentId.make("env-other") }),
    ],
    environmentId,
    excludeThreadId: null,
    query: "model",
    now: Date.parse("2026-10-23T00:00:00.000Z"),
  });
  expect(items.map((item) => item.thread.threadId)).toEqual(["word", "newer-mid-word"]);
});

it("offers SSH-reachable foreign threads with their routing host", () => {
  const local = environmentId;
  const remote = EnvironmentId.make("remote");
  const candidate = (id: string, env = local, minute = 1) =>
    shell(id, `Fix ${id}`, {
      environmentId: env,
      updatedAt: `2026-10-25T00:0${minute}:00.000Z`,
    });
  const shells = [
    candidate("current"),
    candidate("current", remote, 2),
    candidate("local"),
    candidate("url", EnvironmentId.make("url")),
  ];
  const input = {
    shells,
    environmentId: local,
    excludeThreadId: ThreadId.make("current"),
    query: "  FIX ",
    now: Date.parse("2026-10-26T00:00:00.000Z"),
  };
  // #1406: identical IDs on different servers still name different threads.
  expect(
    matchComposerThreadItems({
      ...input,
      sshHostsByEnvironment: new Map([[remote, "build-box"]]),
    }).map((item) => [item.thread.environmentId, item.thread.threadId, item.description]),
  ).toEqual([
    [remote, "current", "Thread · build-box"],
    [local, "local", "Thread"],
  ]);
  expect(matchComposerThreadItems(input).map((item) => item.thread.threadId)).toEqual(["local"]);
});

it("leaves out archived threads and matches nothing for a blank or absent query", () => {
  const input = {
    shells: [
      shell("open", "Fix login"),
      shell("archived", "Fix logout", { archivedAt: "2026-10-02T00:00:00.000Z" }),
    ],
    environmentId,
    excludeThreadId: null,
    query: "fix",
    now: Date.parse("2026-10-23T00:00:00.000Z"),
  };
  expect(matchComposerThreadItems(input).map((item) => item.thread.threadId)).toEqual(["open"]);
  expect(matchComposerThreadItems({ ...input, query: "  " })).toEqual([]);
  expect(matchComposerThreadItems({ ...input, query: "absent" })).toEqual([]);
});
