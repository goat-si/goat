import { localizeHostError } from "../i18n/hostErrors";
import { effectiveThreadCwd } from "../host/threadCwd.ts";
// GOAT 2 seam (P5-T; owner 2026-11-30: port v1's sidebar thread context menu fully): the row menu is v1's
// buildThreadActionMenuItems (lifted verbatim, components/threadActionMenu.logic.ts) over a host card, drawn by v1's
// showContextMenuFallback (GOAT 2 has no native menu bridge). Items whose host command does not exist yet stay in
// v1's place, disabled, with GOAT 2's "comes with a later update" note (never hidden). Items v1 shows only behind a
// capability GOAT 2 does not have (bot follow, promote, find, branch, fork, SSH, guest share, turn into project,
// project filter) stay off, as v1 leaves them off for a server without them. A thread on another machine filters by the
// project here it shows under (remoteCardGroupOf), copies a link naming its machine, and keeps Project settings
// disabled: Settings > Projects edits this machine's projects only (settingsScope.tsx SETTINGS_DEVICE_ONLY_PATHS).
import { EnvironmentId, ProjectId, type ContextMenuItem, type SnoozePresetSetting } from "@goat2/contracts";
import { hasDisplayParent } from "./threadParent.ts";
import { threadLinkMarkdown } from "./threadLinkMarkdown.ts";
import type { TimestampFormat } from "@goat2/contracts/settings";
import { scopeProjectRef } from "@goat2/client/scoped-refs";
import { threadRuntimeCanArchive, type EnvironmentThreadShell } from "@goat2/client/runtime/state/models";
import type { HostClient } from "../host/client.ts";
import { remoteActionDetail, remoteProjectSettingsDetail } from "../host/remoteAction.ts";
import type { Goat2SidebarCard as ThreadCard } from "./cardShell.ts";
import { cardRunGoing } from "../host/cardSelectors.ts";
import { cardSnoozed } from "../host/cardSnooze.ts";
import { confirmClearSession } from "../threads/clearSessionConfirm.ts";
import { threadKey } from "../host/threadIdentity.ts";
import { canSnooze } from "@goat2/client/runtime/state/threadSettled";
import { pickSnoozePreset, resolveSnoozePresets, type SnoozePreset } from "@goat2/client/snooze-presets";
import { canStopSidebarDelegatedChild, isSidebarDelegatedChildThread } from "../components/Sidebar.logic.ts";
import {
  buildThreadActionMenuItems,
  type ThreadActionMenuId,
  type ThreadForkMenuState,
} from "../components/threadActionMenu.logic.ts";
import { toastManager } from "../components/ui/toast.tsx";
import { showContextMenuFallback } from "../contextMenuFallback.ts";
import { changeTopSections, readTopSections } from "./topSections.ts";
import { loadThreadSectionMenu } from "../orchestration/lazy.ts";
import type { SectionCommandPort } from "../orchestration/sectionMenu.ts";
import { requestCustomSnooze } from "../components/CustomSnoozeDialogHost.tsx";
import type { SidebarProjectSnapshot } from "../sidebarProjectGrouping.ts";
import type { RepositoryIdentity, ThreadGroup } from "@goat2/contracts-rs";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";
import { forkOperation } from "../forkOperation.ts";
import { remoteCardGroupOf } from "./sidebarProjects.ts";
import { beginNewThreadDraft, setNewThreadWorkspace, targetNewThread } from "../newThreadDraft.ts";
import { currentPalettePort } from "../palette/palettePort.ts";
import { openThreadFindForId } from "../timeline/openThreadFind.ts";
import { formatShortTimestamp } from "../timestampFormat.ts";
import { getClientSettings } from "../hooks/useSettings.ts";
import { getSnoozeSettings } from "../generalSnoozePrefs.ts";
import { webT } from "../i18n/index.ts";
import { shortcutLabelForCommand } from "../keybindings.ts";
import { getResolvedKeybindings } from "../keybindingsStore.ts";
import { cloudAgentsOn } from "../cloud-agents/cloudAgentsFlag.ts";
import { popOutThread, threadPopoutRefOf, threadPopoutsBridge } from "../desktop/threadPopouts.ts";
import "../i18n/groups/threadMenu.ts";

function activeThreadShortcutLabels(): Partial<Record<ThreadActionMenuId, string | null>> {
  const keybindings = getResolvedKeybindings();
  const pin = shortcutLabelForCommand(keybindings, "thread.pin");
  const settle = shortcutLabelForCommand(keybindings, "thread.settle");
  return {
    find: shortcutLabelForCommand(keybindings, "chat.find"),
    pin,
    unpin: pin,
    settle,
    unsettle: settle,
    rename: shortcutLabelForCommand(keybindings, "thread.rename"),
    "copy-thread": shortcutLabelForCommand(keybindings, "thread.copyReference"),
  };
}

/** GOAT 2's note on a menu item whose host command comes later (settings/MachinesSettingsPage.tsx wording). */
const laterUpdate = () => webT("threadMenu.laterUpdate");

// "project-settings": no host forwards it, so on a remote card it is always disabled and its pick does nothing (this
// machine's Settings would open with another machine's project id).
const REMOTE_ACTIONS = new Set<string>([
  "pin", "unpin", "settle", "unsettle", "snooze", "unsnooze", "auto-settle",
  "rename", "regenerate-title", "clear-session", "fork", "fork:current",
  "fork:worktree", "project-settings",
]);
const isRemoteAction = (id: string) => REMOTE_ACTIONS.has(id) || id.startsWith("snooze:") || id.startsWith("auto-settle:");
/** What a host with remoteThreadCommands forwards to a remote thread (REMOTE_THREAD_OPS); the rest stays disabled. */
const FORWARDED_ACTIONS = new Set<string>(["pin", "unpin", "settle", "unsettle", "snooze", "unsnooze", "auto-settle", "rename", "regenerate-title", "clear-session"]);
const isForwardedAction = (id: string) => FORWARDED_ACTIONS.has(id) || id.startsWith("snooze:") || id.startsWith("auto-settle:");
/** Created on the thread's machine by a host with remoteSideChatFork (fork_thread with machine). */
const FORK_ACTIONS = new Set<string>(["fork", "fork:current", "fork:worktree"]);

