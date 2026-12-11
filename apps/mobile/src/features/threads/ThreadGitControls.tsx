import { Toolbar } from "../../components/ui/Toolbar";
import * as Dialog from "../../components/ui/Dialog";
import { useOpenPullRequest } from "../../native/useOpenPullRequest";
import { createNativeHeaderMenu } from "../../components/ui/nativeHeaderMenu.ios";
import type { AppBarMenu } from "../../components/ui/AppBar.types";
import {
  AuthSourceControlWriteScope,
  EnvironmentId,
  type GitRunStackedActionResult,
  type ProjectScript,
  ThreadId,
  type VcsStatusResult,
} from "@goat2/contracts";
import {
  type GitActionRequestInput,
  requiresDefaultBranchConfirmation,
  resolveQuickAction,
} from "@goat2/client-runtime/state/vcs";
import { useNavigation } from "@react-navigation/native";
import { sourceControlClients } from "@goat2/client-runtime/source-control-clients";

import { useEnvironmentScope } from "../../state/session";
import { useSafeGT, type SafeGTFn } from "../../i18n/safeGT";
import { PullRequestGlyph } from "../pull-requests/pullRequestGlyphs";
import { GIT_PULL_UNAVAILABLE_HINT } from "./git/gitPullAvailability";
import {
  basename,
  getTerminalStatusLabel,
  projectScriptMenuIcon,
  type TerminalMenuSession,
} from "../terminal/terminalMenu";
import { projectScriptMenuLabel } from "@goat2/shared/projectScripts";
import { compactMenuBranchLabel } from "./ThreadGitControls.logic";

function compactMenuStatus(gitStatus: VcsStatusResult | null): string {
  if (!gitStatus) {
    return "Checking status";
  }
  if (!gitStatus.isRepo) {
    return "Not a repo";
  }

  const parts: string[] = [];
  if (gitStatus.hasWorkingTreeChanges) {
    parts.push(`${gitStatus.workingTree.files.length} changed`);
  } else if (gitStatus.aheadCount === 0 && gitStatus.behindCount === 0) {
    parts.push("Clean");
  }
  if (gitStatus.aheadCount > 0) {
    parts.push(`${gitStatus.aheadCount} ahead`);
  }
  if (gitStatus.behindCount > 0) {
    parts.push(`${gitStatus.behindCount} behind`);
  }
  if (gitStatus.pr?.state === "open") {
    const { shortLabel } = sourceControlClients.get(
      gitStatus.sourceControlProvider?.kind,
    ).changeRequest;
    parts.push(`${shortLabel} #${gitStatus.pr.number}`);
  }

  return parts.join(" · ");
}

type HeaderItem = Record<string, unknown>;
type HeaderItems = HeaderItem[];
type ThreadGitHeaderActionItems = {
  readonly terminal: HeaderItem;
  readonly files: HeaderItem;
  readonly git: HeaderItem;
};
type QuickActionIcon =
  | "arrow.down.circle"
  | "arrow.up.right.circle"
  | "checkmark.circle"
  | "arrow.up.circle";

export type ThreadGitMenuProps = {
  readonly environmentId: EnvironmentId | string;
  readonly threadId: ThreadId | string;
  readonly currentBranch: string | null;
  readonly hasThread?: boolean;
  readonly gitStatus: VcsStatusResult | null;
  readonly gitOperationLabel: string | null;
  readonly gitWriteDisabledReason?: string;
  readonly gitPullSupported?: boolean;
  readonly onOpenFilesInspector?: () => void;
  readonly onOpenGitInspector?: () => void;
  readonly onMergeBack?: () => void;
  readonly onPull: () => Promise<void>;
  readonly onRunAction: (input: GitActionRequestInput) => Promise<GitRunStackedActionResult | null>;
};

/** Until the host advertises gitPull, match the web's disabled Pull hint. */
export function gatePullQuickAction(
  action: ReturnType<typeof resolveQuickAction>,
  gitPullSupported: boolean,
): ReturnType<typeof resolveQuickAction> {
  return action.kind === "run_pull" && !gitPullSupported
    ? { ...action, disabled: true, hint: GIT_PULL_UNAVAILABLE_HINT }
    : action;
}

