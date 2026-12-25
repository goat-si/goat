import type { ContextMenuItem } from "@goat2/contracts";
import { threadRuntimeCanArchive } from "@goat2/client/runtime/state/models";
import type { SnoozePreset } from "@goat2/client/snooze-presets";
import "../i18n/groups/threadMenu.ts";
import { webT } from "../i18n/index.ts";

export type ThreadActionMenuId =
  | "bot-follow"
  | "bot-stop-following"
  | "continue-on-ssh"
  | "find"
  | "new-thread-on-branch"
  | "fork"
  | "fork:current"
  | "fork:worktree"
  | "promote"
  | "filter-by-project"
  | "turn-into-project"
  | "project-settings"
  | "pin"
  | "unpin"
  | "settle"
  | "unsettle"
  | "auto-settle"
  | "auto-settle:enabled"
  | "auto-settle:disabled"
  | "snooze"
  | `snooze:${string}`
  | "unsnooze"
  | "rename"
  | "regenerate-title"
  | "mark-unread"
  | "share-guest"
  | "copy"
  | "copy-path"
  | "copy-branch"
  | "copy-thread"
  | "copy-thread-id"
  | "archive"
  | "delete-finished"
  | "delete";

export type DraftActionMenuId =
  | "copy"
  | "copy-path"
  | "copy-branch"
  | "project-settings"
  | "discard";

export function buildDraftActionMenuItems(options: {
  readonly hasPath: boolean;
  readonly hasBranch: boolean;
  readonly hasProject: boolean;
}): ReadonlyArray<ContextMenuItem<DraftActionMenuId>> {
  return [
    {
      id: "copy",
      label: webT("composer.snapshotCopy"),
      icon: "copy",
      disabled: !options.hasPath && !options.hasBranch,
      children: [
        ...(options.hasPath ? [{ id: "copy-path" as const, label: webT("threadMenu.path"), icon: "folder" }] : []),
        ...(options.hasBranch
          ? [{ id: "copy-branch" as const, label: webT("threadMenu.branch"), icon: "git-branch" }]
          : []),
      ],
    },
    ...(options.hasProject
      ? [{ id: "project-settings" as const, label: webT("threadMenu.projectSettings"), icon: "settings" }]
      : []),
    {
      id: "discard",
      label: webT("sidebar.row.discardDraft"),
      icon: "trash",
      destructive: true,
      separatorBefore: true,
    },
  ];
}

export interface ThreadActionMenuState {
  readonly canOperate: boolean;
  /** The active chat owns the SSH host dialog. */
  readonly canOpenSshHandoff?: boolean | undefined;
  readonly canFollowWithBot?: boolean;
  readonly canFind?: boolean;
  readonly canRename?: boolean;
  readonly branch: string | null;
  readonly projectFilter: {
    readonly label: string;
    readonly isActive: boolean;
  } | null;
  readonly isPinned: boolean;
  readonly isSettled: boolean;
  readonly autoSettleEnabled: boolean;
  readonly isSnoozed: boolean;
  readonly canSnoozeNow: boolean;
  /** False while a run is going: Mark done stays in its place, disabled. */
  readonly canSettleNow?: boolean;
  readonly isRegeneratingTitle: boolean;
  /** The thread is a delegated task the user may turn into a top-level thread. */
  readonly canPromote?: boolean | undefined;
  /** Archive rejects attached providers, so disable it while running. */
  readonly isRunning: boolean;
  /** The server marks unread against the latest run's completion, so in-flight runs cannot be. */
  readonly hasCompletedRun: boolean;
  readonly supports: {
    readonly settlement: boolean;
    readonly autoSettleOptOut: boolean;
    readonly snooze: boolean;
    readonly pinning: boolean;
    readonly titleRegeneration: boolean;
  };
  readonly snoozePresets: ReadonlyArray<SnoozePreset>;
  readonly snoozeLabels?: {
    readonly snooze: string;
    readonly wake: string;
    readonly custom: string;
  };
  /** Hide project actions and title edits for the global agent. */
  readonly globalAgent?: boolean | undefined;
  /** Guest links need their own grant, so the caller checks it instead of `canOperate`. */
  readonly canShareWithGuest?: boolean;
  /** A No project thread with its own folder, on a server that can promote it. */
  readonly canTurnIntoProject?: boolean;
  /** Absent or null hides forking, as for side chats. */
  readonly fork?: ThreadForkMenuState | null;
  /** Optional shortcut labels displayed as muted right-aligned detail on enabled items without existing detail. */
  readonly shortcutLabels?: Partial<Record<ThreadActionMenuId, string | null>> | undefined;
}

export interface ThreadForkMenuState {
  readonly canFork: boolean;
  readonly canForkIntoWorktree: boolean;
  /** Selects "Fork thread in same worktree". */
  readonly inWorktree: boolean;
  /** A hub-proxied server without fork support; the hub refuses a raw thread.fork. */
  readonly needsServerUpdate: boolean;
}

