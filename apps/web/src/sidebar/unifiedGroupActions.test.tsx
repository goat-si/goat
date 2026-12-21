// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { ContextMenuItem } from "@goat2/contracts";
import type { EnvironmentThreadShell } from "@goat2/client-runtime/state/models";
import type { Project as WireProject, ServerProviderEntry } from "@goat2/contracts-rs";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";
import {
  __resetNewThreadDraftForTests,
  readNewThreadDraft,
  setGoat2HostProjects,
  setRemoteNewThreadOptions,
  targetNewThread,
} from "../newThreadDraft.ts";
import { ProjectId } from "@goat2/contracts";
import { cardShell, type Goat2SidebarCard } from "./cardShell.ts";
import { ThreadSidebarProjectsView } from "./ThreadSidebarProjectsView.tsx";
import { makeCard, makeProjectGroup } from "./testing/projectViewFixtures.ts";

const mocks = vi.hoisted(() => ({
  showContextMenuFallback: vi.fn<
    (items: ReadonlyArray<ContextMenuItem<string>>, position: { x: number; y: number }) => Promise<string | null>
  >(async () => null),
  updateClientSettings: vi.fn(async () => ({})),
}));

vi.mock("../contextMenuFallback.ts", () => ({
  showContextMenuFallback: mocks.showContextMenuFallback,
}));

vi.mock("../hooks/useSettings.ts", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../hooks/useSettings.ts")>();
  return {
    ...actual,
    updateClientSettings: mocks.updateClientSettings,
    useClientSettings: (selector: (s: { sidebarThreadPreviewCount: number }) => unknown) =>
      selector({ sidebarThreadPreviewCount: 5 }),
  };
});

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const keyOf = (thread: Pick<EnvironmentThreadShell, "environmentId" | "id">) =>
  `${thread.environmentId}:${thread.id}`;

function buildShells(cards: Goat2SidebarCard[]) {
  const record = Object.fromEntries(cards.map((card) => [card.id, card]));
  const shells = cards.map((card) => cardShell(card, record)!);
  const cardByKey = new Map(shells.map((shell, i) => [keyOf(shell), cards[i]!]));
  return { shells, cardByKey };
}