/** What this host forwards to a remote thread's machine (host status flags; null until a host status arrives). */
export interface RemoteThreadForwarding {
  readonly remoteThreadCommands?: boolean | null;
  readonly remoteSideChatFork?: boolean | null;
}

function remoteActionRuns(id: string, forwarding: RemoteThreadForwarding): boolean {
  return (forwarding.remoteThreadCommands === true && isForwardedAction(id)) || (forwarding.remoteSideChatFork === true && FORK_ACTIONS.has(id));
}

function disableRemoteActions(items: ReadonlyArray<ContextMenuItem<ThreadActionMenuId>>, machine: { readonly name: string }, forwarding: RemoteThreadForwarding): ContextMenuItem<ThreadActionMenuId>[] {
  return items.map((item) => ({
    ...item,
    ...(isRemoteAction(item.id) && !remoteActionRuns(item.id, forwarding)
      ? {
        disabled: true,
        detail: item.id === "project-settings"
          ? remoteProjectSettingsDetail(item.label, machine)
          : remoteActionDetail(item.label, machine, FORK_ACTIONS.has(item.id) ? forwarding.remoteSideChatFork : forwarding.remoteThreadCommands),
      }
      : {}),
    ...(item.children ? { children: disableRemoteActions(item.children, machine, forwarding) } : {}),
  }));
}

/** v1 menu items without a live GOAT 2 handler yet (all sidebar thread actions are now wired). */
const LATER: ReadonlySet<ThreadActionMenuId> = new Set();

function laterDisabled(items: ReadonlyArray<ContextMenuItem<ThreadActionMenuId>>): ContextMenuItem<ThreadActionMenuId>[] {
  return items.map((item) => (LATER.has(item.id) ? { ...item, disabled: true, detail: laterUpdate() } : item));
}

/** A snoozed card: the one rule every screen uses (host/cardSnooze.ts, the host's rules.rs is_snoozed, v1
 * effectiveSnoozed), so a thread a newer question or a failure woke offers Snooze, not Wake. */
export function cardIsSnoozed(card: ThreadCard, now: Date): boolean {
  return cardSnoozed(card, now.getTime());
}

/** A settled card. The host writes settledOverride "settled" for a manual settle and for automatic settlement alike
 * (thread_actions/mod.rs settle(), called by the auto-settle sweep too), as v1 does (Sidebar.logic.ts:1066 reads only
 * settledOverride). */
export function cardIsSettled(card: ThreadCard): boolean {
  return card.settledOverride === "settled";
}

/** v1 canSnooze (threadSettled.ts:130) over the host card: an open request other than a question, or a queued run,
 * refuses the snooze (the host refuses both: thread_actions/mod.rs Snooze), so the menu does not offer it. */
export function cardCanSnooze(card: ThreadCard, now: Date): boolean {
  const kind = card.needsYou?.kind ?? null;
  return canSnooze(
    {
      hasPendingApprovals: kind !== null && kind !== "question",
      hasPendingUserInput: kind === "question",
      pendingSubagentRequest: null,
      runtime: card.status === "queued" ? { status: "queued" } : null,
    },
    { now: now.toISOString() },
  );
}

type WorkspaceWithWorktree = NonNullable<ThreadCard["workspace"]> & {
  readonly worktreePath?: string | null | undefined;
};

/** Reads a card's worktreePath when present on the host ThreadCard workspace payload. */
export function workspaceWorktreePath(card: ThreadCard): string | null {
  const ws = card.workspace as WorkspaceWithWorktree | null | undefined;
  return typeof ws?.worktreePath === "string" && ws.worktreePath.length > 0 ? ws.worktreePath : null;
}

/** Builds v1's ThreadForkMenuState for a GOAT 2 thread card (mirrors useForkPaletteItems.tsx). */
export function threadForkMenuState(
  card: ThreadCard,
  options: { readonly connected?: boolean; readonly forking?: boolean } = {},
): ThreadForkMenuState | null {
  if (card.sideChatOf || card.kind === "bot") return null;
  const worktreePath = workspaceWorktreePath(card);
  const inWorktree = worktreePath !== null;
  const canForkIntoWorktree = Boolean(card.workspace?.branch || inWorktree || card.projectId !== null);
  return {
    canFork: (options.connected ?? true) && options.forking !== true,
    canForkIntoWorktree,
    inWorktree,
    needsServerUpdate: false,
  };
}

export type DelegatedChildMenuId = "open" | "stop" | "archive" | "delete";

/** Context menu items for an open delegated subagent row (v1 Sidebar.tsx:2374-2402). */
export function delegatedChildMenuItems(
  shell: EnvironmentThreadShell,
  options: { readonly isStopping?: boolean; readonly canStop?: boolean } = {},
): ReadonlyArray<ContextMenuItem<DelegatedChildMenuId>> {
  return [
    { id: "open", label: webT("sidebar.childMenu.open") },
    ...((options.canStop ?? canStopSidebarDelegatedChild(shell))
      ? [{ id: "stop" as const, label: webT("sidebar.childMenu.stop"), disabled: options.isStopping === true }]
      : []),
    ...(isSidebarDelegatedChildThread(shell)
      ? [
          { id: "archive" as const, label: webT("sidebar.childMenu.archive"), disabled: !threadRuntimeCanArchive(shell.runtime) },
          // A worker the bot or an agent started can be deleted too, a failed one included (#5893).
          { id: "delete" as const, label: webT("sidebar.childMenu.delete"), destructive: true, disabled: !threadRuntimeCanArchive(shell.runtime) },
        ]
      : []),
  ];
}

/** Confirmation toast title for sidebar clipboard copy actions. */
export function copyToastTitle(what: string): string {
  switch (what) {
    case "path":
      return webT("sidebar.copied.path");
    case "branch":
      return webT("sidebar.copied.branch");
    case "thread link":
      return webT("sidebar.copied.thread");
    case "thread ID":
      return webT("sidebar.copied.threadId");
    default:
      return webT("sidebar.copied.other");
  }
}

/** The row's menu for one card: v1's items with GOAT 2's capabilities; the snooze presets it offers come back too.
 * A search result cannot rename (v1 Sidebar.tsx:2496 canRename: !fromSearch; the editor lives on the list row). */