/** The fork entry alone, for menus that do not use buildThreadActionMenuItems. */
export function buildForkMenuItems(
  fork: ThreadForkMenuState | null | undefined,
  canOperate = true,
): ReadonlyArray<ContextMenuItem<ThreadActionMenuId>> {
  if (!fork) return [];
  const currentLabel = fork.inWorktree ? webT("fork.sameWorktree") : webT("fork.thread");
  if (fork.canForkIntoWorktree) {
    return [
      {
        id: "fork",
        label: webT("fork.thread"),
        icon: "git-fork",
        disabled: !fork.canFork || !canOperate,
        children: [
          { id: "fork:current", label: currentLabel },
          { id: "fork:worktree", label: webT("fork.newWorktree") },
        ],
      },
    ];
  }
  return [
    {
      id: "fork:current",
      label: fork.needsServerUpdate ? webT("threadMenu.forkNeedsUpdate", { label: currentLabel }) : currentLabel,
      icon: "git-fork",
      disabled: !fork.canFork || !canOperate,
    },
  ];
}

const GLOBAL_AGENT_HIDDEN_ACTIONS: ReadonlySet<ThreadActionMenuId> = new Set([
  "new-thread-on-branch",
  "fork",
  "fork:current",
  "fork:worktree",
  "filter-by-project",
  "project-settings",
  "rename",
  "regenerate-title",
]);

/** Local navigation, read markers, and copying remain available to read-only clients. */
export function threadActionRequiresOperate(action: ThreadActionMenuId): boolean {
  return ![
    "continue-on-ssh", // The dialog uses sshWorkspaceLaunch.permissionAtom.
    "find",
    "new-thread-on-branch",
    "project-settings",
    "mark-unread",
    "share-guest",
    "copy",
    "copy-path",
    "copy-branch",
    "copy-thread",
    "copy-thread-id",
  ].includes(action);
}

/**
 * The server marks unread against the latest run's completion, and a stopped run never reads as
 * unread, so only a run that finished on its own can be marked unread.
 */
export function canMarkLatestRunUnread(
  run: { readonly status: string; readonly completedAt?: string | null } | null | undefined,
): boolean {
  return run?.completedAt != null && run.status !== "interrupted" && run.status !== "cancelled";
}

export function buildBulkMarkUnreadContextMenu<
  T extends {
    readonly latestRun?: { readonly status: string; readonly completedAt?: string | null } | null;
    readonly runtime: Parameters<typeof threadRuntimeCanArchive>[0];
  },
>(
  threads: readonly T[],
): {
  readonly threads: readonly T[];
  readonly items: readonly ContextMenuItem<"mark-unread">[];
} {
  // Same rule as the single-thread menu: only a settled, completed run can be marked unread.
  const eligible = threads.filter(
    (thread) => canMarkLatestRunUnread(thread.latestRun) && threadRuntimeCanArchive(thread.runtime),
  );
  return {
    threads: eligible,
    items:
      eligible.length > 0 ? [{ id: "mark-unread", label: webT("threadMenu.markUnreadCount", { count: eligible.length }) }] : [],
  };
}