describe("ThreadSidebarProjectsView Phase 3A unified group actions", () => {
  let host: HTMLDivElement;
  let root: ReturnType<typeof createRoot>;

  beforeEach(() => {
    localStorage.clear();
    __resetNewThreadDraftForTests();
    mocks.showContextMenuFallback.mockReset();
    mocks.updateClientSettings.mockReset();
    host = document.createElement("div");
    document.body.append(host);
    root = createRoot(host);
  });

  afterEach(() => {
    act(() => root.unmount());
    host.remove();
    __resetNewThreadDraftForTests();
  });

  it("keeps remote machine & carries clicked bucket repo when clicking + on a remote-only folder bucket", () => {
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

    // Seed an unrelated active local draft first to prove remote `+` never carries the previous draft project.
    setGoat2HostProjects([mkWire("local-other", "/Users/dev/other", "github.com/org/other")]);
    targetNewThread({ environmentId: GOAT2_ENVIRONMENT_ID, projectId: ProjectId.make("local-other") }, "github.com/org/other");

    const remoteCard = makeCard("r-1", {
      projectId: null,
      machine: { nodeId: "node-studio", name: "Studio" },
      repositoryKey: "github.com/goat-si/goat",
      workspace: { preparation: null, mode: "local", root: "/srv/studio/goat", worktreePath: null, branch: "main" },
      checkout: { mainRoot: "/srv/studio/goat" },
      updatedAt: "2026-12-21T12:00:00Z",
    });
    const { shells, cardByKey } = buildShells([remoteCard]);
    const onNewThreadInProject = vi.fn();

    act(() => {
      root.render(
        createElement(ThreadSidebarProjectsView, {
          roots: shells,
          pinnedRows: [],
          projectGroups: [],
          scopedKeys: null,
          cardByKey,
          activeRootKey: null,
          sidebarThreadSortOrder: "updated_at",
          keyOf,
          sectionOf: () => "settled" as const,
          renderRow: (t) => createElement("li", { key: keyOf(t), "data-row-id": t.id }, t.title),
          onNewThreadInProject,
        }),
      );
    });

    const addBtn = host.querySelector<HTMLButtonElement>('[data-project-new-thread="folder:repo:github.com/goat-si/goat"]');
    expect(addBtn).not.toBeNull();
    act(() => addBtn!.click());

    // Machine stays targeted at Studio (not clobbered back to local) and logicalProjectKey matches bucket.
    expect(readNewThreadDraft().machine).toEqual({ nodeId: "node-studio", name: "Studio" });
    expect(readNewThreadDraft().intent).toBe("explicit");
    expect(readNewThreadDraft().logicalProjectKey).toBe("folder:repo:github.com/goat-si/goat");
    expect(onNewThreadInProject).toHaveBeenCalledWith(null, "folder:repo:github.com/goat-si/goat");

    // When Studio reports both `other` and `goat`, the draft matches `goat`, NOT the previous `other` draft!
    setRemoteNewThreadOptions(
      { nodeId: "node-studio", name: "Studio" },
      [
        mkWire("studio-other", "/srv/studio/other", "github.com/org/other"),
        mkWire("studio-goat", "/srv/studio/goat", "github.com/goat-si/goat"),
      ],
      [{ instanceId: "p1" }] as ServerProviderEntry[],
      ["studio-goat"],
    );
    expect(readNewThreadDraft().projectId).toBe("studio-goat");
  });

  it("splits registered project, project-bound linked worktree, local project-less, and remote cards on Keep separate rerender", async () => {
    const repoIdentity = {
      canonicalKey: "github.com/goat-si/goat",
      rootPath: "/Users/dev/goat",
      locator: { source: "git-remote" as const, remoteName: "origin", remoteUrl: "https://github.com/goat-si/goat.git" },
    };
    const group = {
      ...makeProjectGroup("proj-goat", "goat", "/Users/dev/goat"),
      projectKey: "github.com/goat-si/goat",
      repositoryIdentity: repoIdentity,
      memberProjects: [
        {
          id: ProjectId.make("proj-goat"),
          environmentId: GOAT2_ENVIRONMENT_ID,
          workspaceRoot: "/Users/dev/goat",
          repositoryIdentity: repoIdentity,
        },
      ],
    };
    const localRegisteredCard = makeCard("c-local", {
      projectId: "proj-goat",
      repositoryKey: "github.com/goat-si/goat",
      workspace: { preparation: null, mode: "local", root: "/Users/dev/goat", worktreePath: null, branch: "main" },
    });
    const localLinkedWorktreeCard = makeCard("c-local-wt", {
      projectId: "proj-goat",
      repositoryKey: "github.com/goat-si/goat",
      workspace: {
        preparation: null,
        mode: "worktree",
        root: "/Users/dev/goat",
        worktreePath: "/Users/dev/.goat2/worktrees/goat/lane-a",
        branch: "feat/a",
      },
      checkout: { mainRoot: "/Users/dev/goat" },
    });
    const localProjectlessCard = makeCard("c-local-alt", {
      projectId: null,
      repositoryKey: "github.com/goat-si/goat",
      workspace: { preparation: null, mode: "local", root: "/Users/dev/goat2_review", worktreePath: null, branch: "main" },
      checkout: { mainRoot: "/Users/dev/goat2_review" },
    });
    const remoteRoutedCard = makeCard("c-remote", {
      projectId: null,
      machine: { nodeId: "node-studio", name: "Studio" },
      repositoryKey: "github.com/goat-si/goat",
      workspace: { preparation: null, mode: "local", root: "/srv/studio/goat", worktreePath: null, branch: "main" },
      checkout: { mainRoot: "/srv/studio/goat" },
    });
    const { shells, cardByKey } = buildShells([
      localRegisteredCard,
      localLinkedWorktreeCard,
      localProjectlessCard,
      remoteRoutedCard,
    ]);
    mocks.showContextMenuFallback.mockResolvedValueOnce("keep-separate");

    const renderWithOverrides = (overrides: Record<string, "separate" | "repository" | "repository_path">) => {
      act(() => {
        root.render(
          createElement(ThreadSidebarProjectsView, {
            roots: shells,
            pinnedRows: [],
            projectGroups: [group as never],
            scopedKeys: null,
            cardByKey,
            activeRootKey: null,
            sidebarThreadSortOrder: "updated_at",
            grouping: { sidebarProjectGroupingMode: "repository", sidebarProjectGroupingOverrides: overrides },
            keyOf,
            sectionOf: () => "settled" as const,
            renderRow: (t) => createElement("li", { key: keyOf(t), "data-row-id": t.id }, t.title),
          }),
        );
      });
    };

    renderWithOverrides({});
    // Before Keep separate: all 4 cards live inside the 1 unified `github.com/goat-si/goat` bucket.
    expect(host.querySelectorAll("[data-project-group]")).toHaveLength(1);

    const menuBtn = host.querySelector<HTMLButtonElement>('[data-project-overflow="github.com/goat-si/goat"]');
    expect(menuBtn).not.toBeNull();
    await act(async () => { menuBtn!.click(); });

    expect(mocks.updateClientSettings).toHaveBeenCalledTimes(1);
    const patch = (mocks.updateClientSettings.mock.calls[0] as unknown as [
      { sidebarProjectGroupingOverrides: Record<string, "separate" | "repository" | "repository_path"> },
    ])[0];
    expect(patch.sidebarProjectGroupingOverrides).toEqual({
      [`${GOAT2_ENVIRONMENT_ID}:/Users/dev/goat`]: "separate",
      [`${GOAT2_ENVIRONMENT_ID}:/Users/dev/.goat2/worktrees/goat/lane-a`]: "separate",
      [`${GOAT2_ENVIRONMENT_ID}:/Users/dev/goat2_review`]: "separate",
      ["node-studio:/srv/studio/goat"]: "separate",
    });

    // After applying the written overrides and rerendering, all 4 checkouts split into 4 distinct buckets.
    renderWithOverrides(patch.sidebarProjectGroupingOverrides);
    const buckets = Array.from(host.querySelectorAll<HTMLElement>("[data-project-group]"));
    expect(buckets).toHaveLength(4);
    for (const bucketEl of buckets) {
      expect(bucketEl.querySelectorAll("[data-row-id]")).toHaveLength(1);
    }
  });
});