type ThreadGitControlsProps = ThreadGitMenuProps & {
  readonly auxiliaryPaneControl?: {
    readonly accessibilityLabel: string;
    readonly onPress: () => void;
  };
  readonly canOpenTerminal: boolean;
  readonly canOperateTerminal: boolean;
  readonly canOpenFiles: boolean;
  readonly projectScripts: ReadonlyArray<ProjectScript>;
  readonly terminalSessions: ReadonlyArray<TerminalMenuSession>;
  readonly showActionControls?: boolean;
  readonly showGitControls?: boolean;
  readonly showDirectFileControl?: boolean;
  readonly onOpenTerminal: (terminalId?: string | null) => void;
  readonly onOpenNewTerminal: () => void;
  /** Asks to close these terminals (the caller confirms); absent where terminals cannot close. */
  readonly onCloseTerminals?: (terminalIds: ReadonlyArray<string>) => void;
  readonly onRunProjectScript: (script: ProjectScript) => Promise<void>;
  /**
   * Phones (usesOneTapTerminalButton): the header's [>_] is this one button to the thread's terminal screen, its glyph
   * filled while a terminal runs; the terminal screen's own menu switches, opens and closes terminals, and project
   * scripts sit in the thread's [...] menu. Absent (iPad) the [>_] keeps its Terminal menu.
   */
  readonly terminalButton?: TerminalButton;
};

export interface TerminalButton {
  /** The thread's terminals still running or starting. */
  readonly liveCount: number;
  readonly onPress: () => void;
}

/** Filled glyph (selected on Android) while a terminal runs: one monochrome state, no extra chrome. */
export function terminalButtonActive(button: TerminalButton): boolean {
  return button.liveCount > 0;
}

export function terminalButtonLabel(button: TerminalButton, gt: SafeGTFn): string {
  return button.liveCount > 0 ? gt("Open terminal ({count} running)", { count: button.liveCount }) : gt("Open terminal");
}

function terminalSessionSubtitle(session: TerminalMenuSession) {
  return [
    getTerminalStatusLabel({
      status: session.status,
      hasRunningSubprocess: session.hasRunningSubprocess,
    }),
    basename(session.cwd),
  ]
    .filter(Boolean)
    .join(" · ");
}

/** The "Close terminal" submenu: one entry per terminal, then all of them when there are several. */
function terminalCloseEntries(props: ThreadGitControlsProps, gt: SafeGTFn) {
  const onCloseTerminals = props.onCloseTerminals;
  if (!onCloseTerminals || !props.canOperateTerminal || props.terminalSessions.length === 0)
    return null;
  const ids = props.terminalSessions.map((session) => session.terminalId);
  return [
    ...props.terminalSessions.map((session) => ({
      key: session.terminalId,
      label: session.displayLabel,
      subtitle: terminalSessionSubtitle(session),
      onPress: () => onCloseTerminals([session.terminalId]),
    })),
    ...(ids.length > 1
      ? [
          {
            key: "close-all",
            label: gt("Close all terminals"),
            subtitle: gt("Stops {count} shells", { count: ids.length }),
            onPress: () => onCloseTerminals(ids),
          },
        ]
      : []),
  ];
}

