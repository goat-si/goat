import { afterEach, describe, expect, it, vi } from "vitest";
import { toastManager } from "../components/ui/toast.tsx";
import { DEFAULT_CLIENT_SETTINGS, type ContextMenuItem } from "@goat2/contracts";
import { resolveSnoozePresets } from "@goat2/client/snooze-presets";
import { parseScopedThreadLinkToken, parseThreadLinkHref } from "~/lib/threadLinks.ts";
import { formatShortTimestamp } from "../timestampFormat.ts";
import { __setClientSettingsForTests } from "../hooks/useSettings.ts";
import { __resetSnoozeSettingsCacheForTests,
  __liveSnoozeHostForTests, updateSnoozeSettings } from "../generalSnoozePrefs.ts";
import type { Goat2SidebarCard } from "./cardShell.ts";
import { arrangeThreadMenu, pinnedReorderAllowed, runThreadMenuPick, startSidebarThreadOnBranch, THREAD_MENU_MOVE_ID, threadMenuItems, withSectionItem, type ThreadMenuActions } from "./threadMenu.ts";
import { threadLinkMarkdown } from "./threadLinkMarkdown.ts";
import { threadKey } from "../host/threadIdentity.ts";
import { CONTEXT_MENU_ICONS } from "../components/solar/nodes.ts";
import { applyNewThreadDefault, __resetNewThreadDraftForTests, readNewThreadDraft } from "../newThreadDraft.ts";

const NOW = new Date("2026-11-30T09:00:00Z");
const card = (over: Partial<Goat2SidebarCard> = {}): Goat2SidebarCard => ({
  id: "thr_1",
  kind: "user",
  title: "Fix the build",
  projectId: null,
  parent: null,
  engine: { providerInstanceId: "codex", modelSelection: { instanceId: "codex", model: "m" }, runtimeMode: "full-access", cwd: "/w/app" },
  status: "idle",
  needsYou: null,
  latestAnswerExcerpt: "",
  archivedAt: null,
  updatedAt: "2026-11-30T08:00:00Z",
  ...over,
});
const flat = (items: ReadonlyArray<ContextMenuItem<string>>): ContextMenuItem<string>[] =>
  items.flatMap((item) => [item, ...flat(item.children ?? [])]);
const byId = (items: ReadonlyArray<ContextMenuItem<string>>, id: string) => flat(items).find((item) => item.id === id);
/** A live item: present and not disabled (absent fails, unlike a bare not.toBe(true)). */
const live = (items: ReadonlyArray<ContextMenuItem<string>>, id: string) => {
  const item = byId(items, id);
  expect(item, id).toBeDefined();
  expect(item?.disabled ?? false, id).toBe(false);
};

