// @vitest-environment jsdom
import { beforeEach, describe, expect, it } from "vitest";
import type { EnvironmentThreadShell } from "@goat2/client-runtime/state/models";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";
import type { SidebarProjectSnapshot } from "../sidebarProjectGrouping.ts";
import type { Goat2SidebarCard } from "./cardShell.ts";
import type { ProjectFolderBucket } from "./projectFolderBuckets.ts";
import {
  buildGroupingOverridePatch,
  readGroupTarget,
  recordGroupTarget,
  resolveGroupNewThreadTarget,
} from "./groupTargetMemory.ts";
import {
  __resetNewThreadDraftForTests,
  matchCarriedProject,
  readNewThreadDraft,
  setGoat2HostProjects,
  setRemoteNewThreadOptions,
  targetNewThread,
  targetNewThreadMachine,
  targetNewThreadRemoteGroup,
} from "../newThreadDraft.ts";
import { EnvironmentId, ProjectId } from "@goat2/contracts";
import type { Project as WireProject, ServerProviderEntry } from "@goat2/contracts-rs";

function makeSnapshot(
  members: Array<{ id: string; workspaceRoot: string; rootPath?: string; canonicalKey?: string }>,
): SidebarProjectSnapshot {
  const first = members[0]!;
  return {
    id: first.id,
    environmentId: GOAT2_ENVIRONMENT_ID,
    projectKey: first.canonicalKey ?? `local:${first.workspaceRoot}`,
    displayName: "goat",
    workspaceRoot: first.workspaceRoot,
    groupedProjectCount: members.length,
    repositoryIdentity: first.canonicalKey
      ? {
          canonicalKey: first.canonicalKey,
          rootPath: first.rootPath ?? first.workspaceRoot,
          locator: { source: "git-remote", remoteName: "origin", remoteUrl: `https://${first.canonicalKey}.git` },
        }
      : null,
    memberProjectRefs: members.map((m) => ({ environmentId: GOAT2_ENVIRONMENT_ID, projectId: m.id })),
    memberProjects: members.map((m) => ({
      id: m.id,
      environmentId: GOAT2_ENVIRONMENT_ID,
      workspaceRoot: m.workspaceRoot,
      repositoryIdentity: m.canonicalKey
        ? {
            canonicalKey: m.canonicalKey,
            rootPath: m.rootPath ?? m.workspaceRoot,
            locator: { source: "git-remote", remoteName: "origin", remoteUrl: `https://${m.canonicalKey}.git` },
          }
        : null,
    })),
  } as unknown as SidebarProjectSnapshot;
}

