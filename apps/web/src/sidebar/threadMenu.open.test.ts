// AUDIT-SAME-PEN-UNIFIED-UX: the sidebar row menu (openSidebarThreadMenu) of a thread on another machine filters by the
// project here the thread shows under (remoteCardGroupOf, as the Projects view and the list scope place it), and its
// Project settings never opens this machine's Settings with that machine's project id.
import { afterEach, describe, expect, it, vi } from "vitest";
import type { ContextMenuItem } from "@goat2/contracts";
import type { Project } from "@goat2/contracts-rs";

vi.mock("../contextMenuFallback.ts", () => ({ showContextMenuFallback: vi.fn() }));

import { completeConfirmDialogClose, readConfirmDialogState, resetConfirmDialogForTests, respondToConfirmDialog, subscribeConfirmDialogHost } from "../confirmDialog.ts";
import { showContextMenuFallback } from "../contextMenuFallback.ts";
import type { Goat2SidebarCard } from "./cardShell.ts";
import { environmentProjectsOf, remoteCardGroupOf, sidebarProjectGroupsOf } from "./sidebarProjects.ts";
import { openSidebarThreadMenu } from "./threadMenu.ts";

const at = "2026-12-08T00:00:00Z";
const project = (id: string) =>
  ({ id, title: id, workspaceRoot: "/Users/you/" + id, defaultModelSelection: null, scripts: [], createdAt: at, updatedAt: at, deletedAt: null }) as unknown as Project;
const card = (over: Record<string, unknown> = {}): Goat2SidebarCard => ({
  id: "thr_1", kind: "user", title: "Fix the build", projectId: null, parent: null,
  engine: { providerInstanceId: "codex", modelSelection: { instanceId: "codex", model: "m" }, runtimeMode: "full-access", cwd: "/w/app" },
  status: "idle", needsYou: null, latestAnswerExcerpt: "", archivedAt: null, updatedAt: at,
  ...over,
}) as unknown as Goat2SidebarCard;
const STUDIO = { nodeId: "studio", name: "Mac Studio" };
const remoteCard = (root: string) => card({ machine: STUDIO, projectId: "proj-on-studio", engine: { providerInstanceId: "codex", modelSelection: { instanceId: "codex", model: "m" }, runtimeMode: "full-access", cwd: root }, workspace: { root } });

const menu = vi.mocked(showContextMenuFallback);
afterEach(() => { menu.mockReset(); resetConfirmDialogForTests(); });

/** Opens the row menu for a card, picks `picked`, and returns what the menu showed and what the pick did. */
async function pick(target: Goat2SidebarCard, picked: string | null, scopeKeys: ReadonlyArray<string> = [], cards: () => Record<string, unknown> = () => ({})) {
  const command = vi.fn().mockResolvedValue({ ok: true });
  const projects = environmentProjectsOf([project("app"), project("site")]);
  const projectGroups = sidebarProjectGroupsOf(projects, {
    grouping: { sidebarProjectGroupingMode: "repository", sidebarProjectGroupingOverrides: {} },
    sortOrder: "updated_at",
    cards: { [target.id]: target },
  });
  let shown: ReadonlyArray<ContextMenuItem<string>> = [];
  let chosen: Promise<string | null> = Promise.resolve(null);
  menu.mockImplementation(((items: ReadonlyArray<ContextMenuItem<string>>) => {
    shown = items;
    chosen = Promise.resolve(picked);
    return chosen;
  }) as never);
  const setScopeKeys = vi.fn();
  const onOpenProjectSettings = vi.fn();
  const noop = () => {};
  openSidebarThreadMenu({
    card: target, position: { x: 0, y: 0 }, projectGroups, scopeKeys, setScopeKeys,
    hostClient: { command, getSnapshot: () => ({ connection: "open", state: { cards: cards() } }), remoteThreadCommands: () => true, remoteSideChatFork: () => true } as never,
    forkingRef: { current: false }, onOpenThread: noop, pinOrderKey: () => null,
    onPin: noop, onUnpin: noop, onSettle: noop, onUnsettle: noop, onSnooze: noop, onUnsnooze: noop, onSetAutoSettle: noop,
    onRenameStart: noop, onRegenerateTitle: noop, onDelete: noop, onArchive: noop, onError: noop, onOpenProjectSettings,
  });
  await chosen;
  await Promise.resolve();
  const item = (id: string) => shown.flatMap((entry) => [entry, ...(entry.children ?? [])]).find((entry) => entry.id === id);
  return { item, setScopeKeys, onOpenProjectSettings, projectGroups, command };
}

