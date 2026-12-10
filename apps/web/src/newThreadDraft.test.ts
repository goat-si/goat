// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { clearMachineDispatchHighlight, dispatchToMachine } from "./fleet/dispatchToMachine";
import { ProjectId } from "@goat2/contracts";
import type { Project as WireProject } from "@goat2/contracts-rs";
import { forgetFolderWorkspace, readFolderWorkspace, storeFolderWorkspace } from "./folderWorkspaces";
import { GOAT2_ENVIRONMENT_ID } from "./environment";
import {
  __resetNewThreadDraftForTests,
  additionalNewThreadRoots,
  addNewThreadFolders,
  applyNewThreadDefault,
  beginNewThreadDraft,
  chooseNewThreadEnvMode,
  firstHealthyProviderSelection,
  removeNewThreadFolder,
  targetNewThreadMachine,
  GOAT2_SCRATCH_PROJECT_ID,
  LAST_USED_PROJECT_STORAGE_KEY,
  newThreadProject,
  newThreadCwd,
  selectFolderWorkspace,
  newThreadWorkspaceStrategy,
  readNewThreadDraft,
  resetNewThreadWorkspace,
  setGoat2HostProjects,
  setNewWorktreesStartFromOrigin,
  targetNewThread,
} from "./newThreadDraft";

function makeProject(overrides: Partial<WireProject> & { id: string; title: string; workspaceRoot: string }): WireProject {
  return {
    defaultModelSelection: null,
    scripts: [],
    createdAt: "2026-11-01T00:00:00.000Z",
    updatedAt: "2026-11-01T00:00:00.000Z",
    ...overrides,
  } as WireProject;
}

beforeEach(() => {
  localStorage.clear();
  __resetNewThreadDraftForTests();
});

afterEach(() => {
  localStorage.clear();
  __resetNewThreadDraftForTests();
});

