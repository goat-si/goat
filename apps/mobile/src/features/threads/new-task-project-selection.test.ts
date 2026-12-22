import { EnvironmentId, ProjectId } from "@goat2/contracts";
import { describe, expect, it } from "vite-plus/test";

import { scopeProject, type EnvironmentProject } from "@goat2/client-runtime/state/shell";
import { newTaskEnvironmentOptions } from "./new-task-environment-options";
import type { HomeProjectScope } from "../home/homeThreadList";
import { IncomingShareInbox } from "../sharing/incoming-share-inbox";
import type { IncomingShareDraft } from "../sharing/incoming-share-model";
import {
  getProjectScopeSelectionTarget,
  isSameRepository,
  newTaskDestination,
  newTaskFilteredProject,
  resolveDraftProjectSelection,
  resolveDraftShareTransfer,
  resolveEnvironmentProjectMatch,
  workspaceFolderName,
} from "./new-task-project-selection";

function makeProject(
  id: string,
  environmentId = "environment",
  options: {
    readonly title?: string;
    readonly workspaceRoot?: string;
    readonly repositoryKey?: string;
  } = {},
): EnvironmentProject {
  return {
    environmentId: EnvironmentId.make(environmentId),
    id: ProjectId.make(id),
    title: options.title ?? id,
    workspaceRoot: options.workspaceRoot ?? `/work/${id}`,
    repositoryIdentity: options.repositoryKey
      ? {
          canonicalKey: options.repositoryKey,
          locator: {
            source: "git-remote",
            remoteName: "origin",
            remoteUrl: `https://${options.repositoryKey}.git`,
          },
        }
      : null,
    defaultModelSelection: null,
    scripts: [],
    createdAt: "2026-07-01T00:00:00.000Z",
    updatedAt: "2026-07-01T00:00:00.000Z",
  };
}

function makeScope(projects: ReadonlyArray<EnvironmentProject>): HomeProjectScope {
  return {
    key: "github.com/sample-tools/goat",
    title: "Example App",
    representative: projects[0]!,
    projects,
    projectRefs: projects.map((project) => ({
      environmentId: project.environmentId,
      projectId: project.id,
    })),
    pinned: false,
    archived: false,
  };
}

describe("getProjectScopeSelectionTarget", () => {
  it("prefers a connected copy of a project that spans environments", () => {
    const mac = makeProject("exampleapp", "mac");
    const server = makeProject("exampleapp", "server");
    const target = (connected: ReadonlyArray<string>, preferred: string | null = null) =>
      getProjectScopeSelectionTarget(
        makeScope([mac, server]),
        preferred === null ? null : EnvironmentId.make(preferred),
        new Set(connected.map((id) => EnvironmentId.make(id))),
      );
    expect(target(["server"])).toBe(server);
    expect(target(["server"], "mac")).toBe(server);
    expect(target(["mac", "server"], "server")).toBe(server);
    expect(target(["mac", "server"])).toBe(mac);
    // With nothing connected, the usual order still applies.
    expect(target([], "server")).toBe(server);
    expect(target([])).toBe(mac);
  });

  it("starts in the repository root over an earlier sub-folder in the same environment", () => {
    const identity = (project: EnvironmentProject) => ({
      ...project.repositoryIdentity!,
      rootPath: "/work/workspace",
    });
    const base = makeProject("old-tool", "mac", {
      workspaceRoot: "/work/workspace/_archive/old-tool",
      repositoryKey: "github.com/owner/workspace",
    });
    const subfolder = { ...base, repositoryIdentity: identity(base) };
    const root = {
      ...makeProject("workspace", "mac", { workspaceRoot: "/work/workspace" }),
      repositoryIdentity: identity(base),
    };
    expect(
      getProjectScopeSelectionTarget(
        { ...makeScope([subfolder, root]), representative: root },
        EnvironmentId.make("mac"),
        new Set([EnvironmentId.make("mac")]),
      ),
    ).toBe(root);
  });
});