describe("the sidebar menu of a thread on another machine", () => {
  it("filters by the project here the thread shows under, and clears that filter", async () => {
    const remote = remoteCard("/remote/app");
    const first = await pick(remote, "filter-by-project");
    const group = remoteCardGroupOf(remote, first.projectGroups);
    expect(group?.displayName).toBe("app");
    expect(first.item("filter-by-project")).toMatchObject({ label: "Filter by app" });
    expect(first.item("filter-by-project")?.disabled ?? false).toBe(false);
    expect(first.setScopeKeys.mock.calls).toEqual([[[group!.projectKey]]]);
    const active = await pick(remote, "filter-by-project", [group!.projectKey]);
    expect(active.item("filter-by-project")).toMatchObject({ label: "Show all projects" });
    expect(active.setScopeKeys.mock.calls).toEqual([[[]]]);
  });

  it("offers no project filter when no project here matches the thread's folder", async () => {
    const view = await pick(remoteCard("/remote/elsewhere"), "filter-by-project");
    expect(view.item("filter-by-project")).toBeUndefined();
    expect(view.setScopeKeys).not.toHaveBeenCalled();
  });

  it("never opens this machine's Settings with the other machine's project id", async () => {
    const view = await pick(remoteCard("/remote/app"), "project-settings");
    expect(view.item("project-settings")?.disabled).toBe(true);
    expect(view.onOpenProjectSettings).not.toHaveBeenCalled();
  });

  it("keeps a thread on this machine filtering by its own project and opening its settings", async () => {
    const local = card({ projectId: "app" });
    const filter = await pick(local, "filter-by-project");
    expect(filter.item("filter-by-project")).toMatchObject({ label: "Filter by app" });
    expect(filter.setScopeKeys).toHaveBeenCalledTimes(1);
    const settings = await pick(local, "project-settings");
    expect(settings.onOpenProjectSettings.mock.calls).toEqual([["app"]]);
  });

  it("merges section and parent actions into one Move▸ submenu and dispatches clear_session via hostClient", async () => {
    subscribeConfirmDialogHost(() => {});
    const command = vi.fn().mockResolvedValue({ ok: true });
    let shown: ReadonlyArray<ContextMenuItem<string>> = [];
    let chosen: Promise<string | null> = Promise.resolve(null);
    menu.mockImplementation(((items: ReadonlyArray<ContextMenuItem<string>>) => {
      shown = items;
      chosen = Promise.resolve("clear-session");
      return chosen;
    }) as never);
    const noop = () => {};
    const nested = card({ organizedParentThreadId: "parent_1" } as Record<string, unknown>);
    openSidebarThreadMenu({
      card: nested,
      position: { x: 0, y: 0 },
      projectGroups: [],
      scopeKeys: [],
      setScopeKeys: noop,
      hostClient: { command, getSnapshot: () => ({ connection: "open", state: { cards: {} } }), remoteThreadCommands: () => true, remoteSideChatFork: () => true } as never,
      forkingRef: { current: false },
      onOpenThread: noop,
      pinOrderKey: () => null,
      onPin: noop,
      onUnpin: noop,
      onSettle: noop,
      onUnsettle: noop,
      onSnooze: noop,
      onUnsnooze: noop,
      onSetAutoSettle: noop,
      onRenameStart: noop,
      onRegenerateTitle: noop,
      onDelete: noop,
      onArchive: noop,
      onError: noop,
      onOpenProjectSettings: noop,
      onNewTopSection: noop,
      threadParent: { choose: noop, top: noop, detach: noop },
    });
    await chosen;
    await Promise.resolve();

    expect(shown.length).toBeLessThanOrEqual(12);
    const moveIndex = shown.findIndex((entry) => entry.id === "move");
    const copyThreadIndex = shown.findIndex((entry) => entry.id === "copy-thread");
    const copyIndex = shown.findIndex((entry) => entry.id === "copy");
    expect(moveIndex).toBeGreaterThanOrEqual(0);
    expect(copyThreadIndex).toBe(moveIndex + 1);
    expect(copyIndex).toBe(copyThreadIndex + 1);
    const move = shown[moveIndex];
    expect(move?.children?.map((entry) => entry.id)).toEqual([
      "move-to-project",
      "top-menu",
      "move-under-thread",
      "move-to-top-level",
      "detach-thread",
    ]);
    expect(command).not.toHaveBeenCalled();
    respondToConfirmDialog(true);
    await vi.waitFor(() => expect(command).toHaveBeenCalledWith({
      type: "clear_session",
      threadId: "thr_1",
      reason: "user_clear",
    }));
  });
});

describe("Clear session asks first", () => {
  const settle = () => new Promise<void>((resolve) => setTimeout(resolve, 0)); // discipline-allow: test-fixed-sleep zero-delay yield so the answered question reaches its caller, no fake child
  const asked = () => { const state = readConfirmDialogState(); return state.status === "confirming" ? state : null; };

  it("names the lost context of an idle thread and sends nothing until it is confirmed", async () => {
    subscribeConfirmDialogHost(() => {});
    const { command } = await pick(card(), "clear-session");
    expect(command).not.toHaveBeenCalled();
    expect(asked()?.message).toContain('"Fix the build"');
    expect(asked()?.message).not.toContain("stops the work");
    expect(asked()).toMatchObject({ variant: "destructive", labels: { confirm: "Clear session" } });
    respondToConfirmDialog(false);
    await settle();
    expect(command).not.toHaveBeenCalled();
  });

  it("says that running work stops", async () => {
    subscribeConfirmDialogHost(() => {});
    const { command } = await pick(card({ status: "running", activeRunId: "r1" }), "clear-session");
    expect(asked()?.message).toContain("stops the work that is running now");
    respondToConfirmDialog(true);
    await vi.waitFor(() => expect(command).toHaveBeenCalledTimes(1));
  });

  it("asks again when work began while the question was open", async () => {
    subscribeConfirmDialogHost(() => {});
    let now = card();
    const { command } = await pick(now, "clear-session", [], () => ({ thr_1: now }));
    now = card({ status: "running", activeRunId: "r1" });
    respondToConfirmDialog(true);
    await settle();
    completeConfirmDialogClose();
    expect(command).not.toHaveBeenCalled();
    expect(asked()?.message).toContain("stops the work that is running now");
    respondToConfirmDialog(true);
    await vi.waitFor(() => expect(command).toHaveBeenCalledTimes(1));
  });
});