describe("newThreadDraft defaults & last-used project persistence", () => {
  it("keeps a host project with a newer script icon and its worktree strategy", () => {
    setGoat2HostProjects([makeProject({ id: "repo", title: "Repo", workspaceRoot: "/repo", defaultModelSelection: { instanceId: "codex", model: "model", options: null }, scripts: [{ id: "s", name: "Setup", command: "pwd", icon: "terminal", runOnWorktreeCreate: false }] })]);
    expect(newThreadProject().id).toBe("repo");
    expect(newThreadProject().scripts[0]?.icon).toBe("play");
    expect(newThreadProject().defaultModelSelection).toEqual({ instanceId: "codex", model: "model" });
    chooseNewThreadEnvMode("worktree");
    expect(newThreadWorkspaceStrategy()).toEqual({ type: "worktree", baseRef: "HEAD", startFromOrigin: true });
  });
  it("respects project.defaultThreadEnvMode on initial load, project switch, and post-send reset", () => {
    const localProj = makeProject({
      id: "proj-local",
      title: "Local Repo",
      workspaceRoot: "/tmp/local",
      defaultThreadEnvMode: "local",
      updatedAt: "2026-11-10T00:00:00.000Z",
    });
    const worktreeProj = makeProject({
      id: "proj-wt",
      title: "Worktree Repo",
      workspaceRoot: "/tmp/wt",
      defaultThreadEnvMode: "worktree",
      updatedAt: "2026-11-20T00:00:00.000Z",
    });

    // Initial load selects newest project (proj-wt) and initializes to worktree with startFromOrigin = true.
    setGoat2HostProjects([localProj, worktreeProj]);
    expect(newThreadProject().id).toBe("proj-wt");
    expect(readNewThreadDraft().workspace).toEqual({
      envMode: "worktree",
      branch: null,
      worktreePath: null,
      startFromOrigin: true,
    });
    expect(newThreadWorkspaceStrategy()).toEqual({
      type: "worktree",
      baseRef: "HEAD",
      startFromOrigin: true,
    });

    // Host newWorktreesStartFromOrigin = false syncs into untouched worktree draft.
    setNewWorktreesStartFromOrigin(false);
    expect(readNewThreadDraft().workspace.startFromOrigin).toBe(false);

    // Switching to localProj switches workspace to local.
    targetNewThread({ environmentId: GOAT2_ENVIRONMENT_ID, projectId: ProjectId.make("proj-local") });
    expect(readNewThreadDraft().workspace.envMode).toBe("local");

    // Switching back to worktreeProj restores worktree default.
    targetNewThread({ environmentId: GOAT2_ENVIRONMENT_ID, projectId: ProjectId.make("proj-wt") });
    expect(readNewThreadDraft().workspace.envMode).toBe("worktree");
    expect(readNewThreadDraft().workspace.startFromOrigin).toBe(false);

    // User explicitly switches to local; a background projects refresh must not clobber it.
    chooseNewThreadEnvMode("local");
    expect(readNewThreadDraft().workspace.envMode).toBe("local");
    setGoat2HostProjects([{ ...localProj }, { ...worktreeProj }]);
    expect(readNewThreadDraft().workspace.envMode).toBe("local");

    // After send (resetNewThreadWorkspace), draft returns to proj-wt's default (worktree).
    resetNewThreadWorkspace();
    expect(readNewThreadDraft().workspace.envMode).toBe("worktree");
  });

  it("persists last-used project ID in localStorage across reloads and falls back to newest updatedAt if removed", () => {
    const older = makeProject({
      id: "proj-older",
      title: "Older",
      workspaceRoot: "/tmp/older",
      defaultThreadEnvMode: "worktree",
      updatedAt: "2026-11-01T00:00:00.000Z",
    });
    const newer = makeProject({
      id: "proj-newer",
      title: "Newer",
      workspaceRoot: "/tmp/newer",
      defaultThreadEnvMode: "local",
      updatedAt: "2026-11-30T00:00:00.000Z",
    });

    setGoat2HostProjects([older, newer]);
    expect(newThreadProject().id).toBe("proj-newer");

    // User switches to older project -> persisted to localStorage.
    targetNewThread({ environmentId: GOAT2_ENVIRONMENT_ID, projectId: ProjectId.make("proj-older") });
    expect(localStorage.getItem(LAST_USED_PROJECT_STORAGE_KEY)).toBe(JSON.stringify("proj-older"));

    // Simulate reload: clear in-memory draft state while keeping localStorage.
    __resetNewThreadDraftForTests();
    setGoat2HostProjects([older, newer]);
    expect(newThreadProject().id).toBe("proj-older");
    expect(readNewThreadDraft().workspace.envMode).toBe("worktree");

    // If persisted project is removed/archived, fall back to newest updatedAt.
    __resetNewThreadDraftForTests();
    setGoat2HostProjects([newer]);
    expect(newThreadProject().id).toBe("proj-newer");
    expect(readNewThreadDraft().workspace.envMode).toBe("local");

    // Scratch selection does not overwrite persisted project ID.
    targetNewThread({ environmentId: GOAT2_ENVIRONMENT_ID, projectId: GOAT2_SCRATCH_PROJECT_ID });
    expect(newThreadProject().id).toBe(GOAT2_SCRATCH_PROJECT_ID);
    expect(localStorage.getItem(LAST_USED_PROJECT_STORAGE_KEY)).toBe(JSON.stringify("proj-older"));
  });

  it("never auto-selects logged-out or broken providers in firstHealthyProviderSelection (P1-AUTH-02)", () => {
    const loggedOutPi = {
      instanceId: "pi",
      driver: "pi",
      enabled: true,
      probe: {
        installed: true,
        version: "1.0.0",
        status: "warning",
        auth: { status: "unauthenticated" },
        checkedAt: "2026-12-16T00:00:00.000Z",
        models: [{ slug: "default", name: "default", isCustom: false, isDefault: true, capabilities: null }],
      },
    } as never;
    const readyCodex = {
      instanceId: "codex",
      driver: "codex",
      enabled: true,
      probe: {
        installed: true,
        version: "1.0.0",
        status: "ready",
        auth: { status: "authenticated" },
        checkedAt: "2026-12-16T00:00:00.000Z",
        models: [{ slug: "gpt-6.3-astra", name: "GPT-6.3 Astra", isCustom: false, isDefault: true, capabilities: null }],
      },
    } as never;

    expect(firstHealthyProviderSelection([loggedOutPi])).toBeNull();
    expect(firstHealthyProviderSelection([loggedOutPi, readyCodex])).toEqual({
      instanceId: "codex",
      model: "gpt-6.3-astra",
    });
  });
});

