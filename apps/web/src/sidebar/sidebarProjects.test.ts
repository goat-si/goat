import { describe, expect, it, vi } from "vitest";
import type { Project } from "@goat2/contracts-rs";
import { admittedLocalThreadKeysOf, environmentProjectsOf, localCardGroupOf, remoteCardGroupOf, remoteScopedProjectKeysOf, rowProjectOf, scopedProjectKeysOf, sidebarProjectGroupsOf, sidebarProjectLookupOf } from "./sidebarProjects.ts";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";
import type { Goat2SidebarCard } from "./cardShell.ts";
import { setFlagsFromString } from "node:v8";
import { runInNewContext } from "node:vm";

const at = "2026-11-29T00:00:00Z";
const project = (id: string, patch: Record<string, unknown> = {}) =>
  ({ id, title: id, workspaceRoot: "/Users/you/" + id, defaultModelSelection: null, scripts: [], createdAt: at, updatedAt: at, deletedAt: null, ...patch }) as unknown as Project;

const grouping = { sidebarProjectGroupingMode: "repository" as const, sidebarProjectGroupingOverrides: {} };
const remote = (id: string, root: string): Goat2SidebarCard => ({
  id, kind: "user", projectId: null, machine: { nodeId: "remote" }, engine: { cwd: root },
  workspace: { root }, archivedAt: null, updatedAt: at,
}) as unknown as Goat2SidebarCard;

describe("project match reuse", () => {
  it("only reads match inputs for changed cards across sorted and filtered maps", () => {
    const projects = environmentProjectsOf([project("a"), project("b")]);
    const reads = [0, 0, 0];
    const tracked = (index: number) => new Proxy(remote(String(index), index === 1 ? "/remote/b" : "/remote/a"), {
      get(target, key, receiver) { if (key === "repositoryKey") reads[index]!++; return Reflect.get(target, key, receiver); },
    });
    const a = tracked(0), b = tracked(1), changed = tracked(2);
    const first = sidebarProjectGroupsOf(projects, { grouping, sortOrder: "updated_at", cards: { a, b } });
    expect(reads).toEqual([1, 1, 0]);
    const second = sidebarProjectGroupsOf(projects, { grouping, sortOrder: "updated_at", cards: { a, b: changed } });
    remoteCardGroupOf(a, second); remoteCardGroupOf(changed, second);
    const filtered = sidebarProjectGroupsOf(projects, { grouping, sortOrder: "created_at", cards: { a } });
    remoteCardGroupOf(a, filtered);
    expect(reads).toEqual([1, 1, 1]);
    expect(second.find((g) => g.displayName === "a")).toBe(first.find((g) => g.displayName === "a"));
  });

  it("agrees with a fresh grouping through card, project, preference and order changes", () => {
    let seed = 91;
    const random = () => { seed = (seed * 1664525 + 1013904223) >>> 0; return seed / 2 ** 32; };
    const identity = (key: string) => ({ canonicalKey: key, locator: { source: "git-remote", remoteName: "origin", remoteUrl: `https://${key}.git` } });
    let projects = environmentProjectsOf([
      project("a", { repositoryIdentity: identity("github.com/example/a") }),
      project("b", { workspaceRoot: "/other/a" }), project("c"),
    ]);
    let cards: Record<string, Goat2SidebarCard> = Object.fromEntries(Array.from({ length: 12 }, (_, i) => [String(i), remote(String(i), `/remote/${["a", "b", "c"][i % 3]}`)]));
    for (let step = 0; step < 100; step++) {
      const id = String(Math.floor(random() * 12));
      cards = { ...cards };
      if (random() < 0.15) delete cards[id];
      else cards[id] = { ...remote(id, `/remote/${["a", "b", "c", "unknown"][Math.floor(random() * 4)]}`),
        repositoryKey: random() < 0.5 ? "github.com/example/a" : null,
        updatedAt: new Date(Date.parse(at) + Math.floor(random() * 100000)).toISOString(),
      } as Goat2SidebarCard;
      if (step % 13 === 0) projects = environmentProjectsOf([
        project("a", { title: `A ${step}`, repositoryIdentity: identity("github.com/example/a") }),
        project("b", { workspaceRoot: step % 2 ? "/other/a" : "/other/b", archivedAt: step % 26 === 0 ? at : null }),
        project("c"),
      ]).slice().reverse();
      const settings = { sidebarProjectGroupingMode: (["repository", "repository_path", "separate"] as const)[Math.floor(random() * 3)]!, sidebarProjectGroupingOverrides: step % 5 === 0 ? { "github.com/example/a": "separate" as const } : {} };
      const sortOrder = (["manual", "updated_at", "created_at"] as const)[Math.floor(random() * 3)]!;
      const options = { grouping: settings, sortOrder, cards };
      const cached = sidebarProjectGroupsOf(projects, options);
      const fresh = sidebarProjectGroupsOf([...projects], options);
      expect(cached, `groups step ${step}`).toEqual(fresh);
      for (const card of Object.values(cards)) {
        expect(remoteCardGroupOf(card, cached)?.projectKey ?? null, `match step ${step}`).toBe(remoteCardGroupOf(card, fresh)?.projectKey ?? null);
      }
    }
  });

  it("does not retain earlier card maps or replaced cards", async () => {
    setFlagsFromString("--expose_gc");
    const gc = runInNewContext("gc") as () => void;
    const projects = environmentProjectsOf([project("a")]);
    let cards = { a: remote("a", "/remote/a") };
    const earlier: Array<{ cards: WeakRef<object>; card: WeakRef<object> }> = [];
    for (let i = 0; i < 30; i++) {
      cards = { a: { ...cards.a, updatedAt: new Date(Date.parse(at) + i * 1000).toISOString() } };
      sidebarProjectGroupsOf(projects, { grouping, sortOrder: "updated_at", cards });
      earlier.push({ cards: new WeakRef(cards), card: new WeakRef(cards.a) });
    }
    for (let i = 0; i < 3; i++) { await new Promise((resolve) => setTimeout(resolve, 0)); gc(); }
    expect(earlier.slice(0, 25).filter((entry) => entry.cards.deref() || entry.card.deref())).toHaveLength(0);
    expect(cards.a).toBeDefined();
  });
});

