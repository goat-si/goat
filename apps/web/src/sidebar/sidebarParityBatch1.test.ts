// @vitest-environment jsdom
import { ProjectId } from "@goat2/contracts";
import type { EnvironmentProject } from "@goat2/client/runtime/state/models";
import type { Goat2SidebarCard } from "./cardShell";
import type { ThreadCard } from "@goat2/contracts-rs";
import { afterEach, describe, expect, it, vi } from "vitest";
import { toastManager } from "../components/ui/toast";
import { GOAT2_ENVIRONMENT_ID } from "../environment";
import { installPalettePort, type PaletteHostPort } from "../palette/palettePort";
import { sidebarProjectGroupsOf, sortSettledSidebarThreads } from "./sidebarProjects";
import {
  copySidebarText,
  delegatedChildMenuItems,
  forkSidebarThread,
  runThreadMenuPick,
  stopDelegatedChildThread,
  threadForkMenuState,
  threadMenuItems,
  type ThreadMenuActions,
} from "./threadMenu";

function makeCard(overrides: Partial<ThreadCard> = {}): ThreadCard {
  return {
    id: "t-1",
    title: "Main thread",
    kind: "human",
    status: "idle",
    projectId: "proj-1",
    parent: null,
    botId: null,
    sideChatOf: null,
    pinnedAt: null,
    pinOrderKey: null,
    settledAt: null,
    autoSettle: true,
    snoozedUntil: null,
    archivedAt: null,
    createdAt: "2026-12-01T10:00:00.000Z",
    updatedAt: "2026-12-01T10:00:00.000Z",
    lastActivityAt: "2026-12-01T10:00:00.000Z",
    unread: false,
    needsAttention: false,
    engine: {
      providerInstanceId: "codex-default",
      model: "gpt-5",
      cwd: "/repo/app",
    },
    workspace: {
      envMode: "worktree",
      branch: "feat/parity",
      worktreePath: "/repo/.worktrees/parity",
    },
    ...overrides,
  } as unknown as ThreadCard;
}

function makeProject(id: string, title: string, workspaceRoot: string, repositoryIdentity?: string): EnvironmentProject {
  return {
    id: ProjectId.make(id),
    environmentId: GOAT2_ENVIRONMENT_ID,
    name: title,
    workspaceRoot,
    repositoryIdentity: repositoryIdentity
      ? { canonicalKey: repositoryIdentity, displayName: title }
      : null,
    scripts: [],
    createdAt: "2026-12-01T00:00:00.000Z",
    updatedAt: "2026-12-01T00:00:00.000Z",
  } as unknown as EnvironmentProject;
}

afterEach(() => {
  vi.restoreAllMocks();
});