describe("new thread machine intent", () => {
  const remote = { nodeId: "studio", name: "Studio" };
  const resolved = { kind: "remote", source: "hub", ...remote } as const;
  it("blocks while pending, applies the default once known and rejects stale generations", () => {
    beginNewThreadDraft({ intent: "default" });
    const generation = readNewThreadDraft().generation;
    expect(readNewThreadDraft().blocked?.kind).toBe("pending");
    applyNewThreadDefault(generation, resolved);
    expect(readNewThreadDraft()).toMatchObject({ machine: remote, blocked: null });
    beginNewThreadDraft({ intent: "default" });
    applyNewThreadDefault(generation, resolved);
    expect(readNewThreadDraft().machine).toBeNull();
    expect(localStorage.getItem("goat2:last-execution-machine:v1")).toBeNull();
  });
  it("keeps an explicit local choice even when already local, and Fleet dispatch against a conflicting default", () => {
    beginNewThreadDraft({ intent: "default" });
    targetNewThreadMachine(null);
    applyNewThreadDefault(readNewThreadDraft().generation, resolved);
    expect(readNewThreadDraft()).toMatchObject({ machine: null, blocked: null });
    dispatchToMachine({ nodeId: "mini", name: "Mini" }, { focusComposer: false });
    applyNewThreadDefault(readNewThreadDraft().generation, resolved);
    expect(readNewThreadDraft().machine?.nodeId).toBe("mini");
    clearMachineDispatchHighlight();
  });
});

it("keeps additional folders on one draft and machine without changing its project", () => {
  setGoat2HostProjects([makeProject({ id: "main", title: "Main", workspaceRoot: "/main" })]);
  addNewThreadFolders(["/main/", "/service", "relative", "/service/", "/docs"]);
  expect(newThreadProject().id).toBe("main");
  expect(additionalNewThreadRoots()).toEqual(["/service", "/docs"]);
  addNewThreadFolders(["/service "]);
  expect(additionalNewThreadRoots()).toContain("/service ");
  removeNewThreadFolder("/service ");
  removeNewThreadFolder("/service");
  expect(additionalNewThreadRoots()).toEqual(["/docs"]);
  targetNewThreadMachine({ nodeId: "peer", name: "Peer" });
  addNewThreadFolders(["/local"]);
  expect(additionalNewThreadRoots()).toEqual([]);
  targetNewThreadMachine(null);
  expect(additionalNewThreadRoots()).toEqual([]);
  addNewThreadFolders(["/other"]);
  resetNewThreadWorkspace();
  expect(additionalNewThreadRoots()).toEqual([]);
});


it("allows explicitly including the original checkout alongside a new worktree", () => {
  setGoat2HostProjects([makeProject({ id: "main", title: "Main", workspaceRoot: "/main" })]);
  chooseNewThreadEnvMode("worktree");
  addNewThreadFolders(["/main", "/other"]);
  expect(additionalNewThreadRoots()).toEqual(["/main", "/other"]);
  chooseNewThreadEnvMode("local");
  expect(additionalNewThreadRoots()).toEqual(["/other"]);
});


it("restores selected working folders to the same project after a renderer restart", async () => {
  const project = makeProject({ id: "frontend", title: "Frontend", workspaceRoot: "/frontend" });
  setGoat2HostProjects([project]);
  chooseNewThreadEnvMode("worktree");
  addNewThreadFolders(["/backend", "/docs"]);
  vi.resetModules();
  const restarted = await import("./newThreadDraft");
  restarted.setGoat2HostProjects([{ ...project, workspaceRoot: "/other" }]);
  expect(restarted.additionalNewThreadRoots()).toEqual([]);
  restarted.setGoat2HostProjects([project]);
  expect(restarted.newThreadProject().id).toBe(project.id);
  expect(restarted.readNewThreadDraft().workspace.envMode).toBe("worktree");
  expect(restarted.additionalNewThreadRoots()).toEqual(["/backend", "/docs"]);
  restarted.resetNewThreadWorkspace();
  vi.resetModules();
  const empty = await import("./newThreadDraft");
  empty.setGoat2HostProjects([project]);
  expect(empty.additionalNewThreadRoots()).toEqual([]);
});