describe("newTaskFilteredProject", () => {
  it("never starts in an archived copy of the filtered project", () => {
    const mac = { ...makeProject("goat-app", "mac"), archivedAt: "2026-01-01T00:00:00.000Z" };
    const server = makeProject("goat-app", "server");
    expect(
      newTaskFilteredProject(
        makeScope([mac, server]),
        null,
        new Set([mac.environmentId, server.environmentId]),
        { environmentId: "mac", projectId: "goat-app" },
      ),
    ).toEqual({ environmentId: "server", projectId: "goat-app" });
  });

  it("prefers the remembered copy of the filtered project", () => {
    const mac = makeProject("goat-app", "mac");
    const server = makeProject("goat-app", "server");
    const connected = new Set([mac.environmentId, server.environmentId]);
    const filtered = (last?: { readonly environmentId: string; readonly projectId: string }) =>
      newTaskFilteredProject(makeScope([mac, server]), null, connected, last);
    expect(filtered({ environmentId: "server", projectId: "goat-app" })).toEqual({
      environmentId: "server",
      projectId: "goat-app",
    });
    expect(filtered({ environmentId: "server", projectId: "other" })).toEqual({
      environmentId: "mac",
      projectId: "goat-app",
    });
  });
});

describe("resolveEnvironmentProjectMatch", () => {
  it("does not route a draft by the display label of a managed worktree", () => {
    const selected = makeProject("app", "mac", { workspaceRoot: "/src/primary" });
    const leaf = "lane-1234567890abcdef";
    const workspaceRoot = "/a/.goat2/worktrees/app/" + leaf;
    const lane = scopeProject(EnvironmentId.make("peer"), makeProject("goat2-folder:" + workspaceRoot, "peer", {
      title: leaf, workspaceRoot,
    }));
    const target = makeProject("app", "peer", { workspaceRoot: "/z/app" });
    expect(lane.title).toBe("app");
    expect(resolveEnvironmentProjectMatch([lane, target], selected)).toBe(target);
    expect(newTaskEnvironmentOptions({
      projects: [lane], selectedProject: selected, savedConnectionsById: { peer: { environmentLabel: "Peer" } },
      scratchEnvironments: null, fleetMachines: [], fleetTarget: null,
    })).toEqual([]);
  });

  it("follows the same repository onto the target machine", () => {
    const selected = makeProject("exampleapp", "mac", {
      repositoryKey: "github.com/sample-tools/goat",
    });
    const target = [
      makeProject("other", "server", { repositoryKey: "github.com/exampleorg/other" }),
      makeProject("exampleapp-clone", "server", { repositoryKey: "github.com/sample-tools/goat" }),
    ];
    expect(resolveEnvironmentProjectMatch(target, selected)).toBe(target[1]);
    expect(isSameRepository(target[1]!, selected)).toBe(true);
  });

  it("falls back to workspace basename, then title, for unindexed projects", () => {
    const selected = makeProject("exampleapp", "mac", { workspaceRoot: "/Users/me/exampleapp" });
    const byBasename = [
      makeProject("other", "server"),
      makeProject("srv", "server", { workspaceRoot: "/home/me/exampleapp" }),
    ];
    expect(resolveEnvironmentProjectMatch(byBasename, selected)).toBe(byBasename[1]);
    expect(isSameRepository(byBasename[1]!, selected)).toBe(false);

    const byTitle = [
      makeProject("other", "server"),
      makeProject("srv", "server", { title: "exampleapp" }),
    ];
    expect(resolveEnvironmentProjectMatch(byTitle, selected)).toBe(byTitle[1]);
  });

  it("matches workspace folder names across Windows and POSIX hosts", () => {
    const windows = makeProject("win", "windows", {
      title: "GOAT",
      workspaceRoot: "C:\\Users\\me\\goat",
    });
    const mac = makeProject("mac", "mac", {
      title: "goat (mac)",
      workspaceRoot: "/Users/me/goat/",
    });
    const other = makeProject("other", "server");

    expect(resolveEnvironmentProjectMatch([other, mac], windows)).toBe(mac);
    expect(resolveEnvironmentProjectMatch([other, windows], mac)).toBe(windows);
    const otherDrive = makeProject("d", "windows-2", { workspaceRoot: "D:/src/goat" });
    expect(resolveEnvironmentProjectMatch([other, otherDrive], windows)).toBe(otherDrive);
  });

  it("does not treat a known different repository as a basename or title match", () => {
    const selected = makeProject("exampleapp", "mac", {
      repositoryKey: "github.com/sample-tools/goat",
      workspaceRoot: "/Users/me/exampleapp",
    });
    const fork = makeProject("fork", "server", {
      repositoryKey: "github.com/someone/exampleapp",
      title: "exampleapp",
      workspaceRoot: "/home/me/exampleapp",
    });
    const unindexed = makeProject("unindexed", "server", { workspaceRoot: "/srv/exampleapp" });
    expect(resolveEnvironmentProjectMatch([fork, unindexed], selected)).toBe(unindexed);
    expect(resolveEnvironmentProjectMatch([fork], selected)).toBe(fork);
    expect(isSameRepository(fork, selected)).toBe(false);
  });
});