export function threadMenuItems(
  card: ThreadCard,
  now: Date,
  options: {
    readonly fromSearch?: boolean;
    readonly allowRename?: boolean;
    readonly presets?: ReadonlyArray<SnoozePresetSetting>;
    readonly timestampFormat?: TimestampFormat;
    readonly projectFilter?: { readonly label: string; readonly isActive: boolean } | null;
    readonly fork?: ThreadForkMenuState | null;
    /** The host forwards rename/settle/snooze/pin of a remote thread to its machine (host status remoteThreadCommands). */
    readonly remoteThreadCommands?: boolean | null;
    /** The host forwards a remote thread's fork to its machine (host status remoteSideChatFork). */
    readonly remoteSideChatFork?: boolean | null;
    /** True when the menu belongs to the currently active thread, so active-thread keyboard shortcuts apply. */
    readonly isActiveThread?: boolean;
    /** Workers or launched threads belong to this one: offers to delete the finished ones. */
    readonly threadsBelow?: boolean;
  } = {},
): { readonly items: ReadonlyArray<ContextMenuItem<ThreadActionMenuId>>; readonly snoozePresets: ReadonlyArray<SnoozePreset> } {
  const presetSettings = options.presets ?? getSnoozeSettings().snoozePresets;
  const timestampFormat = options.timestampFormat ?? getClientSettings().timestampFormat;
  const formatTime = (date: Date) => formatShortTimestamp(date.toISOString(), timestampFormat);
  const snoozePresets = resolveSnoozePresets(now, { presets: presetSettings, formatTime });
  const running = card.status === "running";
  const runGoing = cardRunGoing(card);
  const branch = card.workspace?.branch?.trim() ? card.workspace.branch : null;
  const items = buildThreadActionMenuItems({
    canOperate: true,
    canFind: true,
    canRename: options.allowRename ?? (options.fromSearch !== true),
    branch,
    projectFilter: options.projectFilter ?? null,
    fork: options.fork ?? null,
    isPinned: card.pinnedAt != null,
    isSettled: cardIsSettled(card),
    autoSettleEnabled: card.autoSettleDisabledAt == null,
    isSnoozed: cardIsSnoozed(card, now),
    canSnoozeNow: cardCanSnooze(card, now),
    // v1 Sidebar.tsx:2460: a request in progress shows "Regenerating…", disabled.
    isRegeneratingTitle: card.titleRegeneration != null,
    // v1 disables archive while a run is going (archive rejects attached providers).
    isRunning: running,
    canSettleNow: !runGoing,
    // Live client-side read state (useReadBaselines / ThreadMode); hidden while running by buildThreadActionMenuItems.
    hasCompletedRun: true,
    supports: { settlement: true, autoSettleOptOut: true, snooze: true, pinning: true, titleRegeneration: true },
    snoozePresets,
    ...(options.isActiveThread ? { shortcutLabels: activeThreadShortcutLabels() } : {}),
  });
  // GOAT 2 calls them chats (owner 2026-12-11): v1's "New thread on <branch>" reads "New chat on <branch>".
  const labelled = items.map((item) =>
    item.id === "new-thread-on-branch" && branch ? { ...item, label: webT("sidebar.menu.newChatOnBranch", { branch }) } : item,
  );
  const served = card.machine ? disableRemoteActions(laterDisabled(labelled), card.machine, options) : laterDisabled(labelled);
  const clearItem: ContextMenuItem<ThreadActionMenuId> = {
    id: "clear-session" as ThreadActionMenuId,
    label: webT("sidebar.menu.clearSession"),
    icon: "rotate-ccw",
    ...(card.machine && options.remoteThreadCommands !== true ? { disabled: true } : {}),
  };
  // P15: the desktop app shows the thread in its own window (a local or a remote thread alike).
  const popOutItem: ContextMenuItem<ThreadActionMenuId> | null = threadPopoutsBridge()
    ? { id: THREAD_MENU_POP_OUT_ID, label: webT("popout.menu.popOut"), icon: "external-link" }
    : null;
  const below: ContextMenuItem<ThreadActionMenuId>[] = options.threadsBelow
    ? [{ id: "delete-finished", label: webT("sidebar.menu.deleteFinished"), icon: "trash", destructive: true }]
    : [];
  // #7315: files the thread under a project. A side chat goes with its main thread, a worker with its parent.
  const move: ContextMenuItem<ThreadActionMenuId>[] = threadMayMove(card)
    ? [{ id: THREAD_MENU_MOVE_ID, label: webT("sidebar.menu.move"), icon: "folder-tree", children: [{ id: "move-to-project" as ThreadActionMenuId, label: webT("threadMenu.moveToProject"), icon: "folder" }] }]
    : [];
  return { items: arrangeThreadMenu([...served, ...move, clearItem, ...(popOutItem ? [popOutItem] : []), ...below]), snoozePresets };
}

/** The id of the row menu's "Move" submenu (a container merging section + parent actions). */
export const THREAD_MENU_MOVE_ID = "move" as ThreadActionMenuId;
/** The id of the row menu's "More" submenu (a container: it never comes back from the menu as a pick). */
export const THREAD_MENU_MORE_ID = "more" as ThreadActionMenuId;
/** The desktop app's "Pop out thread" (P15), offered only where window.goat2Desktop.threadPopouts exists. */
export const THREAD_MENU_POP_OUT_ID = "pop-out" as ThreadActionMenuId;

// GOAT 2 Phase 08+ row menu layout (max 12 top-level items across 4 groups):
// State (4: Pin/Unpin, Mark done/Reopen, Snooze/Wake, Rename),
// Work (2: Fork, Pop out),
// Organise (4: Move▸, Copy thread link, Copy▸, More▸ always last),
// Lifecycle (2: Archive, Delete).
// Any item not placed here (a later v1 action) lands in More, so nothing becomes unreachable.
const QUICK_STATE: ReadonlyArray<ReadonlyArray<string>> = [["pin", "unpin"], ["settle", "unsettle"], ["snooze", "unsnooze"], ["rename"]];
const WORK: ReadonlyArray<ReadonlyArray<string>> = [["fork", "fork:current"], ["pop-out"]];
const MORE_ORDER: ReadonlyArray<string> = [
  "find", "new-thread-on-branch", "clear-session", "regenerate-title",
  "mark-unread", "filter-by-project", "auto-settle", "project-settings",
];
const LIFECYCLE: ReadonlyArray<ReadonlyArray<string>> = [["archive"], ["delete"]];
const COPY_ORDER: ReadonlyArray<string> = ["copy-thread-id", "copy-path", "copy-branch"];
const COPY_ICONS: Readonly<Record<string, string>> = { "copy-thread": "link", "copy-thread-id": "hash", "copy-path": "folder", "copy-branch": "git-branch" };

