import { describe, expect, it, vi } from "vitest";
import type { Project } from "@goat2/contracts-rs";
import { environmentProjectsOf, remoteCardGroupOf, remoteScopedProjectKeysOf, rowProjectOf, scopedProjectKeysOf, sidebarProjectGroupsOf, sidebarProjectLookupOf } from "./sidebarProjects.ts";
import type { Goat2SidebarCard } from "./cardShell.ts";

const at = "2026-11-29T00:00:00Z";
const project = (id: string, patch: Record<string, unknown> = {}) =>
  ({ id, title: id, workspaceRoot: "/Users/you/" + id, defaultModelSelection: null, scripts: [], createdAt: at, updatedAt: at, deletedAt: null, ...patch }) as unknown as Project;

describe("sidebar projects (host projects -> v1 project snapshots)", () => {
  it("decodes each project on its own: one v1 cannot read is skipped, the others stay", () => {
    const error = vi.spyOn(console, "error").mockImplementation(() => {});
    const newer = project("newer", { title: "" });
    const out = environmentProjectsOf([project("api-server"), newer, project("web")]);
    expect(out.map((p) => p.id)).toEqual(["api-server", "web"]);
    expect(error).toHaveBeenCalledOnce();
    error.mockRestore();
  });
  it("normalizes open host enums before decoding", () => {
    const out = environmentProjectsOf([project("newer", { scripts: [{ id: "s", name: "Launch", command: "go", icon: "terminal", runOnWorktreeCreate: false }], defaultThreadEnvMode: "sandbox" })]);
    expect(out[0]?.scripts[0]?.icon).toBe("play");
    expect(out[0]?.defaultThreadEnvMode).toBeUndefined();
  });
  it("leaves archived and deleted projects out", () => {
    expect(environmentProjectsOf([project("a", { archivedAt: at }), project("b", { deletedAt: at }), project("c")]).map((p) => p.id)).toEqual(["c"]);
  });
  it("reads a default model whose options are null as one without options (the wire allows null)", () => {
    const out = environmentProjectsOf([project("api-server", { defaultModelSelection: { instanceId: "codex", model: "gpt-6.1-terra", options: null } })]);
    expect(out.map((p) => p.id)).toEqual(["api-server"]);
    expect(out[0]!.defaultModelSelection).toEqual({ instanceId: "codex", model: "gpt-6.1-terra" });
  });
  it("groups projects and maps a chosen scope to their physical keys; no scope means every project", () => {
    const groups = sidebarProjectGroupsOf(environmentProjectsOf([project("api-server"), project("web")]));
    expect(groups.map((g) => g.displayName).sort()).toEqual(["api-server", "web"]);
    const web = groups.find((g) => g.displayName === "web")!;
    expect(scopedProjectKeysOf(groups, [])).toBeNull();
    expect([...scopedProjectKeysOf(groups, [web.projectKey])!]).toEqual([`${web.memberProjectRefs[0]!.environmentId}:web`]);
  });

  it("names a row by its project group as v1 does; an unknown project is not named here", () => {
    const projects = environmentProjectsOf([project("api", { title: "API server" }), project("web")]);
    const lookup = sidebarProjectLookupOf(projects, sidebarProjectGroupsOf(projects));
    const env = projects[0]!.environmentId;
    expect(lookup.displayNameByKey.get(`${env}:api`)).toBe("API server");
    expect(lookup.projectByKey.get(`${env}:api`)?.title).toBe("API server");
    expect(lookup.displayNameByKey.get(`${env}:nope`)).toBeUndefined();
  });
  it("matches a row to a host project only by the card's own projectId", () => {
    const projects = environmentProjectsOf([project("app", { title: "The App" })]);
    const lookup = sidebarProjectLookupOf(projects, sidebarProjectGroupsOf(projects));
    const env = projects[0]!.environmentId;
    const fallback = { project: "folder-stand-in", projectDisplayName: "app" };
    // A card without a projectId whose folder is named like a host project stays on the folder name.
    expect(rowProjectOf(lookup, env, null, fallback)).toBe(fallback);
    const named = rowProjectOf(lookup, env, "app", fallback);
    expect(named.projectDisplayName).toBe("The App");
    expect(named.project).toBe(lookup.projectByKey.get(`${env}:app`));
    expect(rowProjectOf(lookup, env, "unknown", fallback)).toEqual(fallback);
  });
});

