// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ProjectId, type ContextMenuItem } from "@goat2/contracts";
import type { EnvironmentThreadShell } from "@goat2/client-runtime/state/models";
import type { SidebarProjectSnapshot } from "../sidebarProjectGrouping.ts";
import { setWebLocaleForTest } from "../i18n/index.ts";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";
import { cardShell, type Goat2SidebarCard } from "./cardShell.ts";
import { ThreadSidebarProjectsView } from "./ThreadSidebarProjectsView.tsx";
import type { ThreadGroup } from "@goat2/contracts-rs";
import { DeferredThreadGroupSections } from "../orchestration/lazy.ts";

const mocks = vi.hoisted(() => ({
  showContextMenuFallback: vi.fn<
    (items: ReadonlyArray<ContextMenuItem<string>>, position: { x: number; y: number }) => Promise<string | null>
  >(async () => null),
  targetNewThread: vi.fn(),
  previewCount: 2,
}));

vi.mock("../contextMenuFallback.ts", () => ({
  showContextMenuFallback: mocks.showContextMenuFallback,
}));

vi.mock("../newThreadDraft.ts", () => ({
  targetNewThread: mocks.targetNewThread,
  setNewThreadWorkspace: vi.fn(),
}));

vi.mock("../hooks/useSettings.ts", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../hooks/useSettings.ts")>();
  return {
    ...actual,
    useClientSettings: (selector: (s: { sidebarThreadPreviewCount: number }) => unknown) =>
      selector({ sidebarThreadPreviewCount: mocks.previewCount }),
  };
});

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

function makeCard(id: string, patch: Partial<Goat2SidebarCard> = {}): Goat2SidebarCard {
  return {
    id,
    kind: "user",
    title: `Thread ${id}`,
    projectId: "proj-alpha",
    parent: null,
    engine: {
      providerInstanceId: "codex",
      modelSelection: { instanceId: "codex", model: "gpt-6" },
      runtimeMode: "full-access",
      cwd: "/work/alpha",
    },
    status: "idle",
    needsYou: null,
    latestAnswerExcerpt: "",
    archivedAt: null,
    updatedAt: "2026-12-01T10:00:00.000Z",
    ...patch,
  };
}

function makeProjectGroup(id: string, displayName: string, workspaceRoot: string): SidebarProjectSnapshot {
  return {
    id: ProjectId.make(id),
    environmentId: GOAT2_ENVIRONMENT_ID,
    title: displayName,
    workspaceRoot,
    defaultModelSelection: null,
    scripts: [],
    createdAt: "2026-12-01T00:00:00.000Z",
    updatedAt: "2026-12-01T00:00:00.000Z",
    projectKey: `repo:${id}`,
    displayName,
    groupedProjectCount: 1,
    environmentPresence: "local-only",
    allRemoteMembersAreDesktopLocal: true,
    allRemoteMembersAreWsl: false,
    memberProjects: [],
    memberProjectRefs: [{ environmentId: GOAT2_ENVIRONMENT_ID, projectId: ProjectId.make(id) }],
    remoteEnvironmentLabels: [],
    pinned: false,
    archived: false,
  } as unknown as SidebarProjectSnapshot;
}

const keyOf = (thread: Pick<EnvironmentThreadShell, "environmentId" | "id">) =>
  `${thread.environmentId}::${thread.id}`;

function buildShells(cards: ReadonlyArray<Goat2SidebarCard>) {
  const byId = Object.fromEntries(cards.map((c) => [c.id, c]));
  const shells: EnvironmentThreadShell[] = [];
  const cardByKey = new Map<string, Goat2SidebarCard>();
  for (const card of cards) {
    const shell = cardShell(card, byId);
    if (!shell) throw new Error(`Failed to decode card ${card.id}`);
    shells.push(shell);
    cardByKey.set(keyOf(shell), card);
  }
  return { shells, cardByKey };
}

let cleanups: Array<() => void> = [];

function mount(node: React.ReactElement) {
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  act(() => root.render(node));
  cleanups.push(() => {
    act(() => root.unmount());
    host.remove();
  });
  return {
    host,
    rerender(next: React.ReactElement) {
      act(() => root.render(next));
    },
  };
}

beforeEach(() => {
  cleanups = [];
  mocks.previewCount = 2;
  mocks.showContextMenuFallback.mockReset().mockResolvedValue(null);
  mocks.targetNewThread.mockReset();
  window.localStorage.clear();
  setWebLocaleForTest("en");
});

afterEach(() => {
  for (const fn of cleanups.splice(0).reverse()) fn();
  window.localStorage.clear();
  setWebLocaleForTest(null);
  document.body.innerHTML = "";
  vi.restoreAllMocks();
});