/** Arranges the row menu's items into GOAT 2's 4-group layout (State, Work, Organise, Lifecycle; max 12 rows). */
export function arrangeThreadMenu(
  items: ReadonlyArray<ContextMenuItem<ThreadActionMenuId>>,
): ContextMenuItem<ThreadActionMenuId>[] {
  const byId = new Map<string, ContextMenuItem<ThreadActionMenuId>>(items.map((item) => [item.id, item]));
  const placed = new Set<string>();
  const take = (ids: ReadonlyArray<string>) => {
    for (const id of ids) {
      const item = byId.get(id);
      if (item && !placed.has(id)) {
        placed.add(id);
        return item;
      }
    }
    return null;
  };
  const group = (slots: ReadonlyArray<ReadonlyArray<string>>) =>
    slots.flatMap((ids) => {
      const item = take(ids);
      return item ? [item] : [];
    });
  const quick = group(QUICK_STATE);
  const work = group(WORK);
  const organise: ContextMenuItem<ThreadActionMenuId>[] = [];
  const moveItem = take(["move"]);
  if (moveItem) organise.push(moveItem);
  const topCopyThread = take(["copy-thread"]);
  const copyItem = take(["copy"]);
  const splitCopy = copyItem ? splitCopySubmenu(copyItem) : { promoted: null, submenu: null };
  const promotedCopyThread = topCopyThread ? formatCopyThreadLink(topCopyThread) : splitCopy.promoted;
  if (promotedCopyThread) organise.push(promotedCopyThread);
  if (splitCopy.submenu) organise.push(splitCopy.submenu);
  const lifecycle = group(LIFECYCLE);
  const moreChildren = [
    ...MORE_ORDER.flatMap((id) => {
      const item = take([id]);
      return item ? [item] : [];
    }),
    ...items.filter((item) => !placed.has(item.id)),
  ];
  if (moreChildren.length > 0) {
    organise.push({
      id: THREAD_MENU_MORE_ID,
      label: webT("sidebar.menu.more"),
      icon: "more-horizontal",
      children: moreChildren.map((item) => ({ ...item, separatorBefore: false })),
    });
  }
  return [quick, work, organise, lifecycle]
    .filter((rows) => rows.length > 0)
    .flatMap((rows, groupIndex) =>
      rows.map((item, index) => ({ ...item, separatorBefore: groupIndex > 0 && index === 0 })),
    );
}

/** Formats the promoted 1st-class Copy thread link item with its link icon and localized label. */
function formatCopyThreadLink(
  item: ContextMenuItem<ThreadActionMenuId>,
): ContextMenuItem<ThreadActionMenuId> {
  return {
    ...item,
    label: webT("sidebar.menu.copyThreadLink"),
    icon: COPY_ICONS["copy-thread"] ?? item.icon ?? "link",
    separatorBefore: false,
  };
}

/**
 * Promotes `copy-thread` (the thread link that pastes as a clickable thread chip) out of `Copy ▸`
 * to a 1st-class top-level item, keeping Thread ID, Path, and Branch inside `Copy ▸` and dropping
 * `Copy ▸` cleanly if no remaining copy items exist.
 */
function splitCopySubmenu(item: ContextMenuItem<ThreadActionMenuId>): {
  readonly promoted: ContextMenuItem<ThreadActionMenuId> | null;
  readonly submenu: ContextMenuItem<ThreadActionMenuId> | null;
} {
  let promoted: ContextMenuItem<ThreadActionMenuId> | null = null;
  const remaining: ContextMenuItem<ThreadActionMenuId>[] = [];
  for (const child of item.children ?? []) {
    if (child.id === "copy-thread" && promoted === null) {
      promoted = formatCopyThreadLink(child);
    } else {
      remaining.push(child);
    }
  }
  if (remaining.length === 0) {
    return { promoted, submenu: null };
  }
  const sorted = [...remaining].sort((a, b) => rank(COPY_ORDER, a.id) - rank(COPY_ORDER, b.id));
  return {
    promoted,
    submenu: {
      ...item,
      children: sorted.map((child) => {
        const icon = COPY_ICONS[child.id] ?? child.icon;
        return {
          ...child,
          ...(icon !== undefined ? { icon } : {}),
        };
      }),
    },
  };
}

function rank(order: ReadonlyArray<string>, id: string): number {
  const index = order.indexOf(id);
  return index < 0 ? order.length : index;
}

/** Drops the given ids at any depth (the global agent hides some), and a submenu left empty. */
export function withoutThreadMenuIds(
  items: ReadonlyArray<ContextMenuItem<ThreadActionMenuId>>,
  hidden: ReadonlySet<string>,
): ContextMenuItem<ThreadActionMenuId>[] {
  return items.flatMap((item) => {
    if (hidden.has(item.id)) return [];
    if (!item.children) return [item];
    const children = withoutThreadMenuIds(item.children, hidden);
    return children.length > 0 ? [{ ...item, children }] : [];
  });
}

/** The project group a card's "Filter by project" scopes to: its own project here, or for a thread on another machine
 * the group it shows under (remoteCardGroupOf, as the list scope and the Projects view place it); null when none. */
export function threadMenuProjectGroup(card: ThreadCard, projectGroups: ReadonlyArray<SidebarProjectSnapshot>): SidebarProjectSnapshot | null {
  if (card.machine) return remoteCardGroupOf(card, projectGroups);
  if (card.projectId === null) return null;
  return projectGroups.find((project) =>
    project.memberProjectRefs.some((ref) => ref.environmentId === GOAT2_ENVIRONMENT_ID && ref.projectId === card.projectId),
  ) ?? null;
}