describe("sidebar thread menu (v1 buildThreadActionMenuItems over a host card)", () => {
  afterEach(() => {
    __resetSnoozeSettingsCacheForTests();
    __liveSnoozeHostForTests();
  });

  it("keeps Mark done in its place, disabled with the reason, while a run is going (the host refuses it)", () => {
    for (const over of [{ status: "running" }, { status: "queued" }, { status: "needs_you", activeRunId: "r1" }]) {
      expect(byId(threadMenuItems(card(over), NOW).items, "settle")).toMatchObject({ disabled: true, detail: "Still running" });
    }
    live(threadMenuItems(card(), NOW).items, "settle");
    live(threadMenuItems(card({ status: "running", settledOverride: "settled" }), NOW).items, "unsettle");
  });

  it("reads snooze with the notifications' rule: a newer question woke the thread, so it offers Snooze, not Wake", () => {
    const asleep = card({ snoozedUntil: "2026-11-30T12:00:00Z", snoozedAt: "2026-11-30T08:30:00Z" });
    expect(byId(threadMenuItems(asleep, NOW).items, "unsnooze")).toBeDefined();
    const woken = card({
      snoozedUntil: "2026-11-30T12:00:00Z",
      snoozedAt: "2026-11-30T08:30:00Z",
      needsYou: { kind: "question", summary: "Which branch?" },
      needsYouAt: "2026-11-30T08:50:00Z",
      openAsks: 1,
    });
    expect(byId(threadMenuItems(woken, NOW).items, "unsnooze")).toBeUndefined();
  });

  it("offers to delete the finished threads below in More, only on a thread that has some", () => {
    expect(byId(threadMenuItems(card(), NOW).items, "delete-finished")).toBeUndefined();
    const { items } = threadMenuItems(card(), NOW, { threadsBelow: true });
    const more = byId(items, "more");
    expect(more?.children?.at(-1)).toMatchObject({ id: "delete-finished", label: "Delete finished threads below…", destructive: true });
    expect(items.length).toBe(threadMenuItems(card(), NOW).items.length);
    const deleteFinished = vi.fn();
    runThreadMenuPick("delete-finished", card(), [], NOW, { deleteFinished } as unknown as ThreadMenuActions);
    expect(deleteFinished).toHaveBeenCalledOnce();
  });

  it("offers Move to project for a person's thread only (#7315)", () => {
    const moveOf = (over: Parameters<typeof card>[0]) => byId(threadMenuItems(card(over), NOW).items, THREAD_MENU_MOVE_ID);
    expect(moveOf({})?.children?.map((item) => item.id)).toEqual(["move-to-project"]);
    expect(moveOf({ kind: "bot" })).toBeUndefined();
    expect(moveOf({ kind: "worker" })).toBeUndefined();
    expect(moveOf({ sideChatOf: "main" })).toBeUndefined();
    const moveToProject = vi.fn();
    runThreadMenuPick("move-to-project", card(), [], NOW, { moveToProject } as unknown as ThreadMenuActions);
    expect(moveToProject).toHaveBeenCalledOnce();
  });

  it("groups v1's thread actions into GOAT 2's four groups (State, Work, Organise, Lifecycle) with Copy thread link at top level and More last in Organise", () => {
    const { items } = threadMenuItems(card(), NOW);
    // Without Fork or Pop out (Work empty): State (4) | Organise (Move, Copy thread link, Copy, More) | Lifecycle (Archive, Delete).
    expect(items.map((item) => item.id)).toEqual([
      "pin", "settle", "snooze", "rename",
      THREAD_MENU_MOVE_ID, "copy-thread", "copy", "more",
      "archive", "delete",
    ]);
    expect(items.filter((item) => item.separatorBefore).map((item) => item.id)).toEqual([THREAD_MENU_MOVE_ID, "archive"]);
    expect(byId(items, "more")?.children?.map((item) => item.id)).toEqual([
      "find", "clear-session", "regenerate-title", "mark-unread", "auto-settle", "project-settings",
    ]);
    for (const id of ["find", "pin", "settle", "snooze", "rename", "regenerate-title", "mark-unread", "auto-settle", "copy-thread", "copy", "project-settings", "clear-session", "archive", "delete"]) live(items, id);
    expect(byId(items, "settle")?.label).toBe("Mark done");
    // Copy thread link is promoted to 1st-class top level with link icon; Copy▸ keeps Thread ID and Path.
    const topCopyThread = items.find((item) => item.id === "copy-thread");
    expect(topCopyThread).toMatchObject({ id: "copy-thread", label: "Copy thread link", icon: "link" });
    expect(byId(items, "copy")?.children?.map((item) => [item.id, item.label])).toEqual([
      ["copy-thread-id", "Thread ID"],
      ["copy-path", "Path"],
    ]);
  });

  it("caps the full thread menu at 12 top-level items across 4 groups, merging all 4 move actions into Move▸ and promoting Copy thread link above Copy▸", () => {
    const bridge = { open: vi.fn(), close: vi.fn(), dock: vi.fn(), list: vi.fn() };
    vi.stubGlobal("window", { goat2Desktop: { platform: "darwin", threadPopouts: bridge } });
    try {
      const options = { fork: { canFork: true, canForkIntoWorktree: true, inWorktree: false, needsServerUpdate: false }, projectFilter: { label: "goat", isActive: false } };
      const { items: base } = threadMenuItems(card({ workspace: { branch: "dev", worktreePath: null, preparation: null } }), NOW, options);
      let full: ReadonlyArray<ContextMenuItem<string>> = withSectionItem(base, { id: "top-menu", label: "Add to section", icon: "folder", children: [{ id: "top-new", label: "New section" }] });
      full = withSectionItem(full, { id: "thread-section:menu", label: "Move to section", icon: "folder", children: [{ id: "thread-section:new", label: "New section" }] });
      full = withSectionItem(full, { id: "move-under-thread", label: "Move under thread…", icon: "git-branch" });
      full = withSectionItem(full, { id: "move-to-top-level", label: "Move to top level", icon: "arrow-up-from-line" });
      full = withSectionItem(full, { id: "detach-thread", label: "Detach from parent thread", icon: "unlink" });

      // State (4) | Work (Fork, Pop out) | Organise (Move, Copy thread link, Copy, More) | Lifecycle (Archive, Delete) = 12 rows.
      expect(full).toHaveLength(12);
      expect(full.map((item) => item.id)).toEqual([
        "pin", "settle", "snooze", "rename",
        "fork", "pop-out",
        THREAD_MENU_MOVE_ID, "copy-thread", "copy", "more",
        "archive", "delete",
      ]);
      expect(full.filter((item) => item.separatorBefore).map((item) => item.id)).toEqual(["fork", THREAD_MENU_MOVE_ID, "archive"]);
      expect(byId(full, "copy-thread")?.separatorBefore).toBe(false);
      expect(byId(full, "copy")?.separatorBefore).toBe(false);
      expect(byId(full, THREAD_MENU_MOVE_ID)?.children?.map((item) => item.id)).toEqual([
        "move-to-project", "top-menu", "thread-section:menu", "move-under-thread", "move-to-top-level", "detach-thread",
      ]);
      expect(byId(full, "move-under-thread")?.separatorBefore).toBe(true);
      expect(byId(full, "move-to-top-level")?.separatorBefore).toBe(false);
      expect(byId(full, "detach-thread")?.separatorBefore).toBe(false);

      for (const item of full) {
        expect(item.icon, item.id).toBeDefined();
        expect(CONTEXT_MENU_ICONS[item.icon!], `${item.id}: ${item.icon}`).toBeDefined();
      }
      for (const parent of [THREAD_MENU_MOVE_ID, "copy", "more"]) {
        for (const child of byId(full, parent)?.children ?? []) {
          expect(child.icon && CONTEXT_MENU_ICONS[child.icon], `${parent} > ${child.id}`).toBeDefined();
        }
      }
      expect(byId(full, "more")?.children?.map((item) => item.id)).toEqual([
        "find", "new-thread-on-branch", "clear-session", "regenerate-title", "mark-unread", "filter-by-project", "auto-settle", "project-settings",
      ]);
      expect(byId(full, "new-thread-on-branch")?.label).toBe("New chat on dev");
      expect(byId(full, "copy")?.children?.map((item) => item.id)).toEqual(["copy-thread-id", "copy-path", "copy-branch"]);
    } finally {
      vi.unstubAllGlobals();
    }
  });

  it("drops Copy▸ cleanly when copy-thread was the only copy child", () => {
    const arranged = arrangeThreadMenu([
      { id: "pin", label: "Pin thread", icon: "pin" },
      {
        id: "copy",
        label: "Copy",
        icon: "copy",
        children: [{ id: "copy-thread", label: "Thread", icon: "hash" }],
      },
      { id: "delete", label: "Delete", icon: "trash", destructive: true },
    ]);
    expect(arranged.map((item) => item.id)).toEqual(["pin", "copy-thread", "delete"]);
    expect(arranged.find((item) => item.id === "copy")).toBeUndefined();
    expect(arranged.find((item) => item.id === "copy-thread")).toMatchObject({
      label: "Copy thread link",
      icon: "link",
      separatorBefore: true,
    });
  });

  it("anchors Move▸ before Copy thread link, Copy▸, More▸, or Lifecycle (never after Delete)", () => {
    const withoutCopy = threadMenuItems(card(), NOW).items.filter((item) => item.id !== "copy" && item.id !== "copy-thread");
    const withMove = withSectionItem(withoutCopy, { id: "move-under-thread", label: "Move under thread…", icon: "git-branch" });
    expect(withMove.map((item) => item.id)).toEqual(["pin", "settle", "snooze", "rename", THREAD_MENU_MOVE_ID, "more", "archive", "delete"]);
    expect(withMove.filter((item) => item.separatorBefore).map((item) => item.id)).toEqual([THREAD_MENU_MOVE_ID, "archive"]);
  });

  it("disables remote host actions and their children while keeping local, archive and delete actions live", () => {
    const remote = card({ machine: { nodeId: "remote", name: "Remote Mac" }, workspace: { branch: "main", worktreePath: null, preparation: null } });
    const options = { fork: { canFork: true, canForkIntoWorktree: true, inWorktree: false, needsServerUpdate: false }, projectFilter: { label: "Project", isActive: false } };
    const { items, snoozePresets } = threadMenuItems(remote, NOW, options);
    for (const id of ["fork", "fork:current", "fork:worktree", "pin", "settle", "snooze", "snooze:custom", "rename", "regenerate-title", "auto-settle", "auto-settle:enabled", "auto-settle:disabled"]) {
      const item = byId(items, id);
      expect(item, id).toBeDefined();
      expect(item?.disabled, id).toBe(true);
      expect(item?.detail).toBe(`${item?.label} on Remote Mac needs a newer GOAT 2 on this machine`);
    }
    for (const item of byId(items, "snooze")!.children!) expect(item.disabled).toBe(true);
    // Clear session (#5215) runs on the thread's machine only through a host that forwards thread commands.
    expect(byId(items, "clear-session")?.disabled).toBe(true);
    live(threadMenuItems(remote, NOW, { ...options, remoteThreadCommands: true }).items, "clear-session");
    // Archive and delete run on the thread's machine (host_status.remoteDeleteArchive; HostClient refuses an older host).
    for (const id of ["find", "mark-unread", "filter-by-project", "copy", "copy-path", "copy-branch", "copy-thread", "copy-thread-id", "archive", "delete"]) live(items, id);
    const alternate = threadMenuItems(card({ ...remote, pinnedAt: "2026-11-30T07:00:00Z", settledOverride: "settled", snoozedUntil: "2026-11-30T10:00:00Z" }), NOW).items;
    for (const id of ["unpin", "unsettle", "unsnooze"]) expect(byId(alternate, id)?.disabled).toBe(true);
    const invoked: string[] = [];
    const actions = new Proxy({}, { get: (_target, name) => () => invoked.push(String(name)) }) as ThreadMenuActions;
    for (const id of ["pin", "unpin", "settle", "unsettle", "snooze:custom", "snooze:after:45", "unsnooze", "auto-settle:enabled", "rename", "regenerate-title", "fork:current", "fork:worktree"]) runThreadMenuPick(id, remote, snoozePresets, NOW, actions);
    expect(invoked).toEqual([]);
    runThreadMenuPick("mark-unread", remote, snoozePresets, NOW, actions);
    runThreadMenuPick("archive", remote, snoozePresets, NOW, actions);
    runThreadMenuPick("delete", remote, snoozePresets, NOW, actions);
    expect(invoked).toEqual(["markUnread", "archive", "delete"]);
    // A host that forwards them (remoteThreadCommands) runs the forwarded picks on the thread's machine; fork stays
    // off (not forwarded by this host).
    invoked.length = 0;
    for (const id of ["pin", "settle", "rename", "regenerate-title", "unsnooze", "fork:current"]) runThreadMenuPick(id, remote, snoozePresets, NOW, actions, { remoteThreadCommands: true });
    expect(invoked).toEqual(["pin", "settle", "rename", "regenerateTitle", "unsnooze"]);
    // A host that forwards fork_thread (remoteSideChatFork) forks it on its machine: the items are live and run.
    invoked.length = 0;
    const forwarded = threadMenuItems(remote, NOW, { ...options, remoteThreadCommands: true, remoteSideChatFork: true }).items;
    for (const id of ["fork", "fork:current", "fork:worktree"]) live(forwarded, id);
    live(forwarded, "new-thread-on-branch");
    for (const id of ["fork:current", "fork:worktree"]) runThreadMenuPick(id, remote, snoozePresets, NOW, actions, { remoteSideChatFork: true });
    expect(invoked).toEqual(["fork", "fork"]);
  });

  it("enables Mark unread on idle threads, hides it while running, and keeps snooze presets + Custom… live", () => {
    const { items } = threadMenuItems(card(), NOW);
    const markUnread = byId(items, "mark-unread");
    expect(markUnread).toBeDefined();
    expect(markUnread?.label).toBe("Mark unread");
    expect(markUnread?.disabled ?? false).toBe(false);
    expect(markUnread?.detail).toBeUndefined();
    expect(byId(threadMenuItems(card({ status: "running" }), NOW).items, "mark-unread")).toBeUndefined();
    // The snooze presets are v1's, in v1's order, and live; Custom… (v1's dialog, P5-U) comes last and is live too.
    const children = byId(items, "snooze")?.children ?? [];
    expect(children.map((item) => item.id)).toEqual([...resolveSnoozePresets(NOW).map((p) => "snooze:" + p.id), "snooze:custom"]);
    for (const preset of children) live(items, preset.id);
  });

  it("a search result cannot rename (v1 canRename: !fromSearch); the list row can", () => {
    expect(byId(threadMenuItems(card(), NOW, { fromSearch: true }).items, "rename")?.disabled).toBe(true);
    live(threadMenuItems(card(), NOW).items, "rename");
  });

  it("disables a snooze the host refuses: an open approval or a queued run (v1 canSnooze)", () => {
    for (const over of [{ needsYou: { kind: "approval", summary: "Run tests?" } }, { status: "queued" }]) {
      expect(byId(threadMenuItems(card(over), NOW).items, "snooze")?.disabled, JSON.stringify(over)).toBe(true);
    }
    // A question can be snoozed ("ask me later"), and so can a running thread.
    live(threadMenuItems(card({ needsYou: { kind: "question", summary: "Which file?" } }), NOW).items, "snooze");
    live(threadMenuItems(card({ status: "running" }), NOW).items, "snooze");
  });

  it("an automatically settled card (the host writes settledOverride settled) offers Reopen", () => {
    const { items } = threadMenuItems(card({ settledOverride: "settled" }), NOW);
    live(items, "unsettle");
    expect(byId(items, "unsettle")?.label).toBe("Reopen");
    expect(byId(items, "settle")).toBeUndefined();
    const activeItems = threadMenuItems(card({ settledOverride: "active" }), NOW).items;
    live(activeItems, "settle");
    expect(byId(activeItems, "settle")?.label).toBe("Mark done");
  });

  it("follows the card: pinned, settled, snoozed, auto-settle off, running", () => {
    const { items } = threadMenuItems(
      card({
        pinnedAt: "2026-11-30T07:00:00Z",
        settledOverride: "settled",
        snoozedUntil: "2026-11-30T10:00:00Z",
        autoSettleDisabledAt: "2026-11-30T06:00:00Z",
        status: "running",
      }),
      NOW,
    );
    expect(byId(items, "unpin")?.label).toBe("Unpin thread");
    expect(byId(items, "unsettle")?.label).toBe("Reopen");
    expect(byId(items, "unsnooze")?.label).toBe("Wake thread");
    expect(byId(items, "auto-settle:disabled")?.checked).toBe(true);
    // v1 disables archive while a run is going.
    expect(byId(items, "archive")?.disabled).toBe(true);
    // A snooze that has run out reads as awake.
    expect(byId(threadMenuItems(card({ snoozedUntil: "2026-11-30T08:59:00Z" }), NOW).items, "snooze")).toBeDefined();
  });

  it("copies a thread as a GOAT thread link", () => {
    expect(threadLinkMarkdown(card())).toBe("[Fix the build](goat-thread://v1/thr_1)");
  });

  it("runs each pick as its host command with the card's values", () => {
    const calls: unknown[][] = [];
    const rec = (name: string) => (...args: unknown[]) => { calls.push([name, ...args]); };
    const actions: ThreadMenuActions = {
      pin: rec("pin"), unpin: rec("unpin"), settle: rec("settle"), unsettle: rec("unsettle"), snooze: rec("snooze"), customSnooze: rec("customSnooze"),
      unsnooze: rec("unsnooze"), setAutoSettle: rec("setAutoSettle"), rename: rec("rename"), regenerateTitle: rec("regenerateTitle"), markUnread: rec("markUnread"),
      archive: rec("archive"), delete: rec("delete"), copy: rec("copy"), openProjectSettings: rec("openProjectSettings"),
    };
    const presets = resolveSnoozePresets(NOW);
    for (const id of ["pin", "unpin", "settle", "unsettle", "unsnooze", "auto-settle:enabled", "auto-settle:disabled", "rename", "regenerate-title", "archive", "copy-path", "copy-thread", "copy-thread-id", "project-settings", "delete", "mark-unread"]) {
      runThreadMenuPick(id, card(), presets, NOW, actions);
    }
    runThreadMenuPick("project-settings", card({ projectId: "proj-42" }), presets, NOW, actions);
    runThreadMenuPick("snooze:" + presets[0]!.id, card(), presets, NOW, actions);
    runThreadMenuPick("snooze:custom", card(), presets, NOW, actions);
    expect(calls).toEqual([
      ["pin"], ["unpin"], ["settle"], ["unsettle"], ["unsnooze"], ["setAutoSettle", true], ["setAutoSettle", false], ["rename"], ["regenerateTitle"], ["archive"],
      ["copy", "/w/app", "path"], ["copy", "[Fix the build](goat-thread://v1/thr_1)", "thread link"], ["copy", "thr_1", "thread ID"], ["openProjectSettings", null], ["delete"], ["markUnread"],
      ["openProjectSettings", "proj-42"],
      ["snooze", presets[0]!.snoozedUntil], ["customSnooze"],
    ]);
  });

  it("shows a title regeneration in progress as v1's disabled \"Regenerating…\"", () => {
    const item = byId(threadMenuItems(card({ titleRegeneration: { requestId: "r1" } }), NOW).items, "regenerate-title");
    expect(item?.label).toBe("Regenerating…");
    expect(item?.disabled).toBe(true);
    expect(byId(threadMenuItems(card(), NOW).items, "regenerate-title")?.label).toBe("Regenerate title");
  });

  it("reads custom snooze presets saved via updateSnoozeSettings, computes expected deadlines, and keeps Custom… intact", () => {
    const customPresets = [
      { kind: "after" as const, minutes: 90 },
      { kind: "after" as const, minutes: 25 },
      { kind: "at" as const, day: "tomorrow" as const, time: "08:15" },
    ];
    expect(updateSnoozeSettings({ snoozePresets: customPresets })).toBe(true);

    const { items, snoozePresets } = threadMenuItems(card(), NOW);
    const children = byId(items, "snooze")?.children ?? [];
    // Sorted soonest first (25m, 90m, tomorrow 08:15), with Custom… preserved at the end.
    expect(children.map((item) => item.id)).toEqual([
      "snooze:after:25",
      "snooze:after:90",
      "snooze:at:tomorrow:08:15",
      "snooze:custom",
    ]);
    for (const child of children) live(items, child.id);

    const calls: unknown[][] = [];
    const rec = (name: string) => (...args: unknown[]) => { calls.push([name, ...args]); };
    const actions: ThreadMenuActions = {
      pin: rec("pin"), unpin: rec("unpin"), settle: rec("settle"), unsettle: rec("unsettle"), snooze: rec("snooze"), customSnooze: rec("customSnooze"),
      unsnooze: rec("unsnooze"), setAutoSettle: rec("setAutoSettle"), rename: rec("rename"), regenerateTitle: rec("regenerateTitle"), markUnread: rec("markUnread"),
      archive: rec("archive"), delete: rec("delete"), copy: rec("copy"), openProjectSettings: rec("openProjectSettings"),
    };

    // Clicking a custom duration preset 2 minutes after menu open re-resolves from click time (pickNow + 25m).
    const pickNow = new Date(NOW.getTime() + 2 * 60_000);
    runThreadMenuPick("snooze:after:25", card(), snoozePresets, pickNow, actions);
    runThreadMenuPick("snooze:at:tomorrow:08:15", card(), snoozePresets, pickNow, actions);
    runThreadMenuPick("snooze:custom", card(), snoozePresets, pickNow, actions);

    const expectedAfter25 = new Date(pickNow.getTime() + 25 * 60_000).toISOString();
    const expectedTomorrow = snoozePresets.find((p) => p.id === "at:tomorrow:08:15")!.snoozedUntil;
    expect(calls).toEqual([
      ["snooze", expectedAfter25],
      ["snooze", expectedTomorrow],
      ["customSnooze"],
    ]);
  });

  it("keeps Custom… intact when snoozePresets is empty and respects client timestampFormat", () => {
    expect(updateSnoozeSettings({ snoozePresets: [] })).toBe(true);
    const emptyMenu = threadMenuItems(card(), NOW);
    expect(byId(emptyMenu.items, "snooze")?.children?.map((item) => item.id)).toEqual(["snooze:custom"]);
    live(emptyMenu.items, "snooze:custom");

    expect(updateSnoozeSettings({ snoozePresets: [{ kind: "after", minutes: 45 }] })).toBe(true);
    using _restore = __setClientSettingsForTests({ ...DEFAULT_CLIENT_SETTINGS, timestampFormat: "24-hour" });
    const { items, snoozePresets } = threadMenuItems(card(), NOW);
    const expectedTime = formatShortTimestamp(new Date(NOW.getTime() + 45 * 60_000).toISOString(), "24-hour");
    expect(snoozePresets[0]?.whenLabel).toBe(expectedTime);
    expect(byId(items, "snooze:after:45")?.detail).toBe(expectedTime);
  });
});