describe("ThreadSidebarProjectsView", () => {
  it("always surfaces running and needs-you threads when collapsed or beyond previewCount without duplicates", () => {
    const cards = [
      makeCard("idle-newest", { title: "Idle newest", updatedAt: "2026-12-01T15:00:00.000Z" }),
      makeCard("idle-second", { title: "Idle second", updatedAt: "2026-12-01T14:00:00.000Z" }),
      makeCard("idle-third", { title: "Idle third", updatedAt: "2026-12-01T13:00:00.000Z" }),
      makeCard("running-older", { title: "Running older", status: "running", updatedAt: "2026-12-01T12:00:00.000Z" }),
      makeCard("needs-older", {
        title: "Needs approval older",
        status: "needs_you",
        needsYou: { kind: "approval", summary: "Run build" },
        updatedAt: "2026-12-01T11:00:00.000Z",
      }),
    ];
    const { shells, cardByKey } = buildShells(cards);
    const groups = [makeProjectGroup("proj-alpha", "Alpha Repo", "/work/alpha")];

    const { host } = mount(
      createElement(ThreadSidebarProjectsView, {
        roots: shells,
        pinnedRows: [],
        projectGroups: groups,
        scopedKeys: null,
        cardByKey,
        activeRootKey: null,
        sidebarThreadSortOrder: "updated_at",
        nowMs: Date.parse("2026-12-01T16:00:00.000Z"),
        keyOf,
        sectionOf: () => "settled" as const,
        renderRow: (t) => createElement("li", { key: keyOf(t), "data-row-id": t.id }, t.title),
      }),
    );

    // Expanded with previewCount=2: urgent rows pinned at TOP, followed by first 2 idle (no duplicates), hiddenCount=1 (idle-third).
    const rowIds = () => [...host.querySelectorAll<HTMLElement>("[data-row-id]")].map((el) => el.dataset.rowId);
    expect(rowIds()).toEqual(["running-older", "needs-older", "idle-newest", "idle-second"]);
    expect(host.querySelector('[data-project-show-more="repo:proj-alpha"]')?.textContent).toBe("Show 1 more");
    // Attention dot is hidden while the project is expanded.
    expect(host.querySelector('[data-project-attention-dot="repo:proj-alpha"]')).toBeNull();

    // Collapsing Alpha Repo hides idle threads, KEEPS urgent rows visible, and shows a trailing attention dot.
    const toggleBtn = host.querySelector<HTMLButtonElement>('[data-project-group-toggle="repo:proj-alpha"]');
    expect(toggleBtn?.getAttribute("aria-expanded")).toBe("true");
    act(() => toggleBtn?.click());
    expect(toggleBtn?.getAttribute("aria-expanded")).toBe("false");
    expect(rowIds()).toEqual(["running-older", "needs-older"]);
    expect(host.querySelector('[data-project-attention-dot="repo:proj-alpha"]')).not.toBeNull();
  });

  it("folds snoozed threads into a single 'Snoozed · N' row at the bottom instead of dumping them into project buckets", () => {
    const cards = [
      makeCard("active-1", { title: "Active alpha", updatedAt: "2026-12-01T12:00:00.000Z" }),
      makeCard("snoozed-1", {
        title: "Snoozed task 1",
        snoozedUntil: "2026-12-02T09:00:00.000Z",
        updatedAt: "2026-12-01T11:00:00.000Z",
      }),
      makeCard("snoozed-2", {
        title: "Snoozed task 2",
        snoozedUntil: "2026-12-02T12:00:00.000Z",
        updatedAt: "2026-12-01T10:00:00.000Z",
      }),
    ];
    const { shells, cardByKey } = buildShells(cards);
    const groups = [makeProjectGroup("proj-alpha", "Alpha Repo", "/work/alpha")];
    const onSnoozedOpenChange = vi.fn();

    const makeProps = (snoozedOpen: boolean) => ({
      roots: shells,
      pinnedRows: [],
      snoozedOpen,
      onSnoozedOpenChange,
      projectGroups: groups,
      scopedKeys: null,
      cardByKey,
      activeRootKey: null,
      sidebarThreadSortOrder: "updated_at" as const,
      nowMs: Date.parse("2026-12-01T16:00:00.000Z"),
      keyOf,
      sectionOf: (t: EnvironmentThreadShell) => (t.id.startsWith("snoozed") ? ("snoozed" as const) : ("settled" as const)),
      renderRow: (t: EnvironmentThreadShell, section: string) =>
        createElement("li", { key: keyOf(t), "data-row-id": t.id, "data-row-section": section }, t.title),
    });

    const { host, rerender } = mount(createElement(ThreadSidebarProjectsView, makeProps(false)));

    // Project group only lists active-1; snoozed threads are folded into Snoozed · 2.
    const alphaGroup = host.querySelector('[data-project-group="repo:proj-alpha"]');
    expect(alphaGroup?.textContent).toContain("Active alpha");
    expect(alphaGroup?.textContent).not.toContain("Snoozed task 1");
    expect(alphaGroup?.textContent).not.toContain("Snoozed task 2");

    const snoozedToggle = host.querySelector<HTMLButtonElement>("[data-projects-snoozed-toggle]");
    expect(snoozedToggle).not.toBeNull();
    expect(snoozedToggle?.textContent).toContain("Snoozed · 2");
    expect(snoozedToggle?.getAttribute("aria-expanded")).toBe("false");
    expect(host.querySelector('[data-row-id="snoozed-1"]')).toBeNull();

    act(() => snoozedToggle?.click());
    expect(onSnoozedOpenChange).toHaveBeenCalledWith(true);

    rerender(createElement(ThreadSidebarProjectsView, makeProps(true)));
    expect(host.querySelector('[data-projects-snoozed-toggle]')?.getAttribute("aria-expanded")).toBe("true");
    expect(host.querySelector('[data-row-id="snoozed-1"]')?.getAttribute("data-row-section")).toBe("snoozed");
    expect(host.querySelector('[data-row-id="snoozed-2"]')?.getAttribute("data-row-section")).toBe("snoozed");

    // Korean locale shows natural "다시 알림 · 2".
    act(() => setWebLocaleForTest("ko"));
    expect(host.querySelector("[data-projects-snoozed-toggle]")?.textContent).toContain("다시 알림 · 2");
  });

  it("renders sibling '+' new thread and overflow buttons (zero nested buttons) and executes all project menu actions", async () => {
    const cards = [makeCard("t1", { title: "Work item" })];
    const { shells, cardByKey } = buildShells(cards);
    const groups = [makeProjectGroup("proj-alpha", "Alpha Repo", "/work/alpha")];
    const onNewThreadInProject = vi.fn();
    const onOpenProjectSettings = vi.fn();
    const onSetScopeKeys = vi.fn();
    const writeText = vi.fn(async () => undefined);
    Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText } });

    const { host } = mount(
      createElement(ThreadSidebarProjectsView, {
        roots: shells,
        pinnedRows: [],
        projectGroups: groups,
        scopedKeys: null,
        activeScopeKeys: [],
        cardByKey,
        activeRootKey: null,
        sidebarThreadSortOrder: "updated_at",
        keyOf,
        sectionOf: () => "settled" as const,
        renderRow: (t) => createElement("li", { key: keyOf(t) }, t.title),
        onNewThreadInProject,
        onOpenProjectSettings,
        onSetScopeKeys,
      }),
    );

    // Verify ZERO nested <button> inside <button>.
    expect(host.querySelectorAll("button button").length).toBe(0);

    // Click "+" button: targets project and invokes onNewThreadInProject.
    const plusBtn = host.querySelector<HTMLButtonElement>('[data-project-new-thread="repo:proj-alpha"]');
    expect(plusBtn?.getAttribute("aria-label")).toBe("New thread in Alpha Repo");
    act(() => plusBtn?.click());
    expect(mocks.targetNewThread).toHaveBeenCalledWith(
      { environmentId: GOAT2_ENVIRONMENT_ID, projectId: ProjectId.make("proj-alpha") },
      "repo:proj-alpha",
    );
    expect(onNewThreadInProject).toHaveBeenCalledWith("proj-alpha", "repo:proj-alpha");

    // Click overflow "⋯" -> Filter by project.
    const overflowBtn = host.querySelector<HTMLButtonElement>('[data-project-overflow="repo:proj-alpha"]');
    expect(overflowBtn?.getAttribute("aria-label")).toBe("More actions for Alpha Repo");

    mocks.showContextMenuFallback.mockResolvedValueOnce("toggle-filter");
    await act(async () => {
      overflowBtn?.click();
      await Promise.resolve();
    });
    expect(mocks.showContextMenuFallback).toHaveBeenCalledWith(
      [
        { id: "new-thread", label: "New thread in project" },
        { id: "toggle-filter", label: "Filter by project" },
        { id: "project-settings", label: "Project settings" },
        { id: "copy-path", label: "Copy path" },
      ],
      expect.any(Object),
    );
    expect(onSetScopeKeys).toHaveBeenCalledWith(["repo:proj-alpha"]);

    // Click overflow "⋯" -> Project settings.
    mocks.showContextMenuFallback.mockResolvedValueOnce("project-settings");
    await act(async () => {
      overflowBtn?.click();
      await Promise.resolve();
    });
    expect(onOpenProjectSettings).toHaveBeenCalledWith("proj-alpha");

    // Click overflow "⋯" -> Copy path.
    mocks.showContextMenuFallback.mockResolvedValueOnce("copy-path");
    await act(async () => {
      overflowBtn?.click();
      await Promise.resolve();
    });
    expect(writeText).toHaveBeenCalledWith("/work/alpha");
  });

  it("renders empty state with explicit Add project CTA and footer Add project button when non-empty", () => {
    const onAddProject = vi.fn();
    const { host, rerender } = mount(
      createElement(ThreadSidebarProjectsView, {
        roots: [],
        pinnedRows: [],
        projectGroups: [],
        scopedKeys: null,
        cardByKey: new Map(),
        activeRootKey: null,
        sidebarThreadSortOrder: "updated_at",
        keyOf,
        sectionOf: () => "settled" as const,
        renderRow: () => null,
        onAddProject,
      }),
    );

    const emptyAdd = host.querySelector<HTMLButtonElement>("[data-projects-empty-add]");
    expect(emptyAdd).not.toBeNull();
    expect(emptyAdd?.textContent).toContain("Add project");
    act(() => emptyAdd?.click());
    expect(onAddProject).toHaveBeenCalledTimes(1);

    const groups = [makeProjectGroup("proj-alpha", "Alpha Repo", "/work/alpha")];
    rerender(
      createElement(ThreadSidebarProjectsView, {
        roots: [],
        pinnedRows: [],
        projectGroups: groups,
        scopedKeys: null,
        cardByKey: new Map(),
        activeRootKey: null,
        sidebarThreadSortOrder: "updated_at",
        keyOf,
        sectionOf: () => "settled" as const,
        renderRow: () => null,
        onAddProject,
      }),
    );

    const footerAdd = host.querySelector<HTMLButtonElement>("[data-projects-footer-add]");
    expect(footerAdd).not.toBeNull();
    expect(footerAdd?.textContent).toContain("Add project");
    act(() => footerAdd?.click());
    expect(onAddProject).toHaveBeenCalledTimes(2);
  });
});