/** What a menu pick does: the host commands and the row's own actions. */
export interface ThreadMenuActions {
  readonly pin: () => void;
  readonly unpin: () => void;
  readonly settle: () => void;
  readonly unsettle: () => void;
  readonly snooze: (snoozedUntil: string) => void;
  /** v1 "Custom…" (Sidebar.tsx:2524-2534): v1's custom snooze dialog (requestCustomSnooze), then snooze when chosen. */
  readonly customSnooze: () => void;
  readonly unsnooze: () => void;
  readonly setAutoSettle: (enabled: boolean) => void;
  readonly rename: () => void;
  readonly regenerateTitle: () => void;
  readonly markUnread?: (() => void) | undefined;
  readonly clearSession?: (() => void) | undefined;
  readonly archive: () => void;
  readonly delete: () => void;
  readonly deleteFinished?: (() => void) | undefined;
  readonly moveToProject?: (() => void) | undefined;
  readonly copy: (text: string, what: string) => void;
  readonly openProjectSettings: (projectId: string | null) => void;
  readonly fork?: ((mode: "current" | "worktree") => void) | undefined;
  readonly newThreadOnBranch?: ((branch: string) => void) | undefined;
  readonly filterByProject?: (() => void) | undefined;
}

/** v1 Sidebar.tsx:2530-2690 (handleThreadContextMenu after the pick): run the picked item. Disabled items never come
 * back from the menu; an id GOAT 2 does not serve does nothing. A remote card's action runs only when this host forwards
 * it to the card's machine (the same rule threadMenuItems uses to enable it); otherwise it does nothing. */
export function runThreadMenuPick(
  picked: string,
  card: ThreadCard,
  snoozePresets: ReadonlyArray<SnoozePreset>,
  now: Date,
  actions: ThreadMenuActions,
  options: {
    readonly presets?: ReadonlyArray<SnoozePresetSetting>;
    readonly timestampFormat?: TimestampFormat;
    /** The host forwards rename/settle/snooze/pin of a remote thread to its machine (host status remoteThreadCommands). */
    readonly remoteThreadCommands?: boolean | null;
    /** The host forwards a remote thread's fork to its machine (host status remoteSideChatFork). */
    readonly remoteSideChatFork?: boolean | null;
    /** True when the menu belongs to the currently active thread, so active-thread keyboard shortcuts apply. */
    readonly isActiveThread?: boolean;
  } = {},
): void {
  if (card.machine && isRemoteAction(picked) && !remoteActionRuns(picked, options)) return;
  if (picked.startsWith("snooze:")) {
    if (picked === "snooze:custom") return actions.customSnooze();
    const presetSettings = options.presets ?? getSnoozeSettings().snoozePresets;
    const timestampFormat = options.timestampFormat ?? getClientSettings().timestampFormat;
    const formatTime = (date: Date) => formatShortTimestamp(date.toISOString(), timestampFormat);
    const preset = pickSnoozePreset({
      shown: snoozePresets,
      id: picked.slice("snooze:".length),
      now,
      presets: presetSettings,
      formatTime,
    });
    if (preset) actions.snooze(preset.snoozedUntil);
    return;
  }
  switch (picked) {
    case "find": {
      const key = threadKey(card.id, card.machine);
      openThreadFindForId(key);
      window.dispatchEvent(new CustomEvent("goat2-open-find-thread", { detail: key }));
      return;
    }
    case "fork:current": return actions.fork?.("current");
    case "fork:worktree": return actions.fork?.("worktree");
    case "clear-session": return actions.clearSession?.();
    case "pop-out": return void popOutThread(threadPopoutRefOf(card));
    case "new-thread-on-branch": {
      const branch = card.workspace?.branch?.trim();
      if (branch) actions.newThreadOnBranch?.(branch);
      return;
    }
    case "filter-by-project": return actions.filterByProject?.();
    case "pin": return actions.pin();
    case "unpin": return actions.unpin();
    case "settle": return actions.settle();
    case "unsettle": return actions.unsettle();
    case "unsnooze": return actions.unsnooze();
    case "auto-settle:enabled":
    case "auto-settle:disabled":
      return actions.setAutoSettle(picked === "auto-settle:enabled");
    case "rename": return actions.rename();
    case "regenerate-title": return actions.regenerateTitle();
    case "mark-unread":
      if (actions.markUnread) actions.markUnread();
      else window.dispatchEvent(new CustomEvent("goat2-mark-thread-unread", { detail: threadKey(card.id, card.machine) }));
      return;
    case "archive": return actions.archive();
    case "delete": return actions.delete();
    case "delete-finished": return actions.deleteFinished?.();
    case "move-to-project": return actions.moveToProject?.();
    case "copy-path": {
      const cwd = effectiveThreadCwd(card);
      if (cwd) actions.copy(cwd, "path");
      return;
    }
    case "copy-branch": {
      const branch = card.workspace?.branch?.trim();
      if (branch) actions.copy(branch, "branch");
      return;
    }
    case "copy-thread": return actions.copy(threadLinkMarkdown(card), "thread link");
    case "copy-thread-id": return actions.copy(card.id, "thread ID");
    case "project-settings": return actions.openProjectSettings(card.projectId);
    default: return;
  }
}

function copyFailedMessage(what: string): string {
  switch (what) {
    case "path":
      return webT("thread.copy.couldNot.path");
    case "branch":
      return webT("thread.copy.couldNot.branch");
    case "thread link":
      return webT("thread.copy.couldNot.threadLink");
    case "thread ID":
      return webT("thread.copy.couldNot.threadId");
    default:
      return webT("thread.copy.clipboardUnavailable");
  }
}

/** Copies text to the clipboard and shows a confirmation toast (or notifies onError when unavailable). */
export function copySidebarText(text: string, what: string, onError: (message: string) => void): void {
  const failed = () => onError(copyFailedMessage(what));
  if (typeof navigator === "undefined" || !navigator.clipboard) {
    failed();
    return;
  }
  navigator.clipboard.writeText(text).then(
    () => {
      toastManager.add({ type: "success", title: copyToastTitle(what), description: text });
    },
    failed,
  );
}

/** Forks a thread via live host `fork_thread` and navigates to the new thread (mirrors useForkPaletteItems.tsx). */
export async function forkSidebarThread(input: {
  readonly client: Pick<HostClient, "command"> | null;
  readonly threadId: string;
  readonly mode: "current" | "worktree";
  readonly onOpenThread: (threadId: string) => void;
}): Promise<boolean> {
  if (!input.client) {
    toastManager.add({
      type: "error",
      title: webT("sidebar.toast.forkFailed"),
      description: webT("sidebar.toast.notConnected"),
    });
    return false;
  }
  return forkOperation({ client: input.client, threadId: input.threadId, open: input.onOpenThread,
    ...(input.mode === "worktree" ? { worktree: { includeUncommitted: true } } : {}) });
}