describe("threads on other machines in the project scope (lane goat2_remote_workspace_identity)", () => {
  const remoteCard = (id: string, root: string) => ({
    id, kind: "user", title: id, projectId: null, parent: null, machine: { nodeId: "node-cc13", name: "cc-13" },
    engine: { providerInstanceId: "codex", modelSelection: { instanceId: "codex", model: "m" }, runtimeMode: "full-access", cwd: root },
    workspace: { mode: "worktree", root, worktreePath: root + "-wt", branch: "b", baseRef: "goat2", managed: true, preparation: "ready" },
    status: "idle", needsYou: null, latestAnswerExcerpt: "", archivedAt: null, updatedAt: at,
  }) as unknown as Goat2SidebarCard;
  it("keeps a remote thread in the scope of the project it shows under, and only that one", () => {
    const groups = sidebarProjectGroupsOf(environmentProjectsOf([project("api-server"), project("web")]));
    const web = groups.find((g) => g.displayName === "web")!;
    const scoped = scopedProjectKeysOf(groups, [web.projectKey]);
    const cards = new Map([["k-web", remoteCard("r-web", "/home/ubuntu/Developer/web")], ["k-api", remoteCard("r-api", "/home/ubuntu/api-server")]]);
    const shells = [{ key: "k-web", environmentId: "node-cc13", projectId: "web" }, { key: "k-api", environmentId: "node-cc13", projectId: "api-server" }];
    const keys = remoteScopedProjectKeysOf(scoped, groups, shells, cards, (s) => s.key);
    expect([...keys!].sort()).toEqual([...scoped!, "node-cc13:web"].sort());
    expect(remoteScopedProjectKeysOf(null, groups, shells, cards, (s) => s.key)).toBeNull();
  });
});


describe("threads on other machines grouped by their repository key (lane goat2_remote_workspace_identity)", () => {
  const identity = (key: string) => ({ canonicalKey: key, locator: { source: "git-remote", remoteName: "origin", remoteUrl: "https://" + key + ".git" } });
  const remote = (root: string, repositoryKey?: string) => ({
    id: "r-" + root, kind: "user", title: "remote", projectId: null, parent: null, machine: { nodeId: "node-cc13", name: "cc-13" },
    engine: { providerInstanceId: "codex", modelSelection: { instanceId: "codex", model: "m" }, runtimeMode: "full-access", cwd: root },
    workspace: { mode: "worktree", root, worktreePath: root + "-wt", branch: "b", baseRef: "goat2", managed: true, preparation: "ready" },
    ...(repositoryKey ? { repositoryKey } : {}),
    status: "idle", needsYou: null, latestAnswerExcerpt: "", archivedAt: null, updatedAt: at,
  }) as unknown as Goat2SidebarCard;
  const groups = sidebarProjectGroupsOf(environmentProjectsOf([
    project("goat2", { repositoryIdentity: identity("github.com/goat-si/goat") }),
    project("fork", { workspaceRoot: "/Users/you/elsewhere", repositoryIdentity: identity("github.com/someone/fork") }),
    project("notes"),
  ]));
  const nameOf = (card: Goat2SidebarCard) => remoteCardGroupOf(card, groups)?.displayName ?? null;

  it("joins the project with its key, whatever the folder is called", () => {
    expect(nameOf(remote("/home/ubuntu/src/fork-checkout", "github.com/someone/fork"))).toBe("fork");
    expect(nameOf(remote("/home/ubuntu/Developer/goat2", "github.com/goat-si/goat"))).toBe("goat2");
  });
  it("never joins a project of another repository by folder name; a project without an identity still matches by folder", () => {
    expect(nameOf(remote("/home/ubuntu/Developer/goat2", "github.com/other/goat2"))).toBeNull();
    expect(nameOf(remote("/home/ubuntu/notes", "github.com/me/notes"))).toBe("notes");
  });
  it("matches by folder name when the owning host sends no key (an older host, a folder without a remote)", () => {
    expect(nameOf(remote("/home/ubuntu/Developer/goat2"))).toBe("goat2");
  });
});