describe("ThreadSidebarProjectsView threads on other machines (lane goat2_remote_workspace_identity)", () => {
  // A lane launched on cc-13 into the goat2 project's managed worktree: the card carries the machine and its workspace,
  // no projectId (projects are per host), as thread.read shows for the fleet's remote lanes.
  const remote = (id: string, root: string, machine = { nodeId: "node-cc13", name: "cc-13" }) =>
    makeCard(id, {
      title: `Remote ${id}`,
      projectId: null,
      machine,
      engine: { providerInstanceId: "codex", modelSelection: { instanceId: "codex", model: "gpt-6" }, runtimeMode: "full-access", cwd: root },
      workspace: { mode: "worktree", root, worktreePath: `/home/ubuntu/.goat2/worktrees/alpha/${id}-1f60`, branch: `goat2_${id}`, baseRef: "goat2", managed: true, preparation: "ready" } as NonNullable<Goat2SidebarCard["workspace"]>,
    });
  const render = (cards: Goat2SidebarCard[], groups: SidebarProjectSnapshot[]) => {
    mocks.previewCount = 10;
    const { shells, cardByKey } = buildShells(cards);
    return mount(
      createElement(ThreadSidebarProjectsView, {
        roots: shells,
        pinnedRows: [],
        projectGroups: groups,
        scopedKeys: null,
        cardByKey,
        activeRootKey: null,
        sidebarThreadSortOrder: "updated_at",
        nowMs: Date.parse("2026-12-01T16:00:00.000Z"),
        keyOf,
        sectionOf: () => "settled" as const,
        renderRow: (t) => createElement("li", { key: keyOf(t), "data-row-id": t.id }, t.title),
      }),
    ).host;
  };
  const rowsOf = (host: HTMLElement, groupKey: string) =>
    [...host.querySelectorAll<HTMLElement>(`[data-project-group="${groupKey}"] [data-row-id]`)].map((el) => el.dataset.rowId);

  it("lists a remote lane under the project here whose folder its repository has, beside the local threads", () => {
    const host = render(
      [
        makeCard("local-1"),
        remote("lane-a", "/home/ubuntu/Developer/alpha"),
        remote("lane-b", "/home/lidge/alpha/", { nodeId: "node-lidge", name: "lidge" }),
        // A lane started inside another lane's managed worktree: its root is that worktree.
        remote("lane-c", "/home/ubuntu/.goat2/worktrees/alpha/goat2_parent_lane-c130a847"),
      ],
      [makeProjectGroup("proj-alpha", "Alpha Repo", "/work/alpha"), makeProjectGroup("proj-beta", "Beta", "/work/beta")],
    );
    expect(rowsOf(host, "repo:proj-alpha").sort()).toEqual(["lane-a", "lane-b", "lane-c", "local-1"]);
    // No separate folder bucket for the remote repository.
    expect(host.querySelector('[data-project-group^="folder:"]')).toBeNull();
  });

  it("keeps a remote lane in its own folder when no project here, or more than one, has that folder", () => {
    const host = render(
      [remote("lane-a", "/home/ubuntu/Developer/gamma"), remote("lane-b", "/home/ubuntu/Developer/alpha")],
      [makeProjectGroup("proj-alpha", "Alpha Repo", "/work/alpha"), makeProjectGroup("proj-alpha-2", "Alpha fork", "/forks/alpha")],
    );
    expect(rowsOf(host, "repo:proj-alpha")).toEqual([]);
    expect(rowsOf(host, "repo:proj-alpha-2")).toEqual([]);
    expect(rowsOf(host, "folder:@node-cc13:/home/ubuntu/Developer/gamma")).toEqual(["lane-a"]);
    expect(rowsOf(host, "folder:@node-cc13:/home/ubuntu/Developer/alpha")).toEqual(["lane-b"]);
    // A bucket of another machine's threads names that machine.
    expect(host.querySelector('[data-project-machine="folder:@node-cc13:/home/ubuntu/Developer/gamma"]')?.textContent).toBe("cc-13");
  });

  // Owner report 2026-12-05: the desktop project list showed every lane worktree folder, "goat2" twice and the home
  // folders as projects. GOAT 1 counts a linked worktree as its main checkout (AgentSessionScanner.ts:213-250 @
  // 916b5ccc1b2) and keeps threads outside every project in Scratch, "No project" (projectGrouping.ts:434-435).
  it("files a project-less thread here under the project that holds its main checkout", () => {
    const host = render(
      [
        makeCard("held", {
          projectId: null,
          engine: { providerInstanceId: "codex", modelSelection: { instanceId: "codex", model: "gpt-6" }, runtimeMode: "full-access", cwd: "/data/worktrees/alpha/lane-1" },
          checkout: { mainRoot: "/work/alpha" },
        }),
      ],
      [makeProjectGroup("proj-alpha", "Alpha Repo", "/work/alpha")],
    );
    expect(rowsOf(host, "repo:proj-alpha")).toEqual(["held"]);
    expect(host.querySelector('[data-project-group^="folder:"]')).toBeNull();
  });
  it("lists one goat2 per machine, named by machine, no worktree or home folder, and one No project", () => {
    const worktreeCard = (id: string, cwd: string, mainRoot: string | null, machine?: { nodeId: string; name: string }) =>
      makeCard(id, {
        projectId: null,
        ...(machine ? { machine } : {}),
        engine: { providerInstanceId: "codex", modelSelection: { instanceId: "codex", model: "gpt-6" }, runtimeMode: "full-access", cwd },
        checkout: mainRoot === null ? {} : { mainRoot },
      });
    const cursor = { nodeId: "node-cursor", name: "cursor" };
    const lidge = { nodeId: "node-lidge", name: "lidge" };
    const host = render(
      [
        // This machine: goat2 is not a registered project here.
        worktreeCard("here-lane", "/Users/jun/Developer/goat2", "/Users/jun/Developer/goat2"),
        worktreeCard("here-sub", "/Users/jun/.goat2/worktrees/goat2/goat2_ts_web_perf-eee79b306c192e5d", "/Users/jun/Developer/goat2"),
        worktreeCard("here-home", "/Users/jun", null),
        worktreeCard("here-codex", "/Users/jun/.codex", null),
        // Two lane machines.
        worktreeCard("cursor-sub-1", "/home/ubuntu/.goat2/worktrees/goat2/goat2_w3_cua_perf_recla-f81377ba265f611b", "/home/ubuntu/Developer/goat2", cursor),
        worktreeCard("cursor-sub-2", "/home/ubuntu/.goat2/worktrees/goat2_pr_host_methods-dd2b66e99e26503b/goat-b1ec2e04-410491561dc6e598", "/home/ubuntu/Developer/goat2", cursor),
        worktreeCard("cursor-home", "/home/ubuntu", null, cursor),
        worktreeCard("lidge-sub", "/home/ubuntu/.goat2/worktrees/goat2/goat2_pen_device_refuse-12d77c9cbd9ff855", "/home/ubuntu/Developer/goat2", lidge),
        // A machine whose host does not report checkouts yet: its home folder is still No project.
        makeCard("old-host-home", { projectId: null, machine: lidge, engine: { providerInstanceId: "codex", modelSelection: { instanceId: "codex", model: "gpt-6" }, runtimeMode: "full-access", cwd: "/home/ubuntu" } }),
      ],
      [],
    );
    const groups = [...host.querySelectorAll<HTMLElement>("[data-project-group]")].map((group) => {
      const key = group.dataset.projectGroup!;
      const name = group.querySelector("[data-project-group-toggle] span.truncate")?.textContent ?? "";
      const machine = group.querySelector("[data-project-machine]")?.textContent ?? null;
      return { name, machine, rows: rowsOf(host, key).sort() };
    });
    expect(groups).toEqual([
      { name: "goat2", machine: null, rows: ["here-lane", "here-sub"] },
      { name: "goat2", machine: "cursor", rows: ["cursor-sub-1", "cursor-sub-2"] },
      { name: "goat2", machine: "lidge", rows: ["lidge-sub"] },
      { name: "No project", machine: null, rows: ["cursor-home", "here-codex", "here-home", "old-host-home"] },
    ]);
  });

  // Audit P1-5 (AUDIT-SAME-PEN-UNIFIED-UX): the Projects view listed "goat cc-01" twice, one row for a card whose host
  // reported its main checkout and one for a card from before it did (its folder is a worktree), though both name the
  // same repository. GOAT 1 groups a machine's folders by repository (projectGrouping.ts:120-167 @916b5ccc1b2).
  describe("folder buckets of one machine", () => {
    const cc01 = { nodeId: "node-cc01", name: "cc-01" };
    const folderCard = (id: string, cwd: string, options: { mainRoot?: string | null; repositoryKey?: string; machine?: { nodeId: string; name: string } } = {}) =>
      makeCard(id, {
        projectId: null,
        machine: options.machine ?? cc01,
        engine: { providerInstanceId: "codex", modelSelection: { instanceId: "codex", model: "gpt-6" }, runtimeMode: "full-access", cwd },
        ...(options.mainRoot === undefined ? {} : { checkout: options.mainRoot === null ? {} : { mainRoot: options.mainRoot } }),
        ...(options.repositoryKey ? { repositoryKey: options.repositoryKey } : {}),
      });
    const groupsOf = (host: HTMLElement) =>
      [...host.querySelectorAll<HTMLElement>("[data-project-group]")].map((group) => ({
        key: group.dataset.projectGroup!,
        name: group.querySelector("[data-project-group-toggle] span.truncate")?.textContent ?? "",
        path: group.querySelector("[data-project-path]")?.textContent ?? null,
        machine: group.querySelector("[data-project-machine]")?.textContent ?? null,
        rows: rowsOf(host, group.dataset.projectGroup!).sort(),
      }));

    it("lists one row for cards of one repository, with or without the checkout their host reported", () => {
      const host = render(
        [
          folderCard("main", "/home/ubuntu/Developer/goat", { mainRoot: "/home/ubuntu/Developer/goat", repositoryKey: "github.com/lidge-jun/goat" }),
          folderCard("older", "/home/ubuntu/.goat2/worktrees/goat/goat_lane-1a2b", { repositoryKey: "github.com/lidge-jun/goat" }),
          folderCard("clone", "/srv/checkouts/goat", { mainRoot: "/srv/checkouts/goat", repositoryKey: "github.com/lidge-jun/goat" }),
          // The same folder before its host knew the repository key.
          folderCard("unkeyed", "/home/ubuntu/Developer/goat", { mainRoot: "/home/ubuntu/Developer/goat" }),
        ],
        [],
      );
      expect(groupsOf(host)).toEqual([
        { key: "folder:@node-cc01:repo:github.com/lidge-jun/goat", name: "goat", path: null, machine: "cc-01", rows: ["clone", "main", "older", "unkeyed"] },
      ]);
    });

    it("names the parent folders of two repositories of one machine that share a folder name", () => {
      const host = render(
        [
          folderCard("ours", "/home/ubuntu/Developer/goat", { mainRoot: "/home/ubuntu/Developer/goat", repositoryKey: "github.com/lidge-jun/goat" }),
          folderCard("fork", "/home/ubuntu/forks/goat", { mainRoot: "/home/ubuntu/forks/goat", repositoryKey: "github.com/someone/goat" }),
          // Another machine's goat keeps its plain name: the machine tells it apart.
          folderCard("lidge", "/home/ubuntu/Developer/goat", { mainRoot: "/home/ubuntu/Developer/goat", repositoryKey: "github.com/lidge-jun/goat", machine: { nodeId: "node-lidge", name: "lidge" } }),
        ],
        [],
      );
      expect(groupsOf(host)).toEqual([
        { key: "folder:@node-cc01:repo:github.com/lidge-jun/goat", name: "goat", path: "Developer", machine: "cc-01", rows: ["ours"] },
        { key: "folder:@node-cc01:repo:github.com/someone/goat", name: "goat", path: "forks", machine: "cc-01", rows: ["fork"] },
        { key: "folder:@node-lidge:repo:github.com/lidge-jun/goat", name: "goat", path: null, machine: "lidge", rows: ["lidge"] },
      ]);
    });

    it("collapses the merged row, keeps it collapsed across a remount, and Expand all opens it", () => {
      const cards = [
        folderCard("main", "/home/ubuntu/Developer/goat", { mainRoot: "/home/ubuntu/Developer/goat", repositoryKey: "github.com/lidge-jun/goat" }),
        folderCard("older", "/home/ubuntu/.goat2/worktrees/goat/goat_lane-1a2b", { repositoryKey: "github.com/lidge-jun/goat" }),
        folderCard("other", "/home/ubuntu/Developer/beta", { mainRoot: "/home/ubuntu/Developer/beta" }),
      ];
      const merged = "folder:@node-cc01:repo:github.com/lidge-jun/goat";
      const first = render(cards, []);
      act(() => first.querySelector<HTMLButtonElement>(`[data-project-group-toggle="${merged}"]`)!.click());
      expect(rowsOf(first, merged)).toEqual([]);
      expect(JSON.parse(window.localStorage.getItem("goat2:sidebar:collapsed-projects") ?? "[]")).toEqual([merged]);
      for (const fn of cleanups.splice(0).reverse()) fn();

      const again = render(cards, []);
      expect(again.querySelector(`[data-project-group-toggle="${merged}"]`)?.getAttribute("aria-expanded")).toBe("false");
      act(() => again.querySelector<HTMLButtonElement>('[data-projects-toggle-all="collapse"]')!.click());
      act(() => again.querySelector<HTMLButtonElement>('[data-projects-toggle-all="expand"]')!.click());
      expect(rowsOf(again, merged).sort()).toEqual(["main", "older"]);
      expect(window.localStorage.getItem("goat2:sidebar:collapsed-projects")).toBeNull();
    });

    it("keeps a folder collapsed under its earlier key once its bucket merges by repository, until it is opened", () => {
      const legacy = "folder:@node-cc01:/home/ubuntu/Developer/goat";
      window.localStorage.setItem("goat2:sidebar:collapsed-projects", JSON.stringify([legacy]));
      const merged = "folder:@node-cc01:repo:github.com/lidge-jun/goat";
      const host = render(
        [
          folderCard("main", "/home/ubuntu/Developer/goat", { mainRoot: "/home/ubuntu/Developer/goat", repositoryKey: "github.com/lidge-jun/goat" }),
          folderCard("older", "/home/ubuntu/.goat2/worktrees/goat/goat_lane-1a2b", { repositoryKey: "github.com/lidge-jun/goat" }),
        ],
        [],
      );
      const toggle = () => host.querySelector<HTMLButtonElement>(`[data-project-group-toggle="${merged}"]`)!;
      expect(toggle().getAttribute("aria-expanded")).toBe("false");
      act(() => toggle().click());
      expect(toggle().getAttribute("aria-expanded")).toBe("true");
      expect(window.localStorage.getItem("goat2:sidebar:collapsed-projects")).toBeNull();
    });
  });
});