// AUDIT-SAME-PEN-UNIFIED-UX: the row menu of a thread on another machine copies a link that names that machine, and
// never opens this machine's Settings with that machine's project id.
describe("the menu of a thread on another machine", () => {
  const machine = { nodeId: "studio node", name: "Mac Studio" };
  const recorder = () => {
    const calls: unknown[][] = [];
    const actions = new Proxy({}, { get: (_t, name) => (...args: unknown[]) => { calls.push([String(name), ...args]); } }) as ThreadMenuActions;
    return { calls, actions };
  };

  it("Copy > Thread copies the machine-scoped link, which opens that machine's thread wherever it is pasted", () => {
    const remote = card({ machine, title: "Fix [the] build" });
    const markdown = threadLinkMarkdown(remote);
    expect(markdown).toBe("[Thread: Fix the build](thread:studio%20node:thr_1)");
    // The chat renderer reads the link as a scoped token naming the machine (MarkdownThreadLink opens it there).
    const href = /\]\((.+)\)$/.exec(markdown)?.[1] ?? "";
    const token = parseThreadLinkHref(href);
    expect(token).not.toBeNull();
    expect(parseScopedThreadLinkToken(token!)).toEqual({ host: "studio node", threadId: "thr_1" });
    const { calls, actions } = recorder();
    const { snoozePresets } = threadMenuItems(remote, NOW);
    runThreadMenuPick("copy-thread", remote, snoozePresets, NOW, actions);
    runThreadMenuPick("copy-thread-id", remote, snoozePresets, NOW, actions);
    expect(calls).toEqual([["copy", markdown, "thread link"], ["copy", "thr_1", "thread ID"]]);
    // A thread on this machine copies GOAT's thread link, with brackets in the title cleaned (formatThreadLink).
    expect(threadLinkMarkdown(card({ title: "Fix [the] build" }))).toBe("[Fix the build](goat-thread://v1/thr_1)");
  });

  it("Project settings stays disabled and does nothing: this machine has no settings page for another machine's project", () => {
    const fork = { canFork: true, canForkIntoWorktree: true, inWorktree: false, needsServerUpdate: false };
    const unknown = threadMenuItems(card({ machine, projectId: "proj-remote" }), NOW, { fork, remoteThreadCommands: null, remoteSideChatFork: null }).items;
    for (const id of ["pin", "rename", "fork"]) {
      expect(byId(unknown, id)?.disabled, id).toBe(true);
      expect(byId(unknown, id)?.detail, id).toBe(`${byId(unknown, id)?.label} on Mac Studio waits for GOAT 2 on this machine to report what it forwards`);
    }
    const remote = card({ machine, projectId: "proj-remote" });
    const forwarding = { remoteThreadCommands: true, remoteSideChatFork: true };
    const { items, snoozePresets } = threadMenuItems(remote, NOW, forwarding);
    expect(byId(items, "project-settings")).toMatchObject({ disabled: true, detail: "Project settings on Mac Studio isn't available yet · Settings > Projects lists this machine's projects only" });
    const { calls, actions } = recorder();
    runThreadMenuPick("project-settings", remote, snoozePresets, NOW, actions, forwarding);
    expect(calls).toEqual([]);
    // A thread on this machine still opens its project's settings.
    live(threadMenuItems(card({ projectId: "proj-local" }), NOW).items, "project-settings");
    runThreadMenuPick("project-settings", card({ projectId: "proj-local" }), snoozePresets, NOW, actions);
    expect(calls).toEqual([["openProjectSettings", "proj-local"]]);
  });
});