function useThreadGitControlModel(props: ThreadGitMenuProps) {
  const gt = useSafeGT();
  const navigation = useNavigation();
  const openPullRequest = useOpenPullRequest();
  const environmentId = props.environmentId;
  const canWriteSourceControl = useEnvironmentScope(
    environmentId ? EnvironmentId.make(String(environmentId)) : null,
    AuthSourceControlWriteScope,
  );
  const threadId = props.threadId;
  const { gitStatus, gitOperationLabel, onPull, onRunAction } = props;

  const currentBranchLabel = gitStatus?.refName ?? props.currentBranch ?? gt("Detached HEAD");
  const busy = gitOperationLabel !== null;
  const isRepo = gitStatus?.isRepo ?? true;
  const hasPrimaryRemote = gitStatus?.hasPrimaryRemote ?? false;
  const isDefaultRef = gitStatus?.isDefaultRef ?? false;

  const quickAction = (() => {
    if (!isRepo) {
      return {
        label: gt("Git unavailable"),
        disabled: true,
        kind: "show_hint" as const,
        hint: gt("This workspace is not a git repository."),
      };
    }
    const action = gatePullQuickAction(
      resolveQuickAction(gitStatus, busy, isDefaultRef, hasPrimaryRemote),
      props.gitPullSupported === true,
    );
    const disabledReason = props.gitWriteDisabledReason ?? (!canWriteSourceControl
      ? gt("This connection cannot change source control.")
      : undefined);
    return disabledReason && (action.kind === "run_pull" || action.kind === "run_action")
      ? {
          ...action,
          disabled: true,
          hint: disabledReason,
        }
      : action;
  })();

  const quickActionHint = quickAction.disabled
    ? (quickAction.hint ?? gt("This action is unavailable."))
    : null;

  const quickActionIcon: QuickActionIcon = (() => {
    if (quickAction.kind === "run_pull") return "arrow.down.circle";
    if (quickAction.kind === "open_pr") return "arrow.up.right.circle";
    if (quickAction.kind === "run_action") {
      if (quickAction.action === "commit") return "checkmark.circle";
      if (quickAction.action === "push" || quickAction.action === "commit_push")
        return "arrow.up.circle";
    }
    return "arrow.up.right.circle";
  })();

  const openExistingPr = async () => {
    const { shortLabel, singular } = sourceControlClients.get(
      gitStatus?.sourceControlProvider?.kind,
    ).changeRequest;
    const prUrl = gitStatus?.pr?.state === "open" ? gitStatus.pr.url : null;
    if (!prUrl) {
      Dialog.alert(
        gt("No open {label}", { label: shortLabel }),
        gt("This branch does not have an open {singular}.", { singular }),
      );
      return;
    }
    if (!(await openPullRequest(prUrl))) {
      Dialog.alert(
        gt("Unable to open {label}", { label: shortLabel }),
        gt("The {singular} could not be opened.", { singular }),
      );
    }
  };

  const runActionWithPrompt = async (input: GitActionRequestInput) => {
    if (!canWriteSourceControl) return;
    const confirmableAction =
      input.action === "push" ||
      input.action === "create_pr" ||
      input.action === "commit_push" ||
      input.action === "commit_push_pr"
        ? input.action
        : null;
    const branchName = gitStatus?.refName;
    if (
      branchName &&
      confirmableAction &&
      !input.featureBranch &&
      requiresDefaultBranchConfirmation(input.action, isDefaultRef)
    ) {
      if (props.hasThread === false) {
        Dialog.alert(
          gt("Choose a feature branch"),
          gt("Switch branches before publishing changes from this draft."),
        );
        return;
      }
      navigation.navigate("GitConfirm", {
        environmentId: String(environmentId),
        threadId: String(threadId),
        confirmAction: confirmableAction,
      });
      return;
    }

    await onRunAction(input);
  };

  const runQuickAction = async () => {
    if (quickAction.disabled) return;
    if (quickAction.kind === "open_pr") {
      await openExistingPr();
      return;
    }
    if (quickAction.kind === "run_pull") {
      await onPull();
      return;
    }
    if (quickAction.kind === "run_action" && quickAction.action) {
      await runActionWithPrompt({ action: quickAction.action });
    }
  };

  const openFiles = () => {
    if (props.onOpenFilesInspector) {
      props.onOpenFilesInspector();
      return;
    }
    navigation.navigate("ThreadFiles", {
      environmentId: String(environmentId),
      threadId: String(threadId),
    });
  };

  const openReview = () => {
    navigation.navigate("ThreadReview", {
      environmentId: EnvironmentId.make(String(environmentId)),
      threadId: ThreadId.make(String(threadId)),
    });
  };

  const openGitInspector = () => {
    if (props.onOpenGitInspector) {
      props.onOpenGitInspector();
      return;
    }
    navigation.navigate("GitOverview", {
      environmentId: String(environmentId),
      threadId: String(threadId),
    });
  };

  return {
    currentBranchLabel,
    isRepo,
    openFiles,
    openGitInspector,
    openReview,
    quickAction,
    quickActionHint,
    quickActionIcon,
    runQuickAction,
  };
}