export function buildThreadActionMenuItems(
  state: ThreadActionMenuState,
): ReadonlyArray<ContextMenuItem<ThreadActionMenuId>> {
  const allItems: ReadonlyArray<ContextMenuItem<ThreadActionMenuId>> = [
    ...(state.canFollowWithBot && state.canOperate && !state.globalAgent
      ? [
          { id: "bot-follow" as const, label: webT("threadMenu.askBotToFollow") },
          { id: "bot-stop-following" as const, label: webT("threadMenu.stopFollowing") },
        ]
      : []),
    ...(state.canPromote
      ? [
          {
            id: "promote" as const,
            label: webT("threadMenu.promote"),
            icon: "arrow-up-from-line",
          },
        ]
      : []),
    ...(state.canFind
      ? [{ id: "find" as const, label: webT("threadMenu.find"), icon: "text-search" }]
      : []),
    ...(state.branch
      ? [
          {
            id: "new-thread-on-branch" as const,
            label: webT("threadMenu.newOnBranch", { branch: state.branch }),
            icon: "message-square-plus",
          },
        ]
      : []),
    ...buildForkMenuItems(state.fork),
    ...(state.canOpenSshHandoff
      ? [{ id: "continue-on-ssh" as const, label: webT("threadMenu.continueOnSsh"), icon: "terminal" }]
      : []),
    ...(state.supports.pinning
      ? [
          state.isPinned
            ? { id: "unpin" as const, label: webT("sidebar.row.unpinThread"), icon: "pin-off" }
            : { id: "pin" as const, label: webT("threadMenu.pin"), icon: "pin" },
        ]
      : []),
    ...(state.supports.settlement
      ? [
          state.isSettled
            ? { id: "unsettle" as const, label: webT("sidebar.row.reopen"), icon: "circle-check" }
            : {
                id: "settle" as const,
                label: webT("sidebar.row.markDone"),
                icon: "circle-check",
                // GOAT 2: the host refuses to settle a thread while its run is going.
                ...(state.canSettleNow === false ? { disabled: true, detail: webT("threadMenu.stillRunning") } : {}),
              },
        ]
      : []),
    ...(state.supports.snooze
      ? [
          state.isSnoozed
            ? {
                id: "unsnooze" as const,
                label: state.snoozeLabels?.wake ?? webT("threadMenu.wake"),
                icon: "clock",
              }
            : {
                id: "snooze" as const,
                label: state.snoozeLabels?.snooze ?? webT("botHome.proactive.snooze"),
                icon: "clock",
                disabled: !state.canSnoozeNow,
                children: [
                  ...state.snoozePresets.map((preset) => ({
                    id: `snooze:${preset.id}` as const,
                    label: preset.label,
                    detail: preset.whenLabel,
                  })),
                  {
                    id: "snooze:custom" as const,
                    label: state.snoozeLabels?.custom ?? webT("sidebar.snooze.custom"),
                    separatorBefore: state.snoozePresets.length > 0,
                  },
                ],
              },
        ]
      : []),
    {
      id: "rename",
      label: webT("thread.rename.title"),
      icon: "pencil",
      disabled: state.canRename === false,
      separatorBefore: true,
    },
    ...(state.supports.titleRegeneration
      ? [
          {
            id: "regenerate-title" as const,
            label: state.isRegeneratingTitle ? webT("threadMenu.regenerating") : webT("threadMenu.regenerateTitle"),
            icon: "refresh-cw",
            disabled: state.isRegeneratingTitle,
          },
        ]
      : []),
    ...(state.hasCompletedRun && !state.isRunning
      ? [{ id: "mark-unread" as const, label: webT("threadMenu.markUnread"), icon: "mail-open" }]
      : []),
    ...(state.canShareWithGuest
      ? [{ id: "share-guest" as const, label: webT("threadMenu.shareGuest"), icon: "user-plus" }]
      : []),
    ...(state.projectFilter
      ? [
          {
            id: "filter-by-project" as const,
            label: state.projectFilter.isActive
              ? webT("threadMenu.showAllProjects")
              : webT("threadMenu.filterBy", { project: state.projectFilter.label }),
            icon: "folder-tree",
          },
        ]
      : []),
    ...(state.canTurnIntoProject
      ? [
          {
            id: "turn-into-project" as const,
            label: webT("threadMenu.turnIntoProject"),
            icon: "folder-plus",
            disabled: state.isRunning,
          },
        ]
      : []),
    ...(state.supports.autoSettleOptOut
      ? [
          {
            id: "auto-settle" as const,
            label: webT("threadMenu.autoSettle"),
            icon: "timer",
            children: [
              {
                id: "auto-settle:enabled" as const,
                label: webT("threadMenu.autoSettleFollow"),
                checked: state.autoSettleEnabled,
              },
              {
                id: "auto-settle:disabled" as const,
                label: webT("threadMenu.never"),
                checked: !state.autoSettleEnabled,
              },
            ],
          },
        ]
      : []),
    {
      id: "copy",
      label: webT("composer.snapshotCopy"),
      icon: "copy",
      separatorBefore: true,
      children: [
        { id: "copy-path", label: webT("threadMenu.path"), icon: "folder" },
        ...(state.branch
          ? [{ id: "copy-branch" as const, label: webT("threadMenu.branch"), icon: "git-branch" }]
          : []),
        { id: "copy-thread", label: webT("composer.thread"), icon: "hash" },
        { id: "copy-thread-id", label: webT("threadMenu.threadId"), icon: "hash" },
      ],
    },
    { id: "project-settings", label: webT("threadMenu.projectSettings"), icon: "settings" },
    {
      id: "archive",
      label: webT("threadMenu.archive"),
      icon: "archive",
      disabled: state.isRunning,
      separatorBefore: true,
    },
    {
      id: "delete",
      label: webT("sidebar.childMenu.delete"),
      destructive: true,
      icon: "trash",
    },
  ];
  const items = state.globalAgent
    ? allItems.filter((item) => !GLOBAL_AGENT_HIDDEN_ACTIONS.has(item.id))
    : allItems;
  const operated = state.canOperate
    ? items
    : items.map((item) =>
        threadActionRequiresOperate(item.id)
          ? {
              ...item,
              disabled: true,
              ...(item.children
                ? { children: item.children.map((child) => ({ ...child, disabled: true })) }
                : {}),
            }
          : item,
      );
  const shortcuts = state.shortcutLabels;
  if (!shortcuts) return operated;
  const attachShortcuts = (
    list: ReadonlyArray<ContextMenuItem<ThreadActionMenuId>>,
  ): ContextMenuItem<ThreadActionMenuId>[] =>
    list.map((item) => {
      const hint = shortcuts[item.id];
      const nextDetail =
        !item.disabled && item.detail === undefined && typeof hint === "string" && hint.length > 0
          ? hint
          : item.detail;
      return {
        ...item,
        ...(nextDetail !== undefined ? { detail: nextDetail } : {}),
        ...(item.children ? { children: attachShortcuts(item.children) } : {}),
      };
    });
  return attachShortcuts(operated);
}