describe("New thread on this branch for a thread on another machine (goat2_remote_actions_parity S3)", () => {
  afterEach(() => { __resetNewThreadDraftForTests(); });

  it("is live and targets the new-thread draft at the thread's machine, project, branch and worktree", () => {
    const machine = { nodeId: "studio-node", name: "mac-studio" };
    const remote = card({ machine, projectId: "proj-r", workspace: { branch: "feature/remote", worktreePath: "/r/wt", preparation: null } } as Partial<Goat2SidebarCard>);
    const { items, snoozePresets } = threadMenuItems(remote, NOW);
    live(items, "new-thread-on-branch");
    expect(byId(items, "new-thread-on-branch")?.detail).toBeUndefined();
    let branchAsked: string | null = null;
    const actions = new Proxy({}, { get: (_t, name) => name === "newThreadOnBranch" ? (b: string) => { branchAsked = b; } : () => {} }) as ThreadMenuActions;
    runThreadMenuPick("new-thread-on-branch", remote, snoozePresets, NOW, actions);
    expect(branchAsked).toBe("feature/remote");
    startSidebarThreadOnBranch(remote, "feature/remote", null);
    applyNewThreadDefault(readNewThreadDraft().generation, { kind: "local", source: "last" });
    const draft = readNewThreadDraft();
    expect(draft.machine).toEqual(machine);
    expect(draft.projectId).toBe("proj-r");
    expect(draft.workspace).toMatchObject({ branch: "feature/remote", worktreePath: "/r/wt", envMode: "worktree" });
  });
});