function useThreadGitHeaderActionItems(props: ThreadGitControlsProps): ThreadGitHeaderActionItems {
  const gt = useSafeGT();
  const model = useThreadGitControlModel(props);
  const closeEntries = terminalCloseEntries(props, gt);
  const button = props.terminalButton;

  return {
    terminal: button
      ? {
          accessibilityLabel: terminalButtonLabel(button, gt),
          disabled: !props.canOpenTerminal,
          icon: { name: terminalButtonActive(button) ? "terminal.fill" : "terminal", type: "sfSymbol" },
          identifier: "thread-right-terminal",
          label: gt("Terminal"),
          onPress: button.onPress,
          sharesBackground: true,
          type: "button",
          variant: "plain",
        }
      : {
          accessibilityLabel: gt("Open terminal"),
          disabled: !props.canOpenTerminal,
          icon: { name: "terminal", type: "sfSymbol" },
          identifier: "thread-right-terminal",
          label: gt("Terminal"),
          menu: {
            items: [
              ...props.projectScripts.map((script) => ({
                description: script.command,
                disabled: !props.canOperateTerminal,
                icon: { name: projectScriptMenuIcon(script.icon), type: "sfSymbol" as const },
                label: projectScriptMenuLabel(script),
                onPress: () => void props.onRunProjectScript(script),
                type: "action" as const,
              })),
              ...(props.projectScripts.length === 0
                ? [
                    {
                      description: gt("This project has no saved scripts yet"),
                      disabled: true,
                      icon: { name: "play", type: "sfSymbol" as const },
                      label: gt("No project scripts"),
                      onPress: () => {},
                      type: "action" as const,
                    },
                  ]
                : []),
              ...props.terminalSessions.map((session) => ({
                description: terminalSessionSubtitle(session),
                icon: { name: "terminal", type: "sfSymbol" as const },
                label: session.displayLabel,
                onPress: () => props.onOpenTerminal(session.terminalId),
                type: "action" as const,
              })),
              {
                description: gt("Start another shell for this thread"),
                disabled: !props.canOperateTerminal,
                icon: { name: "plus", type: "sfSymbol" },
                label: gt("Open new terminal"),
                onPress: props.onOpenNewTerminal,
                type: "action",
              },
              ...(closeEntries
                ? [
                    {
                      icon: { name: "xmark", type: "sfSymbol" as const },
                      items: closeEntries.map((entry) => ({
                        description: entry.subtitle,
                        destructive: true,
                        label: entry.label,
                        onPress: entry.onPress,
                        type: "action" as const,
                      })),
                      label: gt("Close terminal"),
                      type: "submenu" as const,
                    },
                  ]
                : []),
            ],
            title: gt("Terminal"),
          },
          sharesBackground: true,
          type: "menu",
          variant: "plain",
        },
    files: {
      accessibilityLabel: gt("Open files"),
      disabled: !props.canOpenFiles,
      icon: { name: "folder", type: "sfSymbol" },
      identifier: "thread-right-files",
      label: gt("Files"),
      onPress: model.openFiles,
      sharesBackground: true,
      type: "button",
      variant: "plain",
    },
    git: {
      accessibilityLabel: gt("Git actions"),
      icon: { name: "point.topleft.down.curvedto.point.bottomright.up", type: "sfSymbol" },
      identifier: "thread-right-git",
      label: "Git",
      menu: {
        items: [
          {
            description: compactMenuStatus(props.gitStatus),
            disabled: true,
            icon: {
              name: "point.topleft.down.curvedto.point.bottomright.up",
              type: "sfSymbol",
            },
            label: compactMenuBranchLabel(model.currentBranchLabel),
            onPress: (): void => {},
            type: "action",
          },
          {
            description: model.quickActionHint ?? undefined,
            disabled: model.quickAction.disabled,
            icon: { name: model.quickActionIcon, type: "sfSymbol" },
            label: model.quickAction.label,
            onPress: (): void => void model.runQuickAction(),
            type: "action",
          },
          {
            description:
              props.hasThread === false
                ? gt("Available after the first message")
                : gt("Turn diffs and worktree changes"),
            disabled: !model.isRepo || props.hasThread === false,
            icon: { name: "text.bubble", type: "sfSymbol" },
            label: gt("Review changes"),
            onPress: model.openReview,
            type: "action",
          },
          ...(props.onMergeBack
            ? [
                {
                  description: gt("Bring this thread's latest turn into its source"),
                  icon: { name: PullRequestGlyph.merged, type: "sfSymbol" as const },
                  label: gt("Merge back to source"),
                  onPress: props.onMergeBack,
                  type: "action" as const,
                },
              ]
            : []),
          {
            description:
              props.hasThread === false
                ? gt("Available after the first message")
                : gt("Commit, files, branches"),
            disabled: props.hasThread === false,
            icon: { name: "ellipsis", type: "sfSymbol" },
            label: gt("More"),
            onPress: model.openGitInspector,
            type: "action",
          },
        ],
        title: "Git",
      },
      sharesBackground: true,
      type: "menu",
      variant: "plain",
    },
  };
}