/** Targets the new-thread draft at the card's project + branch/worktree and opens the new-thread view. */
export function startSidebarThreadOnBranch(
  card: ThreadCard,
  branch: string,
  logicalProjectKey: string | null,
): void {
  const intent = { intent: "explicit", machine: card.machine ?? null } as const;
  beginNewThreadDraft(intent);
  if (card.machine) {
    // A thread on another machine: the draft starts there (start_thread with machine runs on that machine), in the
    // thread's project, branch and worktree, as v1 opens the draft in the thread's own environment.
    if (card.projectId !== null) {
      targetNewThread(scopeProjectRef(EnvironmentId.make(card.machine.nodeId), ProjectId.make(card.projectId)), null, true);
    }
    const worktreePath = workspaceWorktreePath(card);
    setNewThreadWorkspace({ branch, worktreePath, envMode: worktreePath ? "worktree" : "local", startFromOrigin: false });
    currentPalettePort()?.openNewThread(intent);
    return;
  }
  if (card.projectId !== null) {
    targetNewThread(scopeProjectRef(GOAT2_ENVIRONMENT_ID, ProjectId.make(card.projectId)), logicalProjectKey);
  }
  const worktreePath = workspaceWorktreePath(card);
  setNewThreadWorkspace({
    branch,
    worktreePath,
    envMode: worktreePath ? "worktree" : "local",
    startFromOrigin: false,
  });
  currentPalettePort()?.openNewThread(intent);
}

/** v1 checkThreadOperations (Sidebar.tsx:678-688, 1834-1842 @ 916b5ccc1b2) before a pinned reorder: every remote pin
 * it writes must be one this host forwards (host_status remoteMoreThreadCommands), else nothing is written and the
 * person is told, so a drag across machines never half-applies (review P2 of S4). */
export function pinnedReorderAllowed(
  client: Partial<Pick<HostClient, "remoteMoreThreadCommands">> | null,
  machines: ReadonlyArray<{ readonly nodeId: string } | null | undefined>,
): boolean {
  if (!machines.some(Boolean) || client?.remoteMoreThreadCommands?.() === true) return true;
  toastManager.add({ type: "error", title: webT("sidebar.threadActionUnavailable.title"), description: webT("sidebar.threadActionUnavailable.description") });
  return false;
}

/** Stops a running delegated subagent child via live host `stop_thread`, toasting on failure (v1 Sidebar.tsx:2331-2358). */
export async function stopDelegatedChildThread(input: {
  readonly client: Pick<HostClient, "command"> | null;
  readonly threadId: string;
  readonly machine?: import("@goat2/contracts-rs").MachineRef | null | undefined;
}): Promise<boolean> {
  if (!input.client) {
    toastManager.add({ type: "error", title: webT("sidebar.toast.stopFailed"), description: webT("sidebar.toast.notConnected") });
    return false;
  }
  try {
    const result = await input.client.command({
      type: "stop_thread",
      threadId: input.threadId,
      ...(input.machine ? { machine: input.machine } : {}),
    });
    if (!result.ok) {
      toastManager.add({
        type: "error",
        title: webT("sidebar.toast.stopFailed"),
        ...(result.error?.message ? { description: localizeHostError(result.error.message) } : {}),
      });
      return false;
    }
    return true;
  } catch (error) {
    toastManager.add({
      type: "error",
      title: webT("sidebar.toast.stopFailed"),
      ...(error instanceof Error && error.message ? { description: error.message } : {}),
    });
    return false;
  }
}

const MOVE_PARENT_IDS = new Set<string>(["move-under-thread", "move-to-top-level", "detach-thread"]);

/**
 * Merges a section or hierarchy move action into the single `Move▸` submenu at the start of the Organise group
 * (before `Copy thread link` / `Copy▸` / `More▸`, never after Lifecycle). Transfers the group separator onto `Move▸`.
 */
export function withSectionItem<T extends string>(
  items: ReadonlyArray<ContextMenuItem<T>>,
  item: ContextMenuItem,
): ReadonlyArray<ContextMenuItem<T>> {
  const placed = { ...item, separatorBefore: false } as ContextMenuItem<T>;
  const existingIndex = items.findIndex((entry) => entry.id === (THREAD_MENU_MOVE_ID as string));
  if (existingIndex >= 0) {
    const existing = items[existingIndex];
    if (!existing) return items;
    const prevChildren = existing.children ?? [];
    const needsSeparator =
      MOVE_PARENT_IDS.has(placed.id) &&
      prevChildren.length > 0 &&
      prevChildren.every((child) => !MOVE_PARENT_IDS.has(child.id));
    const nextChild: ContextMenuItem<T> = needsSeparator ? { ...placed, separatorBefore: true } : placed;
    return items.map((entry, idx) =>
      idx === existingIndex ? { ...existing, children: [...prevChildren, nextChild] } : entry,
    );
  }

  const organiseAnchor = items.findIndex(
    (entry) =>
      entry.id === "copy-thread" ||
      entry.id === "copy" ||
      entry.id === (THREAD_MENU_MORE_ID as string),
  );
  if (organiseAnchor >= 0) {
    const anchor = items[organiseAnchor];
    if (!anchor) return items;
    const moveMenu: ContextMenuItem<T> = {
      id: THREAD_MENU_MOVE_ID as unknown as T,
      label: webT("sidebar.menu.move"),
      icon: "folder-tree",
      ...(organiseAnchor > 0 ? { separatorBefore: true } : {}),
      children: [placed],
    };
    const updatedAnchor: ContextMenuItem<T> = { ...anchor, separatorBefore: false };
    return [...items.slice(0, organiseAnchor), moveMenu, updatedAnchor, ...items.slice(organiseAnchor + 1)];
  }

  const lifecycleAnchor = items.findIndex((entry) => entry.id === "archive" || entry.id === "delete");
  const at = lifecycleAnchor >= 0 ? lifecycleAnchor : items.length;
  const moveMenu: ContextMenuItem<T> = {
    id: THREAD_MENU_MOVE_ID as unknown as T,
    label: webT("sidebar.menu.move"),
    icon: "folder-tree",
    ...(at > 0 ? { separatorBefore: true } : {}),
    children: [placed],
  };
  return [...items.slice(0, at), moveMenu, ...items.slice(at)];
}