describe("groupTargetMemory and smart + target resolution", () => {
  beforeEach(() => {
    window.localStorage.clear();
  });

  it("prefers local main checkout over auxiliary review/bare checkouts, then honors remembered target", () => {
    const group = makeSnapshot([
      { id: "proj-review", workspaceRoot: "/Users/dev/goat2_review", canonicalKey: "github.com/goat-si/goat" },
      { id: "proj-bare", workspaceRoot: "/Users/dev/.goat2/repos/goat--daba010135ed.git", canonicalKey: "github.com/goat-si/goat" },
      { id: "proj-main", workspaceRoot: "/Users/dev/goat", canonicalKey: "github.com/goat-si/goat" },
    ]);
    const bucket: ProjectFolderBucket = {
      key: "github.com/goat-si/goat",
      displayName: "goat",
      groupedProjectCount: 3,
      primaryProjectRef: group.memberProjectRefs[0]!,
      primaryProjectId: "proj-review",
      workspaceRoot: "/Users/dev/goat2_review",
      threads: [],
    };
    const initial = resolveGroupNewThreadTarget(bucket, group, new Map(), (t) => t.id);
    expect(initial).toMatchObject({ kind: "local", projectId: "proj-main", workspaceRoot: "/Users/dev/goat" });

    // Once user explicitly picks another checkout in the group, memory wins on subsequent `+` clicks.
    recordGroupTarget(bucket.key, {
      machineNodeId: null,
      machineName: null,
      projectId: "proj-review",
      workspaceRoot: "/Users/dev/goat2_review",
    });
    expect(readGroupTarget(bucket.key)?.projectId).toBe("proj-review");
    const remembered = resolveGroupNewThreadTarget(bucket, group, new Map(), (t) => t.id);
    expect(remembered).toMatchObject({ kind: "local", projectId: "proj-review" });
  });

  it("falls back to most recent active remote machine for remote-only buckets and honors remembered remote", () => {
    const tOld = { id: "t-old", updatedAt: "2026-12-20T10:00:00Z" } as unknown as EnvironmentThreadShell;
    const tNew = { id: "t-new", updatedAt: "2026-12-21T10:00:00Z" } as unknown as EnvironmentThreadShell;
    const cards = new Map<string, Goat2SidebarCard>([
      ["t-old", { id: "t-old", machine: { nodeId: "node-a", name: "mac-studio" }, updatedAt: "2026-12-20T10:00:00Z" } as unknown as Goat2SidebarCard],
      ["t-new", { id: "t-new", machine: { nodeId: "node-b", name: "lidge" }, updatedAt: "2026-12-21T10:00:00Z" } as unknown as Goat2SidebarCard],
    ]);
    const bucket: ProjectFolderBucket = {
      key: "folder:repo:github.com/goat-si/goat",
      displayName: "goat",
      groupedProjectCount: 1,
      primaryProjectRef: null,
      primaryProjectId: null,
      workspaceRoot: null,
      threads: [tOld, tNew],
    };

    expect(resolveGroupNewThreadTarget(bucket, undefined, cards, (t) => t.id)).toEqual({
      kind: "remote",
      machine: { nodeId: "node-b", name: "lidge" },
      repositoryKey: "github.com/goat-si/goat",
      folder: "goat",
      preferredProjectId: null,
      preferredWorkspaceRoot: null,
      remembered: false,
    });

    recordGroupTarget(bucket.key, {
      machineNodeId: "node-a",
      machineName: "mac-studio",
      projectId: "studio-goat-2",
      workspaceRoot: "/srv/studio/goat-alt",
    });
    expect(resolveGroupNewThreadTarget(bucket, undefined, cards, (t) => t.id)).toEqual({
      kind: "remote",
      machine: { nodeId: "node-a", name: "mac-studio" },
      repositoryKey: "github.com/goat-si/goat",
      folder: "goat-alt",
      preferredProjectId: "studio-goat-2",
      preferredWorkspaceRoot: "/srv/studio/goat-alt",
      remembered: true,
    });

    // Stale/deleted remote machine no longer present in bucket falls back to active remote (or local main checkout).
    recordGroupTarget(bucket.key, {
      machineNodeId: "node-deleted",
      machineName: "Old Box",
      projectId: "old-proj",
      workspaceRoot: "/srv/old/goat",
    });
    expect(resolveGroupNewThreadTarget(bucket, undefined, cards, (t) => t.id)).toMatchObject({
      kind: "remote",
      machine: { nodeId: "node-b", name: "lidge" },
      remembered: false,
    });
    const localGroup = makeSnapshot([
      { id: "proj-main", workspaceRoot: "/Users/dev/goat", canonicalKey: "github.com/goat-si/goat" },
    ]);
    expect(resolveGroupNewThreadTarget(bucket, localGroup, cards, (t) => t.id)).toMatchObject({
      kind: "local",
      projectId: "proj-main",
      remembered: false,
    });
  });

  it("compares ISO timestamps with timezone offsets numerically instead of lexically", () => {
    // 2026-12-21T10:00:00+09:00 == 2026-12-21T01:00:00Z (OLDER than 02:00:00Z despite lexical '10' > '02')
    const tOffsetOlder = { id: "t-offset", updatedAt: "2026-12-21T10:00:00+09:00" } as unknown as EnvironmentThreadShell;
    const tUtcNewer = { id: "t-utc", updatedAt: "2026-12-21T02:00:00Z" } as unknown as EnvironmentThreadShell;
    const cards = new Map<string, Goat2SidebarCard>([
      ["t-offset", { id: "t-offset", machine: { nodeId: "node-kst", name: "kst-box" }, updatedAt: "2026-12-21T10:00:00+09:00" } as unknown as Goat2SidebarCard],
      ["t-utc", { id: "t-utc", machine: { nodeId: "node-utc", name: "utc-box" }, updatedAt: "2026-12-21T02:00:00Z" } as unknown as Goat2SidebarCard],
    ]);
    const bucket: ProjectFolderBucket = {
      key: "folder:repo:github.com/goat-si/goat",
      displayName: "goat",
      groupedProjectCount: 1,
      primaryProjectRef: null,
      primaryProjectId: null,
      workspaceRoot: null,
      threads: [tOffsetOlder, tUtcNewer],
    };
    const resolved = resolveGroupNewThreadTarget(bucket, undefined, cards, (t) => t.id);
    expect(resolved?.kind).toBe("remote");
    if (resolved?.kind === "remote") {
      expect(resolved.machine.nodeId).toBe("node-utc");
    }
  });

  it("carries clicked remote group repo/checkout (not unrelated previous draft) and remembers remote & local checkouts across switches", () => {
    __resetNewThreadDraftForTests();
    const mkWire = (id: string, workspaceRoot: string, canonicalKey: string): WireProject =>
      ({
        id,
        title: workspaceRoot.split("/").at(-1) ?? id,
        workspaceRoot,
        defaultModelSelection: null,
        scripts: [],
        createdAt: "2026-01-01T00:00:00Z",
        updatedAt: "2026-01-01T00:00:00Z",
        archivedAt: null,
        deletedAt: null,
        repositoryIdentity: {
          canonicalKey,
          locator: { source: "git-remote", remoteName: "origin", remoteUrl: `https://${canonicalKey}.git` },
        },
      }) as unknown as WireProject;
    const providers = [{ instanceId: "p1" }] as ServerProviderEntry[];

    // Previous draft is on an unrelated local project `other-repo`.
    setGoat2HostProjects([
      mkWire("local-other", "/Users/dev/other-repo", "github.com/org/other-repo"),
      mkWire("local-goat-main", "/Users/dev/goat", "github.com/goat-si/goat"),
      mkWire("local-goat-alt", "/Users/dev/goat-alt", "github.com/goat-si/goat"),
    ]);
    targetNewThread({ environmentId: GOAT2_ENVIRONMENT_ID, projectId: ProjectId.make("local-other") }, "github.com/org/other-repo");

    // Clicking `+` on remote-only `goat` bucket must target `goat`, NEVER `other-repo`.
    targetNewThreadRemoteGroup(
      { nodeId: "node-studio", name: "Studio" },
      {
        logicalProjectKey: "folder:repo:github.com/goat-si/goat",
        repositoryKey: "github.com/goat-si/goat",
        folder: "goat",
        preferredProjectId: null,
        preferredWorkspaceRoot: null,
      },
    );
    expect(readNewThreadDraft().machine?.nodeId).toBe("node-studio");
    expect(readNewThreadDraft().logicalProjectKey).toBe("folder:repo:github.com/goat-si/goat");

    setRemoteNewThreadOptions(
      { nodeId: "node-studio", name: "Studio" },
      [
        mkWire("remote-other", "/srv/other-repo", "github.com/org/other-repo"),
        mkWire("remote-goat-1", "/srv/goat", "github.com/goat-si/goat"),
        mkWire("remote-goat-2", "/srv/goat-alt", "github.com/goat-si/goat"),
      ],
      providers,
      ["remote-goat-1", "remote-goat-2"],
    );
    expect(readNewThreadDraft().projectId).toBe("remote-goat-1");
    expect(readNewThreadDraft().logicalProjectKey).toBe("folder:repo:github.com/goat-si/goat");
    expect(readGroupTarget("folder:repo:github.com/goat-si/goat")).toMatchObject({
      machineNodeId: "node-studio",
      projectId: "remote-goat-1",
      workspaceRoot: "/srv/goat",
    });

    // Manually choosing a second remote checkout of the SAME repo updates remembered remote (machine, checkout).
    targetNewThread({ environmentId: EnvironmentId.make("node-studio"), projectId: ProjectId.make("remote-goat-2") }, null, true);
    expect(readGroupTarget("folder:repo:github.com/goat-si/goat")).toMatchObject({
      machineNodeId: "node-studio",
      projectId: "remote-goat-2",
      workspaceRoot: "/srv/goat-alt",
    });

    // Re-targeting the group with that remembered checkout selects `remote-goat-2` immediately.
    targetNewThreadMachine(null);
    // Switching back to local records the matched local checkout (not null!).
    expect(readGroupTarget("folder:repo:github.com/goat-si/goat")).toMatchObject({
      machineNodeId: null,
      projectId: "local-goat-alt",
      workspaceRoot: "/Users/dev/goat-alt",
    });

    // Explicit remembered remote checkout wins over default main checkout on remote options arrival.
    targetNewThreadRemoteGroup(
      { nodeId: "node-studio", name: "Studio" },
      {
        logicalProjectKey: "folder:repo:github.com/goat-si/goat",
        repositoryKey: "github.com/goat-si/goat",
        folder: "goat-alt",
        preferredProjectId: "remote-goat-2",
        preferredWorkspaceRoot: "/srv/goat-alt",
      },
    );
    setRemoteNewThreadOptions(
      { nodeId: "node-studio", name: "Studio" },
      [
        mkWire("remote-goat-1", "/srv/goat", "github.com/goat-si/goat"),
        mkWire("remote-goat-2", "/srv/goat-alt", "github.com/goat-si/goat"),
      ],
      providers,
      ["remote-goat-1", "remote-goat-2"],
    );
    expect(readNewThreadDraft().projectId).toBe("remote-goat-2");
  });

  it("builds reversible separate/repository/reset grouping override patches cleanly", () => {
    const keys = ["goat2-local:/Users/dev/goat", "goat2-local:/Users/dev/goat2_review"];
    const separated = buildGroupingOverridePatch(keys, "repository", {}, "separate");
    expect(separated).toEqual({
      "goat2-local:/Users/dev/goat": "separate",
      "goat2-local:/Users/dev/goat2_review": "separate",
    });
    // Regrouping when global mode is already `repository` removes redundant overrides cleanly.
    expect(buildGroupingOverridePatch(keys, "repository", separated, "repository")).toEqual({});
    // Grouping when global mode is `separate` writes explicit `repository` overrides, then reset clears them.
    const grouped = buildGroupingOverridePatch(keys, "separate", {}, "repository");
    expect(grouped).toEqual({
      "goat2-local:/Users/dev/goat": "repository",
      "goat2-local:/Users/dev/goat2_review": "repository",
    });
    expect(buildGroupingOverridePatch(keys, "separate", grouped, "reset")).toEqual({});
  });

  it("picks the clean main checkout in matchCarriedProject when a machine has multiple clones of the same repo", () => {
    const mkWire = (id: string, workspaceRoot: string): WireProject =>
      ({
        id,
        title: workspaceRoot.split("/").at(-1) ?? id,
        workspaceRoot,
        archivedAt: null,
        deletedAt: null,
        repositoryIdentity: {
          canonicalKey: "github.com/goat-si/goat",
          locator: { source: "git-remote", remoteName: "origin", remoteUrl: "https://github.com/goat-si/goat.git" },
        },
      }) as unknown as WireProject;
    const picked = matchCarriedProject(
      {
        repositoryKey: "github.com/goat-si/goat",
        folder: "goat2_other",
        envMode: "local",
        startFromOrigin: false,
        explicit: false,
      },
      [
        mkWire("p-review", "/home/ubuntu/Developer/goat2_review"),
        mkWire("p-bare", "/home/ubuntu/.goat2/repos/goat--daba010135ed.git"),
        mkWire("p-main", "/home/ubuntu/Developer/goat"),
      ],
    );
    expect(picked?.id).toBe("p-main");
  });
});