describe("named folder workspaces", () => {
  it("uses an unregistered primary as the cwd and remembers the group across new chats and a reload", async () => {
    setGoat2HostProjects([makeProject({ id: "other", title: "Other", workspaceRoot: "/other" })]);
    const group = storeFolderWorkspace("  Product  ", ["/work/ui", "/work/server", "/work/ui/", "/Docs ", "/Docs"]);
    expect(group?.name).toBe("Product");
    if (!group) throw new Error("workspace was not saved");
    selectFolderWorkspace(group);
    expect(newThreadProject().id).toBe(GOAT2_SCRATCH_PROJECT_ID);
    expect(newThreadCwd()).toBe("/work/ui");
    expect(additionalNewThreadRoots()).toEqual(["/work/server", "/Docs ", "/Docs"]);
    resetNewThreadWorkspace();
    expect(newThreadCwd()).toBe("/work/ui");
    vi.resetModules();
    const restarted = await import("./newThreadDraft");
    restarted.setGoat2HostProjects([]);
    expect(restarted.readNewThreadDraft().namedWorkspace?.id).toBe(group.id);
    expect(restarted.newThreadCwd()).toBe("/work/ui");
    expect(restarted.additionalNewThreadRoots()).toEqual(["/work/server", "/Docs ", "/Docs"]);
  });

  it("associates a matching primary project without applying its default new-worktree policy", () => {
    const matching = makeProject({ id: "client", title: "Client", workspaceRoot: "/client/", defaultThreadEnvMode: "worktree" });
    const group = storeFolderWorkspace("Together", ["/client", "/server"]);
    if (!group) throw new Error("workspace was not saved");
    selectFolderWorkspace(group);
    setGoat2HostProjects([matching]);
    expect(newThreadProject().id).toBe("client");
    expect(newThreadWorkspaceStrategy()).toBeUndefined();
    targetNewThreadMachine({ nodeId: "other-machine", name: "Other" });
    expect(newThreadCwd()).toBeUndefined();
    expect(additionalNewThreadRoots()).toEqual([]);
    targetNewThreadMachine(null);
    expect(readNewThreadDraft().namedWorkspace).toBeNull();
    expect(readFolderWorkspace(group.id)).toEqual(group);
    selectFolderWorkspace(group);
    targetNewThread({ environmentId: GOAT2_ENVIRONMENT_ID, projectId: GOAT2_SCRATCH_PROJECT_ID });
    expect(readNewThreadDraft().namedWorkspace).toBeNull();
    expect(newThreadCwd()).toBeUndefined();
  });

  it("rejects stale edits and does not automatically restore changed or deleted grants", async () => {
    const group = storeFolderWorkspace("Before", ["/primary", "/secondary"]);
    if (!group) throw new Error("workspace was not saved");
    selectFolderWorkspace(group);
    const updated = storeFolderWorkspace("After", ["/another", "/primary"], group);
    expect(updated?.id).toBe(group.id);
    expect(storeFolderWorkspace("Stale", ["/lost"], group)).toBeNull();
    expect(newThreadCwd()).toBe("/primary");
    vi.resetModules();
    const restarted = await import("./newThreadDraft");
    restarted.setGoat2HostProjects([]);
    expect(restarted.readNewThreadDraft().namedWorkspace).toBeNull();
    expect(readFolderWorkspace(group.id)?.folders).toEqual(["/another", "/primary"]);
    expect(forgetFolderWorkspace(group.id)).toBe(true);
    expect(readFolderWorkspace(group.id)).toBeNull();
  });
});