// Owner rule 2026-12-05: a project's Show more lasts while the project stays open and across new threads, and
// collapsing the project resets it. GOAT 1 keeps it (LegacySidebar.tsx:1382,1391 collapse a project without touching
// expandedThreadListsByProject, 3518 @916b5ccc1b2); the owner's rule wins here.
describe("ThreadSidebarProjectsView Show more across a collapse", () => {
  const idleCards = (count: number) =>
    Array.from({ length: count }, (_, k) =>
      makeCard(`idle-${k + 1}`, { title: `Idle ${k + 1}`, updatedAt: new Date(Date.parse("2026-12-01T15:00:00.000Z") - k * 60_000).toISOString() }),
    );
  const view = (count: number) => {
    const { shells, cardByKey } = buildShells(idleCards(count));
    return createElement(ThreadSidebarProjectsView, {
      roots: shells,
      pinnedRows: [],
      projectGroups: [makeProjectGroup("proj-alpha", "Alpha Repo", "/work/alpha")],
      scopedKeys: null,
      cardByKey,
      activeRootKey: null,
      sidebarThreadSortOrder: "updated_at",
      nowMs: Date.parse("2026-12-01T16:00:00.000Z"),
      keyOf,
      sectionOf: () => "settled" as const,
      renderRow: (t) => createElement("li", { key: keyOf(t), "data-row-id": t.id }, t.title),
    });
  };
  const rowCount = (host: HTMLElement) => host.querySelectorAll("[data-row-id]").length;
  const showMore = (host: HTMLElement) => host.querySelector<HTMLButtonElement>('[data-project-show-more="repo:proj-alpha"]');
  const showLess = (host: HTMLElement) => host.querySelector<HTMLButtonElement>('[data-project-show-less="repo:proj-alpha"]');
  const toggle = (host: HTMLElement) => host.querySelector<HTMLButtonElement>('[data-project-group-toggle="repo:proj-alpha"]');

  it("a project opened again after a collapse lists its preview again", () => {
    const { host } = mount(view(5));
    expect(rowCount(host)).toBe(2);
    act(() => showMore(host)?.click());
    expect(rowCount(host)).toBe(5);
    expect(showLess(host)).not.toBeNull();

    act(() => toggle(host)?.click());
    expect(toggle(host)?.getAttribute("aria-expanded")).toBe("false");
    act(() => toggle(host)?.click());
    expect(toggle(host)?.getAttribute("aria-expanded")).toBe("true");
    expect(rowCount(host)).toBe(2);
    expect(showMore(host)?.textContent).toBe("Show 3 more");
  });

  it("a project shown in full stays in full when a new thread arrives", () => {
    const { host, rerender } = mount(view(5));
    act(() => showMore(host)?.click());
    expect(rowCount(host)).toBe(5);
    rerender(view(6));
    expect(rowCount(host)).toBe(6);
    expect(showLess(host)).not.toBeNull();
  });
});