describe("sidebar projects (host projects -> v1 project snapshots)", () => {
  it("decodes each project on its own: one v1 cannot read is skipped, the others stay", () => {
    const error = vi.spyOn(console, "error").mockImplementation(() => {});
    const newer = project("newer", { title: "" });
    const out = environmentProjectsOf([project("api-server"), newer, project("web")]);
    expect(out.map((p) => p.id)).toEqual(["api-server", "web"]);
    expect(error).toHaveBeenCalledOnce();
    error.mockRestore();
  });
  it("shows a managed project's repository or its custom name, keeping its original root", () => {
    const workspaceRoot = "/home/dev/.goat2/worktrees/goat2/lane-0123456789abcdef";
    const out = environmentProjectsOf([
      project("default", { workspaceRoot, title: "lane-0123456789abcdef" }),
      project("custom", { workspaceRoot, title: "Dashboard" }),
    ]);
    expect(out.map((p) => [p.title, p.workspaceRoot])).toEqual([["goat2", workspaceRoot], ["Dashboard", workspaceRoot]]);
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
  it("strips managed bare-cache suffix when matching by folder name or key", () => {
    const bareRoot = "/home/ubuntu/.goat2/repos/github.com/goat-si/goat2--daba010135ed.git";
    expect(nameOf(remote(bareRoot))).toBe("goat2");
    expect(nameOf(remote(bareRoot, "github.com/goat-si/goat"))).toBe("goat2");
  });
  it("resolves multi-checkout local groups deterministically in repository mode and respects separate mode/overrides", () => {
    const twoLocal = environmentProjectsOf([
      project("goat", { workspaceRoot: "/Users/you/Developer/goat", repositoryIdentity: { ...identity("github.com/goat-si/goat"), rootPath: "/Users/you/Developer/goat" } }),
      project("goat2_review", { workspaceRoot: "/Users/you/Developer/goat2_review", repositoryIdentity: { ...identity("github.com/goat-si/goat"), rootPath: "/Users/you/Developer/goat2_review" } }),
    ]);
    // Per-checkout override keeps goat2_review separate while goat stays repository-grouped.
    const mixedGroups = sidebarProjectGroupsOf(twoLocal, {
      grouping: {
        sidebarProjectGroupingMode: "repository",
        sidebarProjectGroupingOverrides: { [`${GOAT2_ENVIRONMENT_ID}:/Users/you/Developer/goat2_review`]: "separate" },
      },
      sortOrder: "manual",
    });
    expect(mixedGroups).toHaveLength(2);
    // Remote bare cache joins the canonical non-separated `goat` group, not null or `goat2_review`.
    expect(
      remoteCardGroupOf(
        remote("/home/ubuntu/.goat2/repos/github.com/goat-si/goat--daba010135ed.git", "github.com/goat-si/goat"),
        mixedGroups,
        "repository",
      )?.displayName,
    ).toBe("goat");
    // Remote `goat2_review` also joins the repo-grouped `goat` rather than intruding on local separated `goat2_review`.
    expect(
      remoteCardGroupOf(remote("/home/ubuntu/Developer/goat2_review", "github.com/goat-si/goat"), mixedGroups, "repository")?.displayName,
    ).toBe("goat");
    // A single local project with a per-checkout `separate` override never absorbs unmatched remote same-repo cards.
    const singleSeparated = sidebarProjectGroupsOf(
      environmentProjectsOf([
        project("goat", { workspaceRoot: "/Users/you/Developer/goat", repositoryIdentity: { ...identity("github.com/goat-si/goat"), rootPath: "/Users/you/Developer/goat" } }),
      ]),
      {
        grouping: {
          sidebarProjectGroupingMode: "repository",
          sidebarProjectGroupingOverrides: { [`${GOAT2_ENVIRONMENT_ID}:/Users/you/Developer/goat`]: "separate" },
        },
        sortOrder: "manual",
      },
    );
    expect(
      remoteCardGroupOf(remote("/home/ubuntu/Developer/goat", "github.com/goat-si/goat"), singleSeparated, "repository"),
    ).toBeNull();
    // In global `separate` mode, remote cards never merge across physical checkouts.
    const separateGroups = sidebarProjectGroupsOf(twoLocal, {
      grouping: { sidebarProjectGroupingMode: "separate", sidebarProjectGroupingOverrides: {} },
      sortOrder: "manual",
    });
    expect(
      remoteCardGroupOf(remote("/home/ubuntu/Developer/goat", "github.com/goat-si/goat"), separateGroups, "separate"),
    ).toBeNull();
    // In `repository_path` mode, distinct repo-relative subpaths never collapse.
    const monoProjects = environmentProjectsOf([
      project("root", { workspaceRoot: "/Users/you/goat", repositoryIdentity: { ...identity("github.com/goat-si/goat"), rootPath: "/Users/you/goat" } }),
      project("web", { workspaceRoot: "/Users/you/goat/apps/web", repositoryIdentity: { ...identity("github.com/goat-si/goat"), rootPath: "/Users/you/goat" } }),
    ]);
    const monoGroups = sidebarProjectGroupsOf(monoProjects, {
      grouping: { sidebarProjectGroupingMode: "repository_path", sidebarProjectGroupingOverrides: {} },
      sortOrder: "manual",
    });
    const remoteWithoutMainRoot = remote("/home/ubuntu/goat/apps/mobile", "github.com/goat-si/goat");
    expect(remoteCardGroupOf(remoteWithoutMainRoot, monoGroups, "repository_path")).toBeNull();
    const remoteWebSubpath = {
      ...remote("/home/ubuntu/goat/apps/web", "github.com/goat-si/goat"),
      checkout: { mainRoot: "/home/ubuntu/goat" },
    } as unknown as Goat2SidebarCard;
    expect(remoteCardGroupOf(remoteWebSubpath, monoGroups, "repository_path")?.displayName).toBe("web");
  });
  it("admits local project-less repo-key threads individually into project scope without leaking or reassigning other projects", () => {
    const localCard = (id: string, root: string, repositoryKey?: string): Goat2SidebarCard => ({
      id, kind: "user", title: id, projectId: null, parent: null, machine: null,
      engine: { providerInstanceId: "codex", modelSelection: { instanceId: "codex", model: "m" }, runtimeMode: "full-access", cwd: root },
      workspace: { mode: "local", root, managed: false, preparation: null },
      ...(repositoryKey ? { repositoryKey } : {}),
      status: "idle", needsYou: null, latestAnswerExcerpt: "", archivedAt: null, updatedAt: at,
    }) as unknown as Goat2SidebarCard;
    const twoSameRepo = environmentProjectsOf([
      project("goat", { workspaceRoot: "/Users/you/Developer/goat", repositoryIdentity: { ...identity("github.com/goat-si/goat"), rootPath: "/Users/you/Developer/goat" } }),
      project("goat2_review", { workspaceRoot: "/Users/you/Developer/goat2_review", repositoryIdentity: { ...identity("github.com/goat-si/goat"), rootPath: "/Users/you/Developer/goat2_review" } }),
    ]);
    const splitGroups = sidebarProjectGroupsOf(twoSameRepo, {
      grouping: {
        sidebarProjectGroupingMode: "repository",
        sidebarProjectGroupingOverrides: { [`${GOAT2_ENVIRONMENT_ID}:/Users/you/Developer/goat2_review`]: "separate" },
      },
      sortOrder: "manual",
    });
    const goatGroup = splitGroups.find((g) => g.displayName === "goat")!;
    const scoped = scopedProjectKeysOf(splitGroups, [goatGroup.projectKey]);
    // Physically inside goat2_review (separated): must NOT be reassigned to goat when filtering by goat!
    const insideReview = localCard("l-review", "/Users/you/Developer/goat2_review/sub", "github.com/goat-si/goat");
    // Outside all registered local roots, same repo: joins goat!
    const unregClone = localCard("l-match", "/Users/you/Developer/goat-extra", "github.com/goat-si/goat");
    const unrelated = localCard("l-other", "/Users/you/Developer/other", "github.com/someone/other");
    const cards = new Map([["k-review", insideReview], ["k-match", unregClone], ["k-other", unrelated]]);
    const shells = [
      { key: "k-review", environmentId: GOAT2_ENVIRONMENT_ID, projectId: "sub" },
      { key: "k-match", environmentId: GOAT2_ENVIRONMENT_ID, projectId: "goat-extra" },
      { key: "k-other", environmentId: GOAT2_ENVIRONMENT_ID, projectId: "goat-extra" },
    ];
    expect(localCardGroupOf(unregClone, splitGroups, [], "repository")).toBe(goatGroup.projectKey);
    expect(localCardGroupOf(unregClone, splitGroups, [], "separate")).toBeUndefined();
    const admitted = admittedLocalThreadKeysOf(scoped, splitGroups, shells, cards, (s) => s.key, "repository");
    expect([...(admitted ?? [])]).toEqual(["k-match"]);
  });

  it("honors source-checkout physical separate overrides on local, remote, and linked-worktree cards before matching or scope admission", () => {
    const localGroups = sidebarProjectGroupsOf(
      environmentProjectsOf([
        project("goat", {
          workspaceRoot: "/Users/you/Developer/goat",
          repositoryIdentity: { ...identity("github.com/goat-si/goat"), rootPath: "/Users/you/Developer/goat" },
        }),
      ]),
      { grouping: { sidebarProjectGroupingMode: "repository", sidebarProjectGroupingOverrides: {} }, sortOrder: "manual" },
    );
    const goatGroup = localGroups[0]!;
    const localRoots = [{ id: goatGroup.projectKey, workspaceRoot: "/Users/you/Developer/goat" }];
    const scoped = scopedProjectKeysOf(localGroups, [goatGroup.projectKey]);

    const unregClone = {
      id: "local-clone", kind: "user", title: "clone", projectId: null, parent: null, machine: null,
      engine: { providerInstanceId: "codex", modelSelection: { instanceId: "codex", model: "m" }, runtimeMode: "full-access", cwd: "/Users/you/Developer/goat-extra" },
      workspace: { mode: "local", root: "/Users/you/Developer/goat-extra", managed: false, preparation: null },
      repositoryKey: "github.com/goat-si/goat",
      status: "idle", needsYou: null, latestAnswerExcerpt: "", archivedAt: null, updatedAt: at,
    } as unknown as Goat2SidebarCard;
    const linkedWt = {
      id: "local-wt", kind: "user", title: "wt", projectId: null, parent: null, machine: null,
      engine: { providerInstanceId: "codex", modelSelection: { instanceId: "codex", model: "m" }, runtimeMode: "full-access", cwd: "/Users/you/Developer/goat-wt-b" },
      workspace: { mode: "local", root: "/Users/you/Developer/goat-wt-b", managed: false, preparation: null },
      checkout: { mainRoot: "/Users/you/Developer/goat" },
      repositoryKey: "github.com/goat-si/goat",
      status: "idle", needsYou: null, latestAnswerExcerpt: "", archivedAt: null, updatedAt: at,
    } as unknown as Goat2SidebarCard;
    const remoteWt = {
      id: "remote-wt", kind: "user", title: "rwt", projectId: null, parent: null,
      machine: { nodeId: "node-macmini", name: "macmini" },
      engine: { providerInstanceId: "codex", modelSelection: { instanceId: "codex", model: "m" }, runtimeMode: "full-access", cwd: "/Users/jun/Developer/goat-wt-r" },
      workspace: { mode: "local", root: "/Users/jun/Developer/goat-wt-r", managed: false, preparation: null },
      checkout: { mainRoot: "/Users/jun/Developer/goat" },
      repositoryKey: "github.com/goat-si/goat",
      status: "idle", needsYou: null, latestAnswerExcerpt: "", archivedAt: null, updatedAt: at,
    } as unknown as Goat2SidebarCard;

    const withOverrides = {
      sidebarProjectGroupingMode: "repository" as const,
      sidebarProjectGroupingOverrides: {
        [`${GOAT2_ENVIRONMENT_ID}:/Users/you/Developer/goat-extra`]: "separate" as const,
        [`${GOAT2_ENVIRONMENT_ID}:/Users/you/Developer/goat-wt-b`]: "separate" as const,
        "node-macmini:/Users/jun/Developer/goat-wt-r": "separate" as const,
      },
    };
    expect(localCardGroupOf(unregClone, localGroups, localRoots, withOverrides)).toBeUndefined();
    expect(localCardGroupOf(linkedWt, localGroups, localRoots, withOverrides)).toBeUndefined();
    expect(remoteCardGroupOf(remoteWt, localGroups, withOverrides)).toBeNull();
    // Without the override, the same cards match the repository-grouped project.
    expect(localCardGroupOf(unregClone, localGroups, localRoots, "repository")).toBe(goatGroup.projectKey);
    expect(localCardGroupOf(linkedWt, localGroups, localRoots, "repository")).toBe(goatGroup.projectKey);
    expect(remoteCardGroupOf(remoteWt, localGroups, "repository")?.projectKey).toBe(goatGroup.projectKey);

    const cards = new Map([["k-clone", unregClone], ["k-wt", linkedWt], ["k-rwt", remoteWt]]);
    const shells = [
      { key: "k-clone", environmentId: GOAT2_ENVIRONMENT_ID, projectId: "goat-extra" },
      { key: "k-wt", environmentId: GOAT2_ENVIRONMENT_ID, projectId: "goat-wt-b" },
      { key: "k-rwt", environmentId: "node-macmini", projectId: "goat-wt-r" },
    ];
    expect(admittedLocalThreadKeysOf(scoped, localGroups, shells, cards, (s) => s.key, withOverrides)).toBeNull();
    const remoteScoped = remoteScopedProjectKeysOf(scoped, localGroups, shells, cards, (s) => s.key, withOverrides);
    expect(remoteScoped?.has("node-macmini:goat-wt-r")).toBe(false);
  });
});