export function useThreadGitRightHeaderItems(props: ThreadGitControlsProps): HeaderItems {
  const actionItems = useThreadGitHeaderActionItems(props);
  return [actionItems.git, actionItems.files, actionItems.terminal] as HeaderItems;
}

export function useThreadGitCenterHeaderItems(props: ThreadGitControlsProps): HeaderItems {
  const actionItems = useThreadGitHeaderActionItems(props);
  return [actionItems.files, actionItems.git, actionItems.terminal] as HeaderItems;
}

export function ThreadGitControls(props: ThreadGitControlsProps) {
  const gt = useSafeGT();
  const model = useThreadGitControlModel(props);
  const showActionControls = props.showActionControls ?? true;
  const closeEntries = terminalCloseEntries(props, gt);

  if (!showActionControls) {
    return null;
  }

  return (
    <Toolbar placement="right">
      {showActionControls && props.auxiliaryPaneControl ? (
        <Toolbar.Button
          accessibilityLabel={props.auxiliaryPaneControl.accessibilityLabel}
          icon="sidebar.right"
          onPress={props.auxiliaryPaneControl.onPress}
          separateBackground
        />
      ) : null}
      {showActionControls && props.terminalButton ? (
        <Toolbar.Button
          accessibilityLabel={terminalButtonLabel(props.terminalButton, gt)}
          icon={terminalButtonActive(props.terminalButton) ? "terminal.fill" : "terminal"}
          disabled={!props.canOpenTerminal}
          onPress={props.terminalButton.onPress}
          separateBackground
        />
      ) : showActionControls ? (
        <Toolbar.Menu
          accessibilityLabel={gt("Open terminal")}
          icon="terminal"
          disabled={!props.canOpenTerminal}
          separateBackground
        >
          {props.projectScripts.length > 0 ? (
            props.projectScripts.map((script) => (
              <Toolbar.MenuAction
                key={script.id}
                icon={projectScriptMenuIcon(script.icon)}
                disabled={!props.canOperateTerminal}
                onPress={() => void props.onRunProjectScript(script)}
                subtitle={script.command}
              >
                <Toolbar.Label>{projectScriptMenuLabel(script)}</Toolbar.Label>
              </Toolbar.MenuAction>
            ))
          ) : (
            <Toolbar.MenuAction
              icon="play"
              disabled
              onPress={() => {}}
              subtitle={gt("This project has no saved scripts yet")}
            >
              <Toolbar.Label>{gt("No project scripts")}</Toolbar.Label>
            </Toolbar.MenuAction>
          )}
          {props.terminalSessions.map((session) => (
            <Toolbar.MenuAction
              key={session.terminalId}
              icon="terminal"
              onPress={() => props.onOpenTerminal(session.terminalId)}
              subtitle={terminalSessionSubtitle(session)}
            >
              <Toolbar.Label>{session.displayLabel}</Toolbar.Label>
            </Toolbar.MenuAction>
          ))}
          <Toolbar.MenuAction
            icon="plus"
            disabled={!props.canOperateTerminal}
            onPress={props.onOpenNewTerminal}
            subtitle={gt("Start another shell for this thread")}
          >
            <Toolbar.Label>{gt("Open new terminal")}</Toolbar.Label>
          </Toolbar.MenuAction>
          {closeEntries ? (
            <Toolbar.Menu title={gt("Close terminal")} icon="xmark">
              {closeEntries.map((entry) => (
                <Toolbar.MenuAction
                  key={entry.key}
                  destructive
                  onPress={entry.onPress}
                  subtitle={entry.subtitle}
                >
                  <Toolbar.Label>{entry.label}</Toolbar.Label>
                </Toolbar.MenuAction>
              ))}
            </Toolbar.Menu>
          ) : null}
        </Toolbar.Menu>
      ) : null}
      {showActionControls && props.showDirectFileControl ? (
        <Toolbar.Button
          accessibilityLabel={gt("Open files")}
          disabled={!props.canOpenFiles}
          icon="folder"
          onPress={model.openFiles}
          separateBackground
        />
      ) : null}
      {showActionControls && props.showGitControls !== false
        ? createNativeHeaderMenu(threadGitMenuDefinition(props, model, gt))
        : null}
    </Toolbar>
  );
}