describe("ThreadSidebarProjectsView pinned thread isolation", () => {
  it("keeps running, needs-you, and unread pinned threads inside Pinned and out of collapsed project folders", () => {
    const cards = [
      makeCard("pin-running", {
        title: "Pinned running",
        status: "running",
        pinnedAt: "2026-12-01T10:00:00.000Z",
        pinOrderKey: "a0",
        updatedAt: "2026-12-01T15:00:00.000Z",
      }),
      makeCard("pin-needs-you", {
        title: "Pinned needs you",
        status: "needs_you",
        needsYou: { kind: "approval", summary: "Approve build" },
        pinnedAt: "2026-12-01T10:01:00.000Z",
        pinOrderKey: "a1",
        updatedAt: "2026-12-01T14:30:00.000Z",
      }),
      makeCard("pin-unread", {
        title: "Pinned unread",
        status: "idle",
        unread: true,
        latestAnswerExcerpt: "Done",
        pinnedAt: "2026-12-01T10:02:00.000Z",
        pinOrderKey: "a2",
        updatedAt: "2026-12-01T14:00:00.000Z",
      }),
      makeCard("unpinned-idle", {
        title: "Unpinned idle",
        status: "idle",
        updatedAt: "2026-12-01T12:00:00.000Z",
      }),
    ];
    const { shells, cardByKey } = buildShells(cards);
    const groups = [makeProjectGroup("proj-alpha", "Alpha Repo", "/work/alpha")];

    // Simulate priority winning over pinned (caller passes empty pinnedRows because section === "priority").
    const { host } = mount(
      createElement(ThreadSidebarProjectsView, {
        roots: shells,
        pinnedRows: [],
        urgentKeys: new Set(shells.slice(0, 2).map(keyOf)),
        projectGroups: groups,
        scopedKeys: null,
        cardByKey,
        activeRootKey: null,
        sidebarThreadSortOrder: "updated_at",
        nowMs: Date.parse("2026-12-01T16:00:00.000Z"),
        keyOf,
        sectionOf: (t) => (t.id.startsWith("pin-") ? "priority" : "settled"),
        renderRow: (t, section) =>
          createElement("li", { key: keyOf(t), "data-row-id": t.id, "data-row-section": section }, t.title),
      }),
    );

    // All three pinned threads must render in the top Pinned section, never inside the project bucket.
    const alphaGroup = host.querySelector('[data-project-group="repo:proj-alpha"]');
    expect(alphaGroup).not.toBeNull();
    expect(alphaGroup?.querySelector('[data-row-id="pin-running"]')).toBeNull();
    expect(alphaGroup?.querySelector('[data-row-id="pin-needs-you"]')).toBeNull();
    expect(alphaGroup?.querySelector('[data-row-id="pin-unread"]')).toBeNull();
    expect(alphaGroup?.querySelector('[data-row-id="unpinned-idle"]')).not.toBeNull();

    // Pinned section renders all three pinned rows with section="pinned".
    expect(host.querySelector('[data-testid="sidebar-pinned-header"]')).not.toBeNull();
    expect(host.querySelector('[data-row-id="pin-running"]')?.getAttribute("data-row-section")).toBe("pinned");
    expect(host.querySelector('[data-row-id="pin-needs-you"]')?.getAttribute("data-row-section")).toBe("pinned");
    expect(host.querySelector('[data-row-id="pin-unread"]')?.getAttribute("data-row-section")).toBe("pinned");

    // Collapsing Alpha Repo must NOT burst out any pinned running/needs-you thread or show an attention dot for them.
    const toggleBtn = host.querySelector<HTMLButtonElement>('[data-project-group-toggle="repo:proj-alpha"]');
    act(() => toggleBtn?.click());
    expect(toggleBtn?.getAttribute("aria-expanded")).toBe("false");
    expect(alphaGroup?.querySelectorAll("[data-row-id]").length).toBe(0);
    expect(host.querySelector('[data-project-attention-dot="repo:proj-alpha"]')).toBeNull();
  });

  it("merges priority-ranked pinned roots with settled pinnedRows in pinOrderKey order", () => {
    const cards = [
      makeCard("pin-first", {
        title: "Pinned first (running)",
        status: "running",
        pinnedAt: "2026-12-01T10:00:00.000Z",
        pinOrderKey: "a0",
        updatedAt: "2026-12-01T15:00:00.000Z",
      }),
      makeCard("pin-second", {
        title: "Pinned second (settled)",
        status: "idle",
        pinnedAt: "2026-12-01T10:01:00.000Z",
        pinOrderKey: "a1",
        updatedAt: "2026-12-01T14:00:00.000Z",
      }),
    ];
    const { shells, cardByKey } = buildShells(cards);
    const groups = [makeProjectGroup("proj-alpha", "Alpha Repo", "/work/alpha")];

    // Caller passes only the settled pin ("a1") in pinnedRows; the running pin ("a0") arrives via roots.
    const { host } = mount(
      createElement(ThreadSidebarProjectsView, {
        roots: shells,
        pinnedRows: [shells[1]!],
        projectGroups: groups,
        scopedKeys: null,
        cardByKey,
        activeRootKey: null,
        sidebarThreadSortOrder: "updated_at",
        nowMs: Date.parse("2026-12-01T16:00:00.000Z"),
        keyOf,
        sectionOf: (t) => (t.id === "pin-first" ? "priority" : "pinned"),
        renderRow: (t, section) =>
          createElement("li", { key: keyOf(t), "data-row-id": t.id, "data-row-section": section }, t.title),
      }),
    );

    const pinnedIds = [...host.querySelectorAll<HTMLElement>('[data-row-section="pinned"]')].map(
      (el) => el.dataset.rowId,
    );
    expect(pinnedIds).toEqual(["pin-first", "pin-second"]);
  });
});