describe("pinned reorder across machines (S4 review P2, v1 checkThreadOperations Sidebar.tsx:678-688)", () => {
  it("writes nothing and says why when a remote pin is not forwarded by this host", () => {
    const toasts: unknown[] = [];
    const spy = vi.spyOn(toastManager, "add").mockImplementation((t) => { toasts.push(t); return "t"; });
    const machine = { nodeId: "studio-node" };
    expect(pinnedReorderAllowed(null, [null, undefined])).toBe(true);
    expect(pinnedReorderAllowed({ remoteMoreThreadCommands: () => true }, [null, machine])).toBe(true);
    expect(toasts).toEqual([]);
    expect(pinnedReorderAllowed({ remoteMoreThreadCommands: () => false }, [null, machine])).toBe(false);
    expect(pinnedReorderAllowed({ remoteMoreThreadCommands: () => null }, [machine])).toBe(false);
    expect(toasts).toHaveLength(2);
    expect(toasts[0]).toMatchObject({ title: "Thread action unavailable", description: "This connection cannot change one or more selected threads." });
    spy.mockRestore();
  });

  it("F-6: dispatches machine-scoped threadKey for Find on a remote thread", () => {
    const remote = card({ id: "thr_remote", machine: { nodeId: "studio-node", name: "mac-studio" } });
    const received: string[] = [];
    const target = new EventTarget();
    const prevWindow = (globalThis as { window?: unknown }).window;
    const prevCustomEvent = (globalThis as { CustomEvent?: unknown }).CustomEvent;
    const listener = (event: Event) => {
      received.push((event as CustomEvent<string>).detail);
    };
    target.addEventListener("goat2-open-find-thread", listener);
    (globalThis as { window?: unknown }).window = target;
    if (typeof prevCustomEvent === "undefined") {
      (globalThis as { CustomEvent?: unknown }).CustomEvent = class<T> extends Event {
        readonly detail: T;
        constructor(type: string, init?: { detail: T }) {
          super(type);
          this.detail = init!.detail;
        }
      };
    }
    try {
      const actions = new Proxy({}, { get: () => () => {} }) as ThreadMenuActions;
      runThreadMenuPick("find", remote, [], NOW, actions);
      expect(received).toEqual([threadKey("thr_remote", { nodeId: "studio-node" })]);
    } finally {
      target.removeEventListener("goat2-open-find-thread", listener);
      if (prevWindow === undefined) delete (globalThis as { window?: unknown }).window;
      else (globalThis as { window?: unknown }).window = prevWindow;
      if (prevCustomEvent === undefined) delete (globalThis as { CustomEvent?: unknown }).CustomEvent;
    }
  });
});