export function ThreadGitMenu(props: ThreadGitMenuProps) {
  const menu = useThreadGitMenuDefinition(props);
  return menu ? createNativeHeaderMenu(menu) : null;
}

/** Returns menu data because native toolbars serialize direct items rather than rendering component children. */
export function useThreadGitMenuDefinition(props: ThreadGitMenuProps): AppBarMenu | null {
  const gt = useSafeGT();
  return threadGitMenuDefinition(props, useThreadGitControlModel(props), gt);
}

function threadGitMenuDefinition(
  props: ThreadGitMenuProps,
  model: ReturnType<typeof useThreadGitControlModel>,
  gt: SafeGTFn,
): AppBarMenu {
  return {
    title: gt("Git controls"),
    icon: "point.topleft.down.curvedto.point.bottomright.up",
    separateBackground: false,
    items: [
      {
        id: "git-status",
        title: compactMenuBranchLabel(model.currentBranchLabel),
        icon: "point.topleft.down.curvedto.point.bottomright.up",
        disabled: true,
        subtitle: compactMenuStatus(props.gitStatus),
        onPress: () => {},
      },
      {
        id: "git-quick-action",
        title: model.quickAction.label,
        icon: model.quickActionIcon,
        disabled: model.quickAction.disabled,
        subtitle: model.quickActionHint ?? undefined,
        onPress: () => {
          void model.runQuickAction();
        },
      },
      {
        id: "git-review",
        title: gt("Review changes"),
        icon: "text.bubble",
        disabled: !model.isRepo || props.hasThread === false,
        subtitle:
          props.hasThread === false
            ? gt("Available after the first message")
            : gt("Turn diffs and worktree changes"),
        onPress: model.openReview,
      },
      {
        id: "git-more",
        title: gt("More"),
        icon: "ellipsis",
        disabled: props.hasThread === false,
        subtitle:
          props.hasThread === false
            ? gt("Available after the first message")
            : gt("Commit, files, branches"),
        onPress: model.openGitInspector,
      },
    ],
  };
}