describe("ThreadSidebarProjectsView Collapse all / Expand all", () => {
  it("collapses every visible project with one control, flips it to Expand all, and keeps it after a reload", () => {
    const cards = [
      makeCard("alpha-idle", { title: "Alpha idle" }),
      makeCard("alpha-running", { title: "Alpha running", status: "running" }),
      makeCard("beta-idle", { title: "Beta idle", projectId: "proj-beta" }),
    ];
    const { shells, cardByKey } = buildShells(cards);
    const groups = [
      makeProjectGroup("proj-alpha", "Alpha Repo", "/work/alpha"),
      makeProjectGroup("proj-beta", "Beta Repo", "/work/beta"),
    ];
    const props = {
      roots: shells,
      pinnedRows: [],
      projectGroups: groups,
      scopedKeys: null,
      cardByKey,
      activeRootKey: null,
      sidebarThreadSortOrder: "updated_at" as const,
      nowMs: Date.parse("2026-12-01T16:00:00.000Z"),
      keyOf,
      sectionOf: () => "settled" as const,
      renderRow: (t: EnvironmentThreadShell) => createElement("li", { key: keyOf(t), "data-row-id": t.id }, t.title),
    };
    const { host } = mount(createElement(ThreadSidebarProjectsView, props));
    const toggleAll = () => host.querySelector<HTMLButtonElement>("[data-projects-toggle-all]");
    const expandedOf = (key: string) =>
      host.querySelector(`[data-project-group-toggle="${key}"]`)?.getAttribute("aria-expanded");
    const rowIds = () => [...host.querySelectorAll<HTMLElement>("[data-row-id]")].map((el) => el.dataset.rowId);

    expect(toggleAll()?.getAttribute("aria-label")).toBe("Collapse all");
    expect(toggleAll()?.dataset.projectsToggleAll).toBe("collapse");

    // One open project is enough for Collapse all; it folds every visible project, the running thread still peeks.
    act(() => host.querySelector<HTMLButtonElement>('[data-project-group-toggle="repo:proj-beta"]')?.click());
    expect(toggleAll()?.getAttribute("aria-label")).toBe("Collapse all");
    act(() => toggleAll()?.click());
    expect(expandedOf("repo:proj-alpha")).toBe("false");
    expect(expandedOf("repo:proj-beta")).toBe("false");
    expect(rowIds()).toEqual(["alpha-running"]);
    expect(toggleAll()?.getAttribute("aria-label")).toBe("Expand all");
    expect(toggleAll()?.dataset.projectsToggleAll).toBe("expand");
    expect(JSON.parse(window.localStorage.getItem("goat2:sidebar:collapsed-projects") ?? "[]").toSorted()).toEqual([
      "repo:proj-alpha",
      "repo:proj-beta",
    ]);

    // A reload reads the stored state back: everything folded, the control still offers Expand all.
    for (const fn of cleanups.splice(0).reverse()) fn();
    const reloaded = mount(createElement(ThreadSidebarProjectsView, props));
    const reloadedToggle = () => reloaded.host.querySelector<HTMLButtonElement>("[data-projects-toggle-all]");
    expect(reloadedToggle()?.getAttribute("aria-label")).toBe("Expand all");
    act(() => reloadedToggle()?.click());
    expect(
      [...reloaded.host.querySelectorAll("[data-project-group-toggle]")].map((el) => el.getAttribute("aria-expanded")),
    ).toEqual(["true", "true"]);
    expect(reloadedToggle()?.getAttribute("aria-label")).toBe("Collapse all");
    expect(window.localStorage.getItem("goat2:sidebar:collapsed-projects")).toBeNull();
  });

  it("leaves projects outside the current filter as they were and hides the control below two projects", () => {
    window.localStorage.setItem("goat2:sidebar:collapsed-projects", JSON.stringify(["repo:proj-gamma"]));
    const cards = [
      makeCard("alpha-idle", { title: "Alpha idle" }),
      makeCard("beta-idle", { title: "Beta idle", projectId: "proj-beta" }),
    ];
    const { shells, cardByKey } = buildShells(cards);
    const groups = [
      makeProjectGroup("proj-alpha", "Alpha Repo", "/work/alpha"),
      makeProjectGroup("proj-beta", "Beta Repo", "/work/beta"),
      makeProjectGroup("proj-gamma", "Gamma Repo", "/work/gamma"),
    ];
    const base = {
      roots: shells,
      pinnedRows: [],
      projectGroups: groups,
      cardByKey,
      activeRootKey: null,
      sidebarThreadSortOrder: "updated_at" as const,
      nowMs: Date.parse("2026-12-01T16:00:00.000Z"),
      keyOf,
      sectionOf: () => "settled" as const,
      renderRow: (t: EnvironmentThreadShell) => createElement("li", { key: keyOf(t), "data-row-id": t.id }, t.title),
    };
    const twoInScope = new Set([`${GOAT2_ENVIRONMENT_ID}:proj-alpha`, `${GOAT2_ENVIRONMENT_ID}:proj-beta`]);
    const { host, rerender } = mount(createElement(ThreadSidebarProjectsView, { ...base, scopedKeys: twoInScope }));
    const toggleAll = () => host.querySelector<HTMLButtonElement>("[data-projects-toggle-all]");

    act(() => toggleAll()?.click());
    act(() => toggleAll()?.click());
    // Expand all opened the two filtered projects and kept Gamma, outside the filter, folded.
    expect(JSON.parse(window.localStorage.getItem("goat2:sidebar:collapsed-projects") ?? "[]")).toEqual([
      "repo:proj-gamma",
    ]);

    rerender(
      createElement(ThreadSidebarProjectsView, {
        ...base,
        roots: shells.filter((shell) => shell.id === "alpha-idle"),
        scopedKeys: new Set([`${GOAT2_ENVIRONMENT_ID}:proj-alpha`]),
      }),
    );
    expect(host.querySelectorAll("[data-project-group-toggle]")).toHaveLength(1);
    expect(toggleAll()).toBeNull();
    expect(host.querySelector('[data-testid="sidebar-projects-header"]')).toBeNull();
  });
});

