import { useMobileThreadFollowMenu } from "../goat-bot/useMobileThreadFollowMenu";
import { useMemo } from "react";
import { EnvironmentId, ThreadId } from "@goat2/contracts";
import { useThreadHistoryMenu } from "./useThreadHistoryMenu";
import { AppBar } from "../../components/ui/AppBar";
import { ScreenHeaderButton } from "../../components/ui/ScreenHeaderButton";
import type { AppBarAction } from "../../components/ui/AppBar.types";
import { useAdaptiveWorkspaceLayout } from "../layout/AdaptiveWorkspaceLayout";
import type { ThreadInspectorMode } from "./thread-inspector-content-stack";
import { useThreadHeaderOptions } from "./useThreadHeaderOptions";
import { useWorkspaceBackNavigation } from "../workspace/useAndroidWorkspaceNavigation";
import { PullRequestGlyph } from "../pull-requests/pullRequestGlyphs";
import type { SideChatHeaderAction } from "./useSideChatHeader";
import { copyThreadShell } from "../../lib/copyThreadReference";
import { useSafeGT } from "../../i18n/safeGT";
import { scopedThreadKey } from "../../lib/scopedEntities";
import { openConversationFind } from "../conversation-find/conversationFindStore";
import { terminalButtonActive, terminalButtonLabel } from "./ThreadGitControls.logic";
import { projectScriptMenuLabel } from "@goat2/shared/projectScripts";
import { boardMenuSubtitle, useBoardEntry } from "../../lib/threadBoardEntry";