/** Local shortcuts stay available even on hosts without orchestration. */
function topSectionItem(member: string): ContextMenuItem {
  const children: ContextMenuItem[] = [];
  const sections = readTopSections().sections;
  const held = sections.find(s => s.members.includes(member));
  for (const section of sections) {
    if (section !== held) children.push({ id: "top-add:" + section.id, label: section.title });
  }
  children.push({ id: "top-new", label: webT("sidebar.sections.new"), separatorBefore: children.length > 0 });
  if (held) children.push({ id: "top-remove:" + held.id, label: webT("sidebar.sections.removeFrom", { title: held.title }) });
  return { id: "top-menu", label: webT("sidebar.sections.add"), icon: "folder", children };
}

function runTopSectionPick(picked: string, member: string, create: (member: string) => void): boolean {
  if (picked === "top-new") create(member);
  else if (picked.startsWith("top-add:")) changeTopSections({ type: "add", id: picked.slice(8), member });
  else if (picked.startsWith("top-remove:")) changeTopSections({ type: "remove", id: picked.slice(11), member });
  else return false;
  return true;
}

/** A person's own thread with a folder, on a host with a cloud provider that works. */
function canContinueInCloud(card: ThreadCard, client: MenuClient | null): boolean {
  return cloudAgentsOn(client) && card.kind === "user" && !card.sideChatOf && Boolean(effectiveThreadCwd(card));
}

/** Opens the handoff dialog. Its chunk loads now, because few threads go to a cloud. */
function continueInCloud(card: ThreadCard, identity: RepositoryIdentity | null, client: MenuClient | null, onError: (message: string) => void): void {
  void import("../cloud-agents/threadHandoff.ts").then(
    (chunk) => { if (client) chunk.openThreadHandoff(client as HostClient, card, identity); },
    () => onError(webT("app.chunkLoadFailed")),
  );
}

/** The dialog of "Delete finished threads below", with its own chunk. */
export function openFinishedThreadsBelow(client: Pick<HostClient, "command" | "getSnapshot"> | null, card: ThreadCard, onError: (message: string) => void): void {
  if (!client || client.getSnapshot().connection !== "open") return onError(webT("sidebar.toast.notConnected"));
  void import("./threadCleanup.ts").then(
    (chunk) => chunk.openThreadCleanup(client, card),
    () => onError(webT("app.chunkLoadFailed")),
  );
}

/** A person's own thread; the picker says why one that is running or in a worktree cannot move now. */
export function threadMayMove(card: Pick<ThreadCard, "kind" | "sideChatOf" | "archivedAt">): boolean {
  return card.kind === "user" && !card.sideChatOf && !card.archivedAt;
}

/** The "Move to project" dialog, with its own chunk. */
export function openMoveToProject(client: Pick<HostClient, "command" | "getSnapshot"> | null, card: ThreadCard, onError: (message: string) => void): void {
  if (!client || client.getSnapshot().connection !== "open") return onError(webT("sidebar.toast.notConnected"));
  void import("./projectMove.tsx").then(
    (chunk) => chunk.openProjectMove(client as HostClient, card),
    () => onError(webT("app.chunkLoadFailed")),
  );
}

type MenuClient = Pick<HostClient, "command" | "getSnapshot"> & Partial<Pick<HostClient, "remoteThreadCommands" | "remoteSideChatFork">>;