describe("ThreadSidebarProjectsView thread group sections (P15-6, #5498)", () => {
  it("shows a project's sections first, takes their threads out of its list, and folds a section", async () => {
    await DeferredThreadGroupSections.preload();
    const cards = [
      makeCard("a", { title: "Thread a", updatedAt: "2026-12-01T15:00:00.000Z" }),
      makeCard("b", { title: "Thread b", status: "running", updatedAt: "2026-12-01T14:00:00.000Z" }),
      makeCard("c", { title: "Thread c", updatedAt: "2026-12-01T13:00:00.000Z" }),
    ];
    const { shells, cardByKey } = buildShells(cards);
    const section: ThreadGroup = {
      groupId: "g-writing", title: "Writing", ownerMachine: "local", createdBy: "person", rollbackOnEmpty: false, position: 0, revision: 1,
      createdAt: "2026-12-01T00:00:00.000Z", updatedAt: "2026-12-01T00:00:00.000Z",
      members: [{ machineId: "local", threadId: "b", role: "member" }, { machineId: "local", threadId: "c", role: "member" }],
    };
    const boards: string[] = [];
    const { host } = mount(
      createElement(ThreadSidebarProjectsView, {
        roots: shells,
        pinnedRows: [],
        projectGroups: [makeProjectGroup("proj-alpha", "Alpha Repo", "/work/alpha")],
        scopedKeys: null,
        cardByKey,
        activeRootKey: null,
        sidebarThreadSortOrder: "updated_at",
        nowMs: Date.parse("2026-12-01T16:00:00.000Z"),
        keyOf,
        sectionOf: () => "settled" as const,
        renderRow: (t) => createElement("li", { key: keyOf(t), "data-row-id": t.id }, t.title),
        threadGroups: [section],
        orchestration: { changeOrchestration: vi.fn(async () => ({ ok: true })) },
        onOpenBoard: (groupId: string) => boards.push(groupId),
      }),
    );
    const inSection = () => [...host.querySelectorAll<HTMLElement>("[data-thread-section='g-writing'] [data-row-id]")].map((el) => el.dataset.rowId);
    const all = () => [...host.querySelectorAll<HTMLElement>("[data-row-id]")].map((el) => el.dataset.rowId);
    expect(host.querySelector("[data-thread-section-toggle='g-writing']")?.textContent).toContain("Writing");
    expect(inSection()).toEqual(["b", "c"]);
    // Each thread shows once: the section's threads left the project's own list (its preview of 2 is not used up by them).
    expect(all()).toEqual(["b", "c", "a"]);
    expect(host.querySelector('[data-project-show-more="repo:proj-alpha"]')).toBeNull();

    const toggle = host.querySelector<HTMLButtonElement>("[data-thread-section-toggle='g-writing']");
    act(() => toggle?.click());
    expect(toggle?.getAttribute("aria-expanded")).toBe("false");
    // Folded, the section keeps its running thread in sight (as a folded project does) and hides the rest.
    expect(inSection()).toEqual(["b"]);
    expect(host.querySelector("[data-thread-section-urgent='g-writing']")).not.toBeNull();
    expect(JSON.parse(window.localStorage.getItem("goat2:sidebar:collapsed-thread-groups") ?? "[]")).toEqual(["g-writing"]);

    act(() => host.querySelector<HTMLButtonElement>("[data-thread-section-board='g-writing']")?.click());
    expect(boards).toEqual(["g-writing"]);
  });

  it("folds and reopens a section on a device whose storage is blocked", async () => {
    await DeferredThreadGroupSections.preload();
    const key = "goat2:sidebar:collapsed-thread-groups";
    const getItem = Storage.prototype.getItem;
    const setItem = Storage.prototype.setItem;
    const blocked = () => {
      throw new DOMException("blocked", "SecurityError");
    };
    const reads = vi.spyOn(Storage.prototype, "getItem").mockImplementation(function (this: Storage, k: string) {
      return k === key ? blocked() : getItem.call(this, k);
    });
    const writes = vi.spyOn(Storage.prototype, "setItem").mockImplementation(function (this: Storage, k: string, v: string) {
      return k === key ? blocked() : setItem.call(this, k, v);
    });
    try {
      const { shells, cardByKey } = buildShells([makeCard("a"), makeCard("b")]);
      const section: ThreadGroup = {
        groupId: "g-blocked", title: "Blocked", ownerMachine: "local", createdBy: "person", rollbackOnEmpty: false, position: 0, revision: 1,
        createdAt: "2026-12-01T00:00:00.000Z", updatedAt: "2026-12-01T00:00:00.000Z",
        members: [{ machineId: "local", threadId: "b", role: "member" }],
      };
      const { host } = mount(
        createElement(ThreadSidebarProjectsView, {
          roots: shells, pinnedRows: [], projectGroups: [makeProjectGroup("proj-alpha", "Alpha Repo", "/work/alpha")], scopedKeys: null,
          cardByKey, activeRootKey: null, sidebarThreadSortOrder: "updated_at", keyOf, sectionOf: () => "settled" as const,
          renderRow: (t) => createElement("li", { key: keyOf(t), "data-row-id": t.id }, t.title),
          threadGroups: [section],
          orchestration: { changeOrchestration: vi.fn(async () => ({ ok: true })) },
          onOpenBoard: () => undefined,
        }),
      );
      const toggle = host.querySelector<HTMLButtonElement>("[data-thread-section-toggle='g-blocked']");
      expect(toggle?.getAttribute("aria-expanded")).toBe("true");
      act(() => toggle?.click());
      expect(toggle?.getAttribute("aria-expanded")).toBe("false");
      act(() => toggle?.click());
      // The fold lasts for this page only, and a second click opens it again.
      expect(toggle?.getAttribute("aria-expanded")).toBe("true");
      expect(host.querySelector("[data-thread-section='g-blocked'] [data-row-id='b']")).not.toBeNull();
    } finally {
      reads.mockRestore();
      writes.mockRestore();
    }
  });

  it("leaves the project's list as it was on a host without thread groups", () => {
    const { shells, cardByKey } = buildShells([makeCard("a"), makeCard("b")]);
    const { host } = mount(
      createElement(ThreadSidebarProjectsView, {
        roots: shells, pinnedRows: [], projectGroups: [makeProjectGroup("proj-alpha", "Alpha Repo", "/work/alpha")], scopedKeys: null,
        cardByKey, activeRootKey: null, sidebarThreadSortOrder: "updated_at", keyOf, sectionOf: () => "settled" as const,
        renderRow: (t) => createElement("li", { key: keyOf(t), "data-row-id": t.id }, t.title),
        threadGroups: null,
      }),
    );
    expect(host.querySelector("[data-thread-sections]")).toBeNull();
    expect(host.querySelectorAll("[data-row-id]")).toHaveLength(2);
  });
});