export function ThreadHeader(
  props: Parameters<typeof useThreadHeaderOptions>[0] & {
    readonly hasThreadCwd: boolean;
    readonly hasWorkspaceRoot: boolean;
    readonly fileInspectorSupported: boolean;
    readonly inspectorMode: ThreadInspectorMode | null;
    readonly onToggleInspector: () => void;
    readonly onOpenGitInspector: () => void;
    readonly onOpenFilesInspector: () => void;
    readonly remoteManagementReason?: string | null;
    /** Side chat entries (useSideChatHeader); they apply their own permission and remote gates. */
    readonly sideChatActions?: ReadonlyArray<SideChatHeaderAction>;
  },
) {
  const goBack = useWorkspaceBackNavigation();
  const gt = useSafeGT();
  const { layout, panes, toggleAuxiliaryPane, composerKeyboardActive } =
    useAdaptiveWorkspaceLayout();
  const { onOpenTerminal, onMergeBack, terminalButton } = props.gitControls;
  const native = useThreadHeaderOptions({
    ...props,
    subtitle: props.subtitle,
  });
  const history = useThreadHistoryMenu(
    EnvironmentId.make(props.gitControls.environmentId),
    ThreadId.make(props.gitControls.threadId),
  );
  const follow = useMobileThreadFollowMenu({
    environmentId: EnvironmentId.make(props.gitControls.environmentId),
    threadId: ThreadId.make(props.gitControls.threadId),
  });
  const environmentId = EnvironmentId.make(props.gitControls.environmentId);
  const threadId = ThreadId.make(props.gitControls.threadId);
  // The Board lives in this menu (no strip over the conversation); it shows only while the thread's board is available.
  const board = useBoardEntry(props.draft ? null : scopedThreadKey(environmentId, threadId));
  const boardSubtitle = board === null ? undefined : boardMenuSubtitle(board, gt);
  const boardAction: ReadonlyArray<SideChatHeaderAction> =
    board === null ? [] : [{ id: "board", title: gt("Board"), subtitle: boardSubtitle, onPress: board.open }];
  // Copy thread is first-class (owner 2026-12-10) and works on every thread: here, on a linked machine, behind a hub.
  // It copies a thread chip; pasting it into a composer attaches the thread.
  const copyThreadAction: ReadonlyArray<SideChatHeaderAction> = props.draft
    ? []
    : [
        {
          id: "copy-thread",
          title: gt("Copy thread"),
          onPress: () => void copyThreadShell({ environmentId, id: threadId, title: props.title }),
        },
        // Find in this conversation (Cmd+F on a keyboard); it reads only what the phone holds, so any thread has it.
        {
          id: "find-in-thread",
          title: gt("Find in thread"),
          onPress: () => openConversationFind(scopedThreadKey(environmentId, threadId)),
        },
      ];
  // Phones' [>_] is a plain button, so the project's scripts sit here; each opens its run on the terminal screen.
  const scriptActions: ReadonlyArray<SideChatHeaderAction> =
    terminalButton && props.gitControls.canOperateTerminal
      ? props.gitControls.projectScripts.map((script) => ({
          id: "project-script:" + script.id,
          title: gt("Run {script}", { script: projectScriptMenuLabel(script) }),
          onPress: () => void props.gitControls.onRunProjectScript(script),
        }))
      : [];
  const historyActions: ReadonlyArray<SideChatHeaderAction> = [
    ...boardAction,
    ...copyThreadAction,
    ...scriptActions,
    ...(props.sideChatActions ?? []),
    ...(props.draft || props.remoteManagementReason
      ? []
      : [
          ...history.actions.map((action) => ({
            ...action,
            onPress: () => history.select(action.id),
          })),
          ...follow.actions.map((action) => ({
            ...action,
            onPress: () => follow.select(action.id),
          })),
        ]),
  ];
  const historyMenu = {
    title: "Thread actions",
    icon: "ellipsis" as const,
    items: historyActions,
  };
  const options = {
    ...native.options,
    unstable_headerSubtitle: native.options.unstable_headerSubtitle,
    unstable_headerRightItems: () => [
      ...native.rightHeaderItems,
      ...(historyActions.length
        ? [
            {
              accessibilityLabel: "Thread actions",
              icon: { name: "ellipsis", type: "sfSymbol" as const },
              identifier: "thread-actions",
              label: "Thread actions",
              menu: {
                title: "Thread actions",
                items: historyMenu.items.map((item) => ({
                  label: item.title,
                  description: item.subtitle,
                  onPress: item.onPress,
                  type: "action" as const,
                })),
              },
              type: "menu" as const,
            },
          ]
        : []),
    ],
  };
  const androidHeaderActions = useMemo<ReadonlyArray<AppBarAction>>(() => {
    const actions: AppBarAction[] = [];
    if (props.onReturnToThread) {
      actions.push({
        accessibilityLabel: "Return to chat",
        icon: "chevron.left",
        onPress: props.onReturnToThread,
      });
    }
    if (props.hasThreadCwd) {
      const filesVisible = props.inspectorMode === "files" && panes.auxiliaryPaneVisible;
      actions.push({
        accessibilityLabel: filesVisible ? "Close files" : "Open files",
        selected: filesVisible,
        icon: "folder",
        onPress: filesVisible ? toggleAuxiliaryPane : props.onOpenFilesInspector,
      });
    }
    if (props.hasWorkspaceRoot && props.gitControls.canOpenTerminal) {
      // Phones: one tap to the thread's terminal screen, selected while a terminal runs.
      actions.push(
        terminalButton
          ? {
              accessibilityLabel: terminalButtonLabel(terminalButton, gt),
              icon: "terminal",
              selected: terminalButtonActive(terminalButton),
              onPress: terminalButton.onPress,
            }
          : {
              accessibilityLabel: "Open terminal",
              icon: "terminal",
              onPress: () => onOpenTerminal(null),
            },
      );
    }
    if (props.localWorkspaceAvailable !== false) {
      actions.push({
        accessibilityLabel: "Open git controls",
        icon: "point.topleft.down.curvedto.point.bottomright.up",
        onPress: props.onOpenGitInspector,
      });
    }
    if (props.localWorkspaceAvailable !== false && onMergeBack) {
      actions.push({
        accessibilityLabel: "Merge back to source",
        icon: PullRequestGlyph.merged,
        onPress: onMergeBack,
      });
    }
    return actions;
  }, [
    props.inspectorMode,
    panes.auxiliaryPaneVisible,
    props.onOpenFilesInspector,
    onOpenTerminal,
    terminalButton,
    gt,
    onMergeBack,
    props.onOpenGitInspector,
    toggleAuxiliaryPane,
    props.onReturnToThread,
    props.localWorkspaceAvailable,
    props.hasThreadCwd,
    props.hasWorkspaceRoot,
    props.gitControls.canOpenTerminal,
  ]);

  return (
    <>
      <AppBar
        title={props.title}
        subtitle={props.subtitle}
        sidebar={native.sidebar}
        options={options}
        optionsVersion={[
          native.optionsVersion,
          props.remoteManagementReason,
          historyActions.length,
          props.sideChatActions?.map((action) => action.title).join("\n"),
          scriptActions.map((action) => action.id).join("\n"),
          props.title,
          history.select,
          follow.select,
          boardSubtitle,
          board?.open,
        ]}
        menus={historyActions.length ? [historyMenu] : []}
        trailing={
          props.fileInspectorSupported && props.hasThreadCwd ? (
            <ScreenHeaderButton
              accessibilityLabel={
                props.inspectorMode !== null && panes.auxiliaryPaneVisible
                  ? "Hide inspector"
                  : "Show inspector"
              }
              icon="sidebar.right"
              selected={props.inspectorMode !== null && panes.auxiliaryPaneVisible}
              onPress={props.onToggleInspector}
            />
          ) : null
        }
        onBack={layout.usesSplitView ? undefined : goBack}
        actions={androidHeaderActions}
        hideBottomBorder
        compact={composerKeyboardActive}
      />
      {native.fallback}
      {history.dialog}
      {follow.dialog}
    </>
  );
}