describe("Stream 5 sidebar parity: grouping, sorting, thread menu & delegated child controls", () => {
  it("honors sidebarProjectGroupingMode and sidebarProjectSortOrder in sidebarProjectGroupsOf", () => {
    const p1 = makeProject("p1", "Repo A", "/repos/repo-a", "github.com/org/repo");
    const p2 = makeProject("p2", "Repo B", "/repos/repo-b", "github.com/org/repo");
    const projects = [p1, p2];

    const groupedByRepo = sidebarProjectGroupsOf(projects, {
      grouping: { sidebarProjectGroupingMode: "repository", sidebarProjectGroupingOverrides: {} },
      sortOrder: "manual",
    });
    expect(groupedByRepo).toHaveLength(1);

    const separate = sidebarProjectGroupsOf(projects, {
      grouping: { sidebarProjectGroupingMode: "separate", sidebarProjectGroupingOverrides: {} },
      sortOrder: "manual",
    });
    expect(separate).toHaveLength(2);
    expect(separate.map((g) => g.memberProjectRefs[0]?.projectId)).toEqual(["p1", "p2"]);

    const cards: Record<string, Goat2SidebarCard> = {
      t1: {
        ...makeCard({ id: "t1", projectId: "p1", createdAt: "2026-12-01T08:00:00.000Z", updatedAt: "2026-12-01T09:00:00.000Z" }),
      },
      t2: {
        ...makeCard({ id: "t2", projectId: "p2", createdAt: "2026-12-01T07:00:00.000Z", updatedAt: "2026-12-01T12:00:00.000Z" }),
      },
    };

    const byUpdated = sidebarProjectGroupsOf(projects, {
      grouping: { sidebarProjectGroupingMode: "separate", sidebarProjectGroupingOverrides: {} },
      sortOrder: "updated_at",
      cards,
    });
    expect(byUpdated.map((g) => g.memberProjectRefs[0]?.projectId)).toEqual(["p2", "p1"]);

    const byCreated = sidebarProjectGroupsOf(projects, {
      grouping: { sidebarProjectGroupingMode: "separate", sidebarProjectGroupingOverrides: {} },
      sortOrder: "created_at",
      cards,
    });
    expect(byCreated.map((g) => g.memberProjectRefs[0]?.projectId)).toEqual(["p1", "p2"]);
  });

  it("sorts settled threads by created_at vs updated_at in sortSettledSidebarThreads", () => {
    const a = { id: "a", createdAt: "2026-12-01T12:00:00.000Z", updatedAt: "2026-12-01T12:00:00.000Z" };
    const b = { id: "b", createdAt: "2026-12-01T08:00:00.000Z", updatedAt: "2026-12-01T14:00:00.000Z" };
    const cardByKey = new Map<string, Goat2SidebarCard>([
      ["a", makeCard({ id: "a", createdAt: a.createdAt, updatedAt: a.updatedAt })],
      ["b", makeCard({ id: "b", createdAt: b.createdAt, updatedAt: b.updatedAt })],
    ]);

    const byUpdated = [a, b];
    sortSettledSidebarThreads(byUpdated, cardByKey, (t) => t.id, "updated_at");
    expect(byUpdated.map((t) => t.id)).toEqual(["b", "a"]);

    const byCreated = [a, b];
    sortSettledSidebarThreads(byCreated, cardByKey, (t) => t.id, "created_at");
    expect(byCreated.map((t) => t.id)).toEqual(["a", "b"]);
  });

  it("exposes Fork, Branch, and Project Filter items and dispatches them in threadMenu", () => {
    const card = makeCard();
    const { items, snoozePresets } = threadMenuItems(card, new Date("2026-12-01T12:00:00.000Z"), {
      fork: threadForkMenuState(card, { connected: true }),
      projectFilter: { label: "Filter by Repo A", isActive: false },
    });
    const flatIds = items.flatMap((item) => [item.id, ...(item.children?.map((c) => c.id) ?? [])]);
    expect(flatIds).toContain("fork:current");
    expect(flatIds).toContain("new-thread-on-branch");
    expect(flatIds).toContain("copy-branch");
    expect(flatIds).toContain("filter-by-project");

    const fork = vi.fn();
    const newThreadOnBranch = vi.fn();
    const filterByProject = vi.fn();
    const copy = vi.fn();
    const actions: ThreadMenuActions = {
      pin: vi.fn(),
      unpin: vi.fn(),
      settle: vi.fn(),
      unsettle: vi.fn(),
      snooze: vi.fn(),
      customSnooze: vi.fn(),
      unsnooze: vi.fn(),
      setAutoSettle: vi.fn(),
      rename: vi.fn(),
      regenerateTitle: vi.fn(),
      markUnread: vi.fn(),
      archive: vi.fn(),
      delete: vi.fn(),
      copy,
      openProjectSettings: vi.fn(),
      fork,
      newThreadOnBranch,
      filterByProject,
    };

    runThreadMenuPick("fork:current", card, snoozePresets, new Date(), actions);
    runThreadMenuPick("new-thread-on-branch", card, snoozePresets, new Date(), actions);
    runThreadMenuPick("copy-branch", card, snoozePresets, new Date(), actions);
    runThreadMenuPick("filter-by-project", card, snoozePresets, new Date(), actions);

    expect(fork).toHaveBeenCalledWith("current");
    expect(newThreadOnBranch).toHaveBeenCalledWith("feat/parity");
    expect(copy).toHaveBeenCalledWith("feat/parity", "branch");
    expect(filterByProject).toHaveBeenCalledTimes(1);
  });

  it("shows confirmation toast on copySidebarText and handles fork/stop delegated child commands", async () => {
    const writeText = vi.fn(async () => {});
    Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText } });
    const toastSpy = vi.spyOn(toastManager, "add").mockReturnValue("t-toast");

    copySidebarText("feat/parity", "branch", vi.fn());
    await vi.waitFor(() => {
      expect(toastSpy).toHaveBeenCalledWith(
        expect.objectContaining({ type: "success", description: "feat/parity" }),
      );
    });

    const onOpenThread = vi.fn();
    installPalettePort({ activeThreadId: "t-1" } as PaletteHostPort);
    const command = vi.fn(async () => ({ ok: true as const, value: { threadId: "t-forked" } }));
    const forked = await forkSidebarThread({
      client: { command } as never,
      threadId: "t-1",
      mode: "worktree",
      onOpenThread,
    });
    expect(forked).toBe(true);
    expect(command).toHaveBeenCalledWith({
      type: "fork_thread",
      threadId: "t-1",
      worktree: { includeUncommitted: true },
    });
    expect(onOpenThread).toHaveBeenCalledWith("t-forked");
    installPalettePort(null);

    const makeChildShell = (running: boolean) =>
      ({
        id: "child-1",
        environmentId: GOAT2_ENVIRONMENT_ID,
        archivedAt: null,
        deletedAt: null,
        hasPendingApprovals: false,
        hasPendingUserInput: false,
        pendingBackgroundTasks: [],
        source: { creationSource: "mcp" },
        lineage: {
          parentThreadId: "t-1",
          relationshipToParent: "subagent",
          delegatedBy: "agent",
          depth: 1,
        },
        runtime: running ? { status: "running", activeRunId: "r-1" } : null,
      }) as never;
    const childItemsRunning = delegatedChildMenuItems(makeChildShell(true));
    expect(childItemsRunning.map((i) => i.id)).toEqual(["open", "stop", "archive", "delete"]);
    const childItemsIdle = delegatedChildMenuItems(makeChildShell(false));
    expect(childItemsIdle.map((i) => i.id)).toEqual(["open", "archive", "delete"]);

    const stopCommand = vi.fn(async () => ({ ok: false as const, error: { code: "err", message: "boom" } }));
    await stopDelegatedChildThread({
      client: { command: stopCommand } as never,
      threadId: "child-1",
    });
    expect(stopCommand).toHaveBeenCalledWith({ type: "stop_thread", threadId: "child-1" });
    expect(toastSpy).toHaveBeenCalledWith(
      expect.objectContaining({ type: "error", description: "boom" }),
    );
  });
});