it("projects local, remote and project-less shortcuts independently of host sections and card metadata", async () => {
  const cards = [
    makeCard("a"), makeCard("b", { projectId: "beta" }), makeCard("scratch", { projectId: null }),
    makeCard("remote", { machine: { nodeId: "peer", name: "Studio" } }),
  ];
  const before = structuredClone(cards);
  const { shells, cardByKey } = buildShells(cards);
  const { threadKey } = await import("../host/threadIdentity.ts");
  const members = cards.map(card => threadKey(card.id, card.machine));
  localStorage.setItem("goat2:sidebar:top-sections:v1", JSON.stringify({
    sections: [{ id: "one", title: "Review", collapsed: false, members }], hideInProjects: false,
  }));
  await DeferredThreadGroupSections.preload();
  const changeOrchestration = vi.fn(async () => ({ ok: true }));
  const { host } = mount(createElement(ThreadSidebarProjectsView, {
    roots: shells, pinnedRows: [], scopedKeys: null, cardByKey, activeRootKey: null,
    projectGroups: [makeProjectGroup("proj-alpha", "Alpha", "/work/alpha"), makeProjectGroup("beta", "Beta", "/work/beta")],
    sidebarThreadSortOrder: "updated_at", keyOf, sectionOf: () => "settled" as const,
    renderRow: t => createElement("li", { key: keyOf(t), "data-row-id": t.id }, t.title),
    threadGroups: [{
      groupId: "writing", title: "Writing", ownerMachine: "local", createdBy: "person", rollbackOnEmpty: false,
      position: 0, revision: 1, createdAt: cards[0]!.updatedAt, updatedAt: cards[0]!.updatedAt, projectId: "proj-alpha",
      members: [{ machineId: "local", threadId: "a", role: "member" }],
    }],
    orchestration: { changeOrchestration },
  }));
  await vi.waitFor(() => expect(host.querySelectorAll("[data-top-member]")).toHaveLength(4));
  const held = () => host.querySelector("[data-thread-section='writing'] [data-row-id='a']");
  expect(held()).not.toBeNull();
  const toggle = () => act(() => host.querySelector<HTMLButtonElement>("[data-top-visibility]")!.click());
  toggle();
  expect(host.querySelectorAll("[data-row-id]")).toHaveLength(0);
  expect(host.querySelectorAll("[data-top-member]")).toHaveLength(4);
  toggle();
  expect(held()).not.toBeNull();
  expect(cards).toEqual(before);
  expect(changeOrchestration).not.toHaveBeenCalled();
});