/** Shows the sidebar thread context menu for a card and executes the picked action (v1 Sidebar.tsx:2436-2690). */
export function openSidebarThreadMenu(input: {
  readonly card: ThreadCard;
  readonly position: { readonly x: number; readonly y: number };
  readonly fromSearch?: boolean;
  /** True when the row is the currently selected active thread, enabling shortcut hints on the menu. */
  readonly isActiveThread?: boolean;
  /** Workers or launched threads belong to this one (threadCleanupStore.ts hasThreadsBelow). */
  readonly threadsBelow?: boolean;
  readonly projectGroups: ReadonlyArray<SidebarProjectSnapshot>;
  readonly scopeKeys: ReadonlyArray<string>;
  readonly setScopeKeys: (keys: ReadonlyArray<string>) => void;
  readonly hostClient: MenuClient | null;
  readonly forkingRef: { current: boolean };
  readonly onOpenThread: (threadId: string) => void;
  readonly pinOrderKey: () => string | null;
  readonly onPin: (threadId: string, orderKey: string | null) => void;
  readonly onUnpin: (threadId: string) => void;
  readonly onSettle: (threadId: string) => void;
  readonly onUnsettle: (threadId: string) => void;
  readonly onSnooze: (threadId: string, snoozedUntil: string) => void;
  readonly onUnsnooze: (threadId: string) => void;
  readonly onSetAutoSettle: (threadId: string, enabled: boolean) => void;
  readonly onRenameStart: () => void;
  readonly onRegenerateTitle: (threadId: string) => void;
  readonly onMarkUnread?: ((threadId: string) => void) | undefined;
  readonly onDelete: (threadId: string) => void;
  readonly onArchive: (threadId: string) => void;
  readonly onError: (message: string) => void;
  readonly onOpenProjectSettings: (projectId: string | null) => void;
  readonly threadParent?: { choose: () => void; top: () => void; detach?: () => void } | undefined;
  readonly onNewTopSection?: (member: string) => void;
  /** P15-6 (#5498): the host's thread groups, for "Move to section"; null when the host keeps none. */
  readonly threadSections?: { readonly groups: ReadonlyArray<ThreadGroup>; readonly port: SectionCommandPort } | null;
}): void {
  const { card, position, projectGroups, scopeKeys, setScopeKeys, hostClient, forkingRef } = input;
  const threadProjectGroup = threadMenuProjectGroup(card, projectGroups);
  const projectFilter =
    threadProjectGroup && !threadProjectGroup.archived
      ? { label: threadProjectGroup.displayName, isActive: scopeKeys.includes(threadProjectGroup.projectKey) }
      : null;
  // The flags as the host said them: null until its host status arrives, so a refusal names the right reason.
  const remoteThreadCommands = hostClient ? (hostClient.remoteThreadCommands ? hostClient.remoteThreadCommands() : false) : null;
  const remoteSideChatFork = hostClient ? (hostClient.remoteSideChatFork ? hostClient.remoteSideChatFork() : false) : null;
  const fork = threadForkMenuState(card, {
    connected: hostClient !== null && hostClient.getSnapshot().connection === "open",
    forking: forkingRef.current,
  });
  const { items, snoozePresets } = threadMenuItems(card, new Date(), {
    ...(input.fromSearch !== undefined ? { fromSearch: input.fromSearch } : {}),
    ...(input.isActiveThread !== undefined ? { isActiveThread: input.isActiveThread } : {}),
    projectFilter,
    fork,
    remoteThreadCommands,
    remoteSideChatFork,
    threadsBelow: input.threadsBelow === true,
  });
  // The machine-scoped key for a remote card: HostClient sends it to that machine (a local same-id thread never wins).
  const id = card.machine ? threadKey(card.id, card.machine) : card.id;
  // "Move to section" comes with its own chunk; one that fails or takes longer than 400 ms leaves the menu without it.
  // Local shortcuts also work on hosts without thread groups.
  const sections = input.threadSections ?? null;
  const show = (menu: Awaited<ReturnType<typeof loadThreadSectionMenu>> | null) => void (async () => {
    const sectionItem = menu && sections ? menu.threadSectionMenuItem(card, sections.groups) : null;
    const local = input.onNewTopSection ? withSectionItem(items, topSectionItem(id)) : items;
    let entries: ReadonlyArray<ContextMenuItem> = sectionItem ? withSectionItem(local, sectionItem) : local;
    if (input.threadParent) {
      entries = withSectionItem(entries, { id: "move-under-thread", icon: "git-branch", label: webT("sidebar.move.under") });
      if (hasDisplayParent(card)) {
        entries = withSectionItem(entries, { id: "move-to-top-level", icon: "arrow-up-from-line", label: webT("sidebar.move.top") });
      }
      if (input.threadParent.detach) {
        entries = withSectionItem(entries, { id: "detach-thread", icon: "unlink", label: webT("sidebar.move.detach") });
      }
    }
    if (canContinueInCloud(card, hostClient)) {
      const busy = card.status === "running" || card.status === "queued";
      entries = withSectionItem(entries, { id: "continue-in-cloud", label: webT("sidebar.cloud.continue"), ...(busy ? { disabled: true, detail: webT("sidebar.cloud.busy") } : {}) });
    }
    const picked = await showContextMenuFallback(entries, position);
    if (picked === "continue-in-cloud") return continueInCloud(card, threadProjectGroup?.repositoryIdentity ?? null, hostClient, input.onError);
    if (picked === "move-under-thread") return input.threadParent?.choose();
    if (picked === "move-to-top-level") return input.threadParent?.top();
    if (picked === "detach-thread") return input.threadParent?.detach?.();
    if (picked === null) return;
    if (input.onNewTopSection && runTopSectionPick(picked, id, input.onNewTopSection)) return;
    if (menu && sections && menu.runThreadSectionPick(picked, card, sections.groups, sections.port, input.onError)) return;
    runThreadMenuPick(picked, card, snoozePresets, new Date(), {
      fork: (mode) => {
        if (forkingRef.current) return;
        forkingRef.current = true;
        void forkSidebarThread({ client: hostClient, threadId: id, mode, onOpenThread: input.onOpenThread }).finally(() => {
          forkingRef.current = false;
        });
      },
      newThreadOnBranch: (branch) => startSidebarThreadOnBranch(card, branch, threadProjectGroup?.projectKey ?? null),
      filterByProject: () => {
        if (!threadProjectGroup) return;
        setScopeKeys(scopeKeys.includes(threadProjectGroup.projectKey) ? [] : [threadProjectGroup.projectKey]);
      },
      pin: () => input.onPin(id, input.pinOrderKey()),
      unpin: () => input.onUnpin(id),
      settle: () => input.onSettle(id),
      unsettle: () => input.onUnsettle(id),
      snooze: (snoozedUntil) => input.onSnooze(id, snoozedUntil),
      customSnooze: () => void requestCustomSnooze().then((choice) => { if (choice) input.onSnooze(id, choice.snoozedUntil); }),
      unsnooze: () => input.onUnsnooze(id),
      setAutoSettle: (enabled) => input.onSetAutoSettle(id, enabled),
      rename: input.onRenameStart,
      regenerateTitle: () => input.onRegenerateTitle(id),
      markUnread: () => {
        // Read state is keyed like the cards map (a remote card's machine-scoped key), never the bare id.
        const readKey = threadKey(card.id, card.machine);
        if (input.onMarkUnread) input.onMarkUnread(readKey);
        else window.dispatchEvent(new CustomEvent("goat2-mark-thread-unread", { detail: readKey }));
      },
      clearSession: () => {
        if (!hostClient || hostClient.getSnapshot().connection !== "open") {
          input.onError(webT("sidebar.toast.notConnected"));
          return;
        }
        void confirmClearSession({
          title: card.title,
          action: webT("sidebar.menu.clearSession"),
          card: () => hostClient.getSnapshot().state.cards[threadKey(card.id, card.machine)] ?? card,
        })
          .then((confirmed) => !confirmed ? null : hostClient.command({
            type: "clear_session",
            threadId: card.id,
            reason: card.kind === "bot" ? "bot_session_reset" : "user_clear",
            ...(card.machine ? { machine: card.machine } : {}),
          }))
          .then(
            (res) => {
              if (res !== null && !res.ok) {
                input.onError(
                  res.error?.message ? localizeHostError(res.error.message) : webT("thread.clearSessionFailed"),
                );
              }
            },
            (err: unknown) => {
              input.onError(err instanceof Error && err.message ? err.message : webT("thread.clearSessionFailed"));
            },
          );
      },
      delete: () => input.onDelete(id),
      deleteFinished: () => openFinishedThreadsBelow(hostClient, card, input.onError),
      moveToProject: () => openMoveToProject(hostClient, card, input.onError),
      archive: () => input.onArchive(id),
      copy: (text, what) => copySidebarText(text, what, input.onError),
      openProjectSettings: input.onOpenProjectSettings,
    }, { remoteThreadCommands, remoteSideChatFork });
  })();
  if (!sections) return show(null);
  void Promise.race([
    loadThreadSectionMenu().catch(() => null),
    new Promise<null>((resolve) => setTimeout(() => resolve(null), 400)),
  ]).then(show);
}