describe("workspaceFolderName", () => {
  it("gives volume roots and empty placeholders no folder name", () => {
    for (const root of ["", "/", "\\", "C:", "C:\\", "c:/"]) {
      expect(workspaceFolderName(root)).toBeNull();
    }
    expect(workspaceFolderName("C:\\Users\\me\\goat\\")).toBe("goat");
    expect(workspaceFolderName("\\\\server\\share")).toBe("share");
    expect(workspaceFolderName("/home/me/goat//")).toBe("goat");
  });
});

describe("new task project choice", () => {
  const picker = { pickerClosed: false, connectedEnvironmentIds: new Set<EnvironmentId>() };
  it("shows the picker for a fresh task even with one project", () => {
    const project = makeProject("first");
    expect(resolveDraftProjectSelection(null, [project], [makeScope([project])], picker)).toEqual({
      kind: "pick",
    });
  });

  it("keeps shared content and selects a connected copy of its only logical project", () => {
    const offline = makeProject("clone-offline", "offline");
    const online = makeProject("clone-online", "online");
    const projects = [offline, online];
    const result = resolveDraftProjectSelection(null, projects, [makeScope(projects)], {
      incomingShareId: "share",
      pickerClosed: true,
      connectedEnvironmentIds: new Set([online.environmentId]),
    });
    expect(result).toEqual({ kind: "select", project: online });
  });

  it("dismisses an untouched draft when its first picker is cancelled", () => {
    const project = makeProject("first");
    expect(
      resolveDraftProjectSelection(null, [project], [makeScope([project])], {
        ...picker,
        pickerClosed: true,
      }),
    ).toEqual({ kind: "dismiss" });
    expect(
      resolveDraftProjectSelection("environment:first", [project], [makeScope([project])], {
        ...picker,
        pickerClosed: true,
      }),
    ).toEqual({ kind: "preserve" });
  });

  it("starts an incoming share in the remembered project when enabled", () => {
    const first = makeProject("first");
    const last = makeProject("last");
    const projects = [first, last];
    const scopes = projects.map((project) => makeScope([project]));
    const draft = {
      incomingShareId: "share",
      pickerClosed: false,
      connectedEnvironmentIds: new Set([first.environmentId]),
      lastProject: { environmentId: last.environmentId, projectId: last.id },
    };
    expect(resolveDraftProjectSelection(null, projects, scopes, draft)).toEqual({
      kind: "select",
      project: last,
    });
    expect(
      resolveDraftProjectSelection(null, projects, scopes, { ...draft, useLastProject: false }),
    ).toEqual({ kind: "pick" });
    expect(
      resolveDraftProjectSelection(
        null,
        [first, { ...last, archivedAt: "2026-07-02" }],
        scopes,
        draft,
      ),
    ).toEqual({ kind: "pick" });
  });

  it("starts an incoming share in a connected copy when the remembered copy is offline", () => {
    const offline = makeProject("offline-copy", "offline");
    const online = makeProject("online-copy", "online");
    const other = makeProject("other");
    const projects = [offline, online, other];
    const draft = {
      incomingShareId: "share",
      pickerClosed: false,
      connectedEnvironmentIds: new Set([online.environmentId, other.environmentId]),
      lastProject: { environmentId: offline.environmentId, projectId: offline.id },
    };
    const scopes = [makeScope([offline, online]), makeScope([other])];
    expect(resolveDraftProjectSelection(null, projects, scopes, draft)).toEqual({
      kind: "select",
      project: online,
    });

    // Grouping keeps only the freshest registration of a path as a member; a stale one
    // stays a ref of the scope.
    const stale = makeProject("stale-copy", "offline");
    const groupedScope = {
      ...makeScope([offline, online]),
      projectRefs: [offline, stale, online].map((project) => ({
        environmentId: project.environmentId,
        projectId: project.id,
      })),
    };
    expect(
      resolveDraftProjectSelection(null, [...projects, stale], [groupedScope, scopes[1]!], {
        ...draft,
        lastProject: { environmentId: stale.environmentId, projectId: stale.id },
      }),
    ).toEqual({ kind: "select", project: online });
  });

  // regression: #1971 a cancelled multi-project share picker must leave a way out.
  it("keeps a shared draft unlocked after picker cancellation until a destination is chosen", async () => {
    const first = makeProject("first");
    const second = makeProject("second", "other");
    const projects = [first, second];
    const scopes = projects.map((project) => makeScope([project]));
    const share: IncomingShareDraft = {
      schemaVersion: 1,
      id: "share",
      createdAt: "2026-10-28T00:00:00.000Z",
      text: "Keep this shared task",
      attachments: [],
      warnings: [],
    };
    const persisted = new Map([[share.id, share]]);
    const inbox = new IncomingShareInbox({
      loadDrafts: async () => [...persisted.values()],
      writeDraft: async (draft) => void persisted.set(draft.id, draft),
      removeDraft: async (id) => void persisted.delete(id),
      getPayloads: () => [],
      clearPayloads: () => undefined,
      buildDraft: async () => {
        throw new Error("The native share is already in the inbox");
      },
      idForPayloads: async () => share.id,
      now: () => share.createdAt,
    });
    const transfer = (selectedProjectKey: string | null, selectedProject = first) =>
      resolveDraftShareTransfer({
        selectedProjectKey,
        selectedProject,
        hasPendingShare: true,
        awaitingServerConfig: false,
        isImportingShare: false,
      });
    const sharing = { ...picker, incomingShareId: share.id };

    expect(resolveDraftProjectSelection(null, projects, scopes, sharing)).toEqual({ kind: "pick" });
    expect(transfer(null)).toEqual({ project: null, isPending: false });
    expect(
      resolveDraftProjectSelection(null, projects, scopes, { ...sharing, pickerClosed: true }),
    ).toEqual({ kind: "pick" });
    // The same pending flag guards both Back and the project chooser in the draft screen.
    expect(transfer(null)).toEqual({ project: null, isPending: false });
    await expect(inbox.refresh({ ingestNative: false })).resolves.toEqual([share]);

    const selectedKey = "other:second";
    expect(resolveDraftProjectSelection(selectedKey, projects, scopes, sharing)).toEqual({
      kind: "preserve",
    });
    // Selection hydration must not import into the fallback first project.
    expect(transfer(selectedKey)).toEqual({ project: null, isPending: false });
    const chosen = transfer(selectedKey, second);
    expect(chosen).toEqual({ project: second, isPending: true });
    if (!chosen.project) throw new Error("The chosen share destination is missing");
    const destination = {
      environmentId: String(chosen.project.environmentId),
      projectId: String(chosen.project.id),
    };
    await expect(inbox.reserve(share.id, destination)).resolves.toEqual([
      { ...share, destination: { environmentId: "other", projectId: "second" } },
    ]);
  });

  it("keeps active share imports locked and waits for the route's explicit destination", () => {
    const first = makeProject("first");
    const second = makeProject("second", "other");
    const options = {
      selectedProjectKey: "environment:first",
      selectedProject: first,
      initialProjectRef: { environmentId: "other", projectId: "second" },
      hasPendingShare: true,
      awaitingServerConfig: false,
      isImportingShare: false,
    };
    expect(resolveDraftShareTransfer(options)).toEqual({ project: null, isPending: false });
    expect(
      resolveDraftShareTransfer({ ...options, selectedProjectKey: null, isImportingShare: true }),
    ).toEqual({ project: null, isPending: true });
    expect(
      resolveDraftShareTransfer({
        ...options,
        selectedProjectKey: "other:second",
        selectedProject: second,
        awaitingServerConfig: true,
      }),
    ).toEqual({ project: second, isPending: false });
  });

  it("validates remembered projects and prefers the current thread's project", () => {
    const projects = [makeProject("first"), makeProject("current", "other")];
    const options = {
      projects,
      requestId: "request",
      useLastProject: true,
      currentProject: undefined,
      filteredProject: undefined,
      lastProject: { environmentId: "environment", projectId: "first" },
    };
    expect(newTaskDestination(options)).toEqual({
      draft: { requestId: "request", environmentId: "environment", projectId: "first" },
    });
    expect(
      newTaskDestination({
        ...options,
        currentProject: { environmentId: "other", projectId: "current" },
      }),
    ).toEqual({ draft: { requestId: "request", environmentId: "other", projectId: "current" } });
    expect(
      newTaskDestination({
        ...options,
        currentProject: { environmentId: "other", projectId: "current" },
        filteredProject: { environmentId: "environment", projectId: "first" },
      }),
    ).toEqual({ draft: { requestId: "request", environmentId: "other", projectId: "current" } });
    expect(
      newTaskDestination({
        ...options,
        lastProject: { environmentId: "removed", projectId: "first" },
      }),
    ).toEqual({ draft: { requestId: "request" } });
    expect(newTaskDestination({ ...options, lastProject: undefined })).toEqual({
      draft: { requestId: "request" },
    });
  });

  it("starts in the thread list's filtered project ahead of the remembered one", () => {
    const projects = [makeProject("bravo"), makeProject("alpha")];
    expect(
      newTaskDestination({
        projects,
        requestId: "request",
        useLastProject: true,
        currentProject: undefined,
        filteredProject: { environmentId: "environment", projectId: "alpha" },
        lastProject: { environmentId: "environment", projectId: "bravo" },
      }),
    ).toEqual({
      draft: { requestId: "request", environmentId: "environment", projectId: "alpha" },
    });
  });

  it("opens the picker for an archived remembered project while preserving an explicit current project", () => {
    const archived = { ...makeProject("archived"), archivedAt: "2026-01-01T00:00:00.000Z" };
    const options = {
      projects: [archived],
      requestId: "request",
      useLastProject: true,
      currentProject: undefined,
      filteredProject: undefined,
      lastProject: { environmentId: "environment", projectId: "archived" },
    };
    expect(newTaskDestination(options)).toEqual({ draft: { requestId: "request" } });
    expect(newTaskDestination({ ...options, currentProject: options.lastProject })).toEqual({
      draft: { requestId: "request", environmentId: "environment", projectId: "archived" },
    });
  });

  it("honors Use last project together with B27's connected-project selection", () => {
    const offline = makeProject("offline-copy", "offline");
    const online = makeProject("online-copy", "online");
    const projects = [offline, online];
    const scope = makeScope(projects);
    const options = {
      projects,
      projectScopes: [scope],
      connectedEnvironmentIds: new Set([online.environmentId]),
      requestId: "request",
      useLastProject: true,
      currentProject: undefined,
      filteredProject: undefined,
      lastProject: { environmentId: "offline", projectId: "offline-copy" },
    };
    expect(newTaskDestination(options)).toEqual({
      draft: { requestId: "request", environmentId: "online", projectId: "online-copy" },
    });
    expect(newTaskDestination({ ...options, useLastProject: false })).toEqual({
      draft: { requestId: "request" },
    });
    expect(
      getProjectScopeSelectionTarget(scope, offline.environmentId, options.connectedEnvironmentIds),
    ).toBe(online);
    expect(newTaskDestination({ ...options, useLastProject: undefined })).toEqual(
      newTaskDestination(options),
    );
  });
});

it("defaults to No project only when no pickable projects exist", async () => {
  const { newTaskNoProjectDefault } = await import("./new-task-project-selection");
  const connected = [{ environmentId: "home", connectionState: "connected" }, { environmentId: "other", connectionState: "connected" }];
  expect(newTaskNoProjectDefault({ projects: [], connectedEnvironments: connected, preferredEnvironmentId: "other" })).toBe("other");
  expect(newTaskNoProjectDefault({ projects: [], connectedEnvironments: connected, preferredEnvironmentId: "missing" })).toBe("home");
  expect(newTaskNoProjectDefault({ projects: [], connectedEnvironments: [], preferredEnvironmentId: null })).toBeNull();
  expect(newTaskNoProjectDefault({ projects: [makeProject("registered")], connectedEnvironments: connected, preferredEnvironmentId: "other" })).toBeNull();
  expect(newTaskNoProjectDefault({ projects: [{ ...makeProject("scratch"), isScratch: true }], connectedEnvironments: connected, preferredEnvironmentId: "other" })).toBe("other");
});