describe("active-thread context menu shortcut hints", () => {
  const findItem = (
    items: ReturnType<typeof threadMenuItems>["items"],
    id: string,
  ): (typeof items)[number] | undefined => {
    for (const item of items) {
      if (item.id === id) return item;
      if (item.children) {
        const nested = findItem(item.children, id);
        if (nested) return nested;
      }
    }
    return undefined;
  };

  it("attaches resolved shortcut labels only for the active thread and omits them for inactive rows", () => {
    const active = threadMenuItems(card(), NOW, { isActiveThread: true }).items;
    expect(findItem(active, "find")?.detail).toBeTruthy();
    expect(findItem(active, "pin")?.detail).toBeTruthy();
    expect(findItem(active, "rename")?.detail).toBeTruthy();
    expect(active.find((item) => item.id === "copy-thread")?.detail).toBeTruthy();

    const inactive = threadMenuItems(card(), NOW, { isActiveThread: false }).items;
    expect(findItem(inactive, "find")?.detail).toBeUndefined();
    expect(findItem(inactive, "pin")?.detail).toBeUndefined();
    expect(findItem(inactive, "rename")?.detail).toBeUndefined();
    expect(inactive.find((item) => item.id === "copy-thread")?.detail).toBeUndefined();
  });

  it("never places shortcut hints on disabled rename (fromSearch) or remote-disabled items", () => {
    const fromSearch = threadMenuItems(card(), NOW, { isActiveThread: true, fromSearch: true }).items;
    expect(findItem(fromSearch, "rename")?.disabled).toBe(true);
    expect(findItem(fromSearch, "rename")?.detail).toBeUndefined();

    const remoteDisabled = threadMenuItems(
      card({ machine: { nodeId: "studio-node", name: "mac-studio" } }),
      NOW,
      { isActiveThread: true, remoteThreadCommands: false },
    ).items;
    const remotePin = findItem(remoteDisabled, "pin");
    expect(remotePin?.disabled).toBe(true);
    expect(remotePin?.detail).toContain("mac-studio");
  });
});
