// GOAT 2: split out of components/CommandPalette.tsx (the adapted v1 lift), code moved unchanged.
import { RAIL_JUMP_KEYBINDING_COMMANDS } from "@goat2/contracts";
import { webT } from "../../i18n/index.ts";
import { webRich } from "../../i18n/webRich.tsx";
import { railSlotElement, railSlotEntries } from "../../ui-state/sidebarJump.ts";
import { webThreadFollowPaletteItems } from "../../components/goatBot/goatBotThreadFollowMenu";
import { browserClaimPaletteItem } from "../../components/preview/browserClaimPaletteItem";
import { stagePaletteItems } from "../stagePaletteItems";
import { persistencePaletteItems } from "../persistencePaletteItems";
import { diffPaletteItems } from "../diffPaletteItems";
import { snapShotPaletteItems } from "../snapShotPaletteItems";
import { topSectionPaletteItems } from "../topSectionPaletteItems";
import { isCssHighlightSupported } from "../../privacy/privacyMaskController.ts";
import { privacyMaskPaletteItem } from "../../privacy/privacyMaskPaletteItem.tsx";
import { usePrivacyMaskEnabled } from "../../privacy/privacyMaskStore.ts";
import { rightPanelPaletteItems } from "../../components/commandPaletteRightPanelItem";
import { validateMemorySettingsSearch } from "../../components/settings/MemorySettings.logic";
import { threadPullRequestLinkMode } from "@goat2/client/runtime/threadPullRequestCompatibility";
import { visibleThreadPullRequests } from "@goat2/shared/threadPullRequests";
import { scopeThreadRef } from "@goat2/client/scoped-refs";
import { sourceControlClients } from "@goat2/client/runtime/sourceControlClients";
import { threadIdCopyAction } from "../../lib/copyThreadReference";
import { squashAtomCommandFailure } from "~/lib/atomCommands.ts";
import {
  ActivityIcon,
  BrainIcon,
  CloudDownloadIcon,
  BellIcon,
  ArrowUpFromLineIcon,
  ChartNoAxesColumnIcon,
  FileSearchIcon,
  FolderGitIcon as FolderGit2Icon,
  FolderIcon,
  FolderPlusIcon,
  KeyboardIcon,
  MessageCircleQuestionIcon,
  MessageSquareDashedIcon,
  LinkIcon,
  MonitorIcon,
  RotateCcwIcon,
  SettingsIcon,
  PinIcon,
  PinOffIcon,
  SquarePenIcon,
  TextSearchIcon,
  UserPlusIcon,
  UndoIcon as ResetAppearanceIcon,
} from "../../components/solar";
import { requestSshThreadHandoff } from "../../components/chat/sshThreadHandoffActionBus";
import { usePreviewFindAvailable } from "../../components/preview/findAvailability";
import { appendFindItems } from "../../components/commandPaletteFindItems";
import { notesPaletteItems } from "../../notes/notesPaletteItems";
import { goatBotPaletteItems } from "../../components/goatBot/goatBotPaletteItems";
import {
  composerPromptLink,
  copyPromptLink,
  promptLinkRepositoryOf,
} from "../../components/promptLinks/copyPromptLink";
import { startNewThreadFromContext } from "../../lib/chatThreadActions";
import { useRightPanelStore } from "../../rightPanelStore";
import {
  buildSshFetchBackActionItem,
  ADDON_ICON_CLASS,
  type CommandPaletteActionItem,
  type CommandPaletteSubmenuItem,
  ITEM_ICON_CLASS,
} from "../../components/CommandPalette.logic";
import { openLinkPullRequestDialog } from "../../forge/deferredLinkPullRequestDialog.tsx";
import { openGuestShareDialog } from "../../components/chat/guestShareDialogState";
import { toastManager } from "../../components/ui/toast";
import { PullRequestGlyph } from "../../components/pullRequest/pullRequestIcons";
import { readPullRequestListPreferences } from "../../components/pullRequest/pullRequestListPreferences";
import { useWebT } from "../../i18n/index.ts";
import { resetAppearanceToDefault } from "../../appearance/appearanceRecovery.ts";
import { useSyncExternalStore } from "react";
import { getArtifactPaletteTarget, openArtifactsStudio, subscribeArtifactPaletteTarget, type ArtifactPaletteAction } from "../artifactPalette.ts";
import { GOAT2_ENVIRONMENT_ID } from "../../environment.ts";
import { openHistorySearch } from "../../historySearch/historySearch.ts";
import { openShortcutsHelp } from "../../shortcutsHelpStore.ts";
import type { PaletteSessionBag } from "./usePaletteSession";
import type { PaletteAddProjectStateBag } from "./usePaletteAddProjectState";
import type { PaletteBrowseBag } from "./usePaletteBrowse";
import type { PaletteProjectRowsBag } from "./usePaletteProjectRows";
import type { PaletteViewNavigationBag } from "./usePaletteViewNavigation";
import "../../i18n/groups/palette.ts";

/** The root command list (actions and submenus) in display order. */
type PaletteActionItemsInput = Pick<
  PaletteSessionBag &
    PaletteAddProjectStateBag &
    PaletteBrowseBag &
    PaletteProjectRowsBag &
    PaletteViewNavigationBag,
  | "activeDraftThread"
  | "activeThread"
  | "activeThreadKey"
  | "activeThreadReferenceCopyTarget"
  | "activeThreadServerConfig"
  | "activityActive"
  | "activitySupported"
  | "canCreateNote"
  | "canPinProjectGroup"
  | "canPromoteActiveThread"
  | "canShareActiveThreadWithGuest"
  | "changeAppearanceItem"
  | "changeStyleItem"
  | "changeThemeItem"
  | "contextualProjectRef"
  | "copyActiveThreadReference"
  | "currentProject"
  | "currentThreadActionItems"
  | "defaultProjectRef"
  | "deleteBranchItem"
  | "environments"
  | "forkPaletteItems"
  | "goatBotNewBot"
  | "goatBots"
  | "gt"
  | "handleNewThread"
  | "linkedThreadSearch"
  | "navigate"
  | "newProjectEnvironmentOptions"
  | "openAddProjectFlow"
  | "openChildSearch"
  | "openNewProjectFlow"
  | "paletteRouteTarget"
  | "projectByKey"
  | "projectGroups"
  | "projectPickerEntries"
  | "projectThreadItems"
  | "projects"
  | "promoteThread"
  | "providersByEnvironment"
  | "query"
  | "referenceThreadRef"
  | "refreshProviders"
  | "routeThreadRef"
  | "scratchTargetEnvironmentId"
  | "setOpen"
  | "sshFetchBack"
  | "startAddProjectBrowse"
  | "startScratchThread"
  | "stopThreadSession"
  | "supportsThreadFind"
  | "themeEditorItem"
  | "toggleActivity"
  | "toggleProjectGroupPin"
  | "wslAddProjectEnvironmentOption"
>;

export function usePaletteActionItems(ctx: PaletteActionItemsInput) {
  const tr = useWebT();
  const privacyMaskEnabled = usePrivacyMaskEnabled();
  const artifactTarget = useSyncExternalStore(subscribeArtifactPaletteTarget, getArtifactPaletteTarget, () => null);
  const {
    activeDraftThread,
    activeThread,
    activeThreadKey,
    activeThreadReferenceCopyTarget,
    activeThreadServerConfig,
    activityActive,
    activitySupported,
    canCreateNote,
    canPinProjectGroup,
    canPromoteActiveThread,
    canShareActiveThreadWithGuest,
    changeAppearanceItem,
    changeStyleItem,
    changeThemeItem,
    contextualProjectRef,
    copyActiveThreadReference,
    currentProject,
    currentThreadActionItems,
    defaultProjectRef,
    deleteBranchItem,
    environments,
    forkPaletteItems,
    goatBotNewBot,
    goatBots,
    gt,
    handleNewThread,
    linkedThreadSearch,
    navigate,
    newProjectEnvironmentOptions,
    openAddProjectFlow,
    openChildSearch,
    openNewProjectFlow,
    paletteRouteTarget,
    projectByKey,
    projectGroups,
    projectPickerEntries,
    projectThreadItems,
    projects,
    promoteThread,
    providersByEnvironment,
    query,
    referenceThreadRef,
    refreshProviders,
    routeThreadRef,
    scratchTargetEnvironmentId,
    setOpen,
    sshFetchBack,
    startAddProjectBrowse,
    startScratchThread,
    stopThreadSession,
    supportsThreadFind,
    themeEditorItem,
    toggleActivity,
    toggleProjectGroupPin,
    wslAddProjectEnvironmentOption,
  } = ctx;
  const actionItems: Array<CommandPaletteActionItem | CommandPaletteSubmenuItem> = [
    browserClaimPaletteItem(),
    ...stagePaletteItems(),
    ...diffPaletteItems(routeThreadRef),
    ...persistencePaletteItems(),
    ...snapShotPaletteItems(),
    ...rightPanelPaletteItems(routeThreadRef !== null),
  ];
  actionItems.push({
    kind: "action",
    value: "action:artifacts-studio",
    searchTerms: ["artifacts", "studio", "documents"],
    title: tr("artifacts.actions.paletteStudio"),
    icon: <FolderIcon className={ITEM_ICON_CLASS} />,
    shortcutCommand: "artifacts.open",
    run: async () => { openArtifactsStudio(); },
  });
  if (artifactTarget) {
    for (const action of ["rename", "star", "copy", "download", "delete"] as const satisfies readonly ArtifactPaletteAction[]) {
      actionItems.push({
        kind: "action", value: "action:artifact-" + action, searchTerms: ["artifacts", action],
        title: tr(`artifacts.actions.palette.${action}`), icon: <FolderIcon className={ITEM_ICON_CLASS} />,
        run: async () => { artifactTarget.perform(action); },
      });
    }
  }
  if (activitySupported) {
    actionItems.push({
      kind: "action",
      value: "action:toggle-sidebar-activity",
      searchTerms: ["sidebar", "activity", "projects", "view", "bell"],
      title: activityActive ? tr("nav.turnOffActivityView") : tr("nav.viewActivity"),
      icon: <BellIcon className={ITEM_ICON_CLASS} />,
      shortcutCommand: "sidebar.toggleActivity",
      run: toggleActivity,
    });
  }
  actionItems.push(...topSectionPaletteItems());
  if (projects.length > 0) {
    const activeProjectTitle =
      projectPickerEntries.find((entry) => entry.isPreferred)?.group.displayName ??
      currentProject?.title ??
      null;

    if (activeProjectTitle) {
      actionItems.push({
        kind: "action",
        value: "action:new-thread",
        searchTerms: ["new thread", "chat", "create", "draft"],
        title: webRich(webT("palette.newThreadInProject"), {
          project: <span className="font-semibold">{activeProjectTitle}</span>,
        }),
        searchTitle: tr("palette.newThreadInProject", { project: activeProjectTitle }),
        icon: <SquarePenIcon className={ITEM_ICON_CLASS} />,
        shortcutCommand: "chat.newLocal",
        run: async () => {
          await startNewThreadFromContext({
            activeDraftThread,
            activeThread: activeThread ?? undefined,
            defaultProjectRef,
            handleNewThread,
          });
        },
      });
    }

    actionItems.push({
      kind: "submenu",
      value: "action:new-thread-in",
      searchTerms: ["new thread", "project", "pick", "choose", "select"],
      title: tr("palette.newThreadIn"),
      icon: <SquarePenIcon className={ITEM_ICON_CLASS} />,
      addonIcon: <SquarePenIcon className={ADDON_ICON_CLASS} />,
      groups: [{ value: "projects", label: tr("search.palette.group.projects"), items: projectThreadItems }],
    });
  }
  if (scratchTargetEnvironmentId !== null) {
    actionItems.push({
      kind: "action",
      value: "action:new-thread-without-project",
      searchTerms: ["new thread", "no project", "without project", "none", "chat"],
      title: tr("palette.newThreadWithoutProject"),
      icon: <MessageSquareDashedIcon className={ITEM_ICON_CLASS} />,
      shortcutCommand: "chat.newWithoutProject",
      run: () => startScratchThread(scratchTargetEnvironmentId),
    });
  }
  appendFindItems(
    actionItems,
    activeThreadKey,
    supportsThreadFind,
    usePreviewFindAvailable(routeThreadRef),
    gt("Find in browser page"),
  );
  // W4-1: exact words in past messages, by thread, subtree, project or everywhere.
  actionItems.push({
    kind: "action",
    value: "action:search-chat-history",
    searchTerms: ["search", "history", "messages", "chat", "find", "subtree", "sha"],
    title: tr("search.history.paletteAction"),
    icon: <TextSearchIcon className={ITEM_ICON_CLASS} />,
    run: async () =>
      openHistorySearch({
        threadId: activeThread?.environmentId === GOAT2_ENVIRONMENT_ID ? activeThread.id : null,
        projectId: null,
      }),
  });
  const promptLinkTarget = paletteRouteTarget
    ? paletteRouteTarget.kind === "server"
      ? paletteRouteTarget.threadRef
      : paletteRouteTarget.draftId
    : null;
  const promptLinkProjectRef = activeThread ?? activeDraftThread;
  const promptLinkInput =
    promptLinkTarget === null
      ? null
      : {
          target: promptLinkTarget,
          project: projects.find(
            (project) =>
              project.environmentId === promptLinkProjectRef?.environmentId &&
              project.id === promptLinkProjectRef.projectId,
          ),
          providers:
            (promptLinkProjectRef
              ? providersByEnvironment.get(promptLinkProjectRef.environmentId)
              : undefined) ?? [],
          thread: activeThread,
        };
  const plainPromptLink = promptLinkInput
    ? composerPromptLink({ ...promptLinkInput, withContext: false })
    : null;
  if (promptLinkInput !== null && plainPromptLink !== null) {
    actionItems.push({
      kind: "action",
      value: "action:copy-prompt-link",
      searchTerms: ["copy", "share", "prompt", "link"],
      title: tr("palette.copyPromptLink"),
      icon: <LinkIcon className={ITEM_ICON_CLASS} />,
      run: () => copyPromptLink(plainPromptLink),
    });
    if (promptLinkRepositoryOf(promptLinkInput.project) !== null) {
      const contextLink = composerPromptLink({ ...promptLinkInput, withContext: true });
      if (contextLink !== null) {
        actionItems.push({
          kind: "action",
          value: "action:copy-prompt-link-with-context",
          searchTerms: ["copy", "share", "prompt", "link", "repository", "model"],
          title: tr("palette.copyPromptLinkContext"),
          icon: <LinkIcon className={ITEM_ICON_CLASS} />,
          run: () => copyPromptLink(contextLink),
        });
      }
    }
  }
  if (activeThreadReferenceCopyTarget !== null) {
    actionItems.push({
      kind: "action",
      value: "action:copy-thread-reference",
      searchTerms:
        activeThreadReferenceCopyTarget.kind === "pull-request"
          ? ["copy", "pull request", "link", "reference"]
          : ["copy", "thread", "reference"],
      title:
        activeThreadReferenceCopyTarget.kind === "pull-request" ? tr("palette.copyPrLink") : tr("palette.copyThread"),
      description: activeThreadReferenceCopyTarget.value,
      icon: <LinkIcon className={ITEM_ICON_CLASS} />,
      shortcutCommand: "thread.copyReference",
      run: copyActiveThreadReference,
    });
  }
  if (referenceThreadRef !== null)
    actionItems.push(
      threadIdCopyAction(referenceThreadRef.threadId, <LinkIcon className={ITEM_ICON_CLASS} />),
    );
  // GOAT 2: SSH thread handoff is not wired yet; keep action gated until host handoff lands.
  const sshThreadHandoffSupported: boolean = false;
  if (routeThreadRef !== null && sshThreadHandoffSupported) {
    actionItems.push({
      kind: "action",
      value: "action:continue-on-ssh",
      searchTerms: ["continue", "ssh", "host", "handoff", "remote"],
      title: tr("palette.continueOnSsh"),
      description: tr("palette.continueOnSshDescription"),
      icon: <MonitorIcon className={ITEM_ICON_CLASS} />,
      run: async () => requestSshThreadHandoff(routeThreadRef),
    });
  }
  const sshFetchBackItem = buildSshFetchBackActionItem({
    ...sshFetchBack,
    icon: <CloudDownloadIcon className={ITEM_ICON_CLASS} />,
  });
  if (sshFetchBackItem !== null) actionItems.push(sshFetchBackItem);
  actionItems.push(...forkPaletteItems);
  if (
    activeThread !== null &&
    threadPullRequestLinkMode(activeThreadServerConfig?.environment.capabilities) !== "unsupported"
  ) {
    const threadRef = scopeThreadRef(activeThread.environmentId, activeThread.id);
    actionItems.push({
      kind: "action",
      value: "action:link-pull-request",
      searchTerms: ["link", "pull request", "pr", "attach", "stack"],
      title: tr("palette.linkPullRequest"),
      icon: <PullRequestGlyph.link className={ITEM_ICON_CLASS} />,
      run: async () => {
        openLinkPullRequestDialog(threadRef);
      },
    });
    if (activeThreadServerConfig?.environment.capabilities.threadPullRequests === true) {
      actionItems.push({
        kind: "action",
        value: "action:open-thread-pull-requests",
        searchTerms: ["pull requests", "linked", "stack", "prs"],
        title: tr("palette.showPullRequests"),
        disabled: visibleThreadPullRequests(activeThread.pullRequests).length === 0,
        icon: <PullRequestGlyph.link className={ITEM_ICON_CLASS} />,
        run: async () => {
          useRightPanelStore.getState().open(threadRef, "pull-requests");
        },
      });
    }
  }
  if (activeThread !== null && canPromoteActiveThread) {
    const threadRef = scopeThreadRef(activeThread.environmentId, activeThread.id);
    actionItems.push({
      kind: "action",
      value: "action:promote-thread",
      searchTerms: ["promote", "delegated", "task", "subagent", "top-level", "detach"],
      title: webT("sidebar.move.detach"),
      icon: <ArrowUpFromLineIcon className={ITEM_ICON_CLASS} />,
      run: async () => {
        await promoteThread(threadRef);
      },
    });
  }
  if (activeThread !== null && canShareActiveThreadWithGuest) {
    const threadRef = scopeThreadRef(activeThread.environmentId, activeThread.id);
    actionItems.push({
      kind: "action",
      value: "action:share-thread-with-guest",
      searchTerms: ["share", "guest", "invite", "link", "teammate"],
      title: tr("palette.shareGuest"),
      icon: <UserPlusIcon className={ITEM_ICON_CLASS} />,
      run: async () => {
        openGuestShareDialog(threadRef);
      },
    });
  }
  // GOAT 2: hide "Restart agent session" until the host exposes a real session-restart RPC
  // (stop_thread holds the queue rather than restarting the session cleanly).
  const restartAgentSessionSupported = false;
  if (restartAgentSessionSupported && activeThread !== null) {
    const thread = activeThread;
    actionItems.push({
      kind: "action",
      value: "action:restart-agent-session",
      searchTerms: ["restart", "reset", "reload", "agent", "session", "skills", "plugins", "mcp"],
      title: tr("palette.restartSession"),
      icon: <RotateCcwIcon className={ITEM_ICON_CLASS} />,
      run: async () => {
        const { environmentId } = thread;
        if (thread.runtime !== null) {
          const stopped = await stopThreadSession({
            environmentId,
            input: { threadId: thread.id },
          });
          if (stopped._tag === "Failure") throw squashAtomCommandFailure(stopped);
        }
        toastManager.add({
          type: "success",
          title: webT("palette.sessionWillRestart"),
          description: gt("Your next message restarts the agent. This conversation is kept."),
        });
        const project = projectByKey.get(`${environmentId}:${thread.projectId}`);
        if (!project) return;
        const refreshed = await refreshProviders({
          environmentId,
          input: {
            instanceId: thread.runtime?.providerInstanceId ?? thread.modelSelection.instanceId,
            cwd: thread.worktreePath ?? project.workspaceRoot,
            fresh: true,
          },
        });
        if (refreshed._tag === "Failure") throw squashAtomCommandFailure(refreshed);
      },
    });
  }
  actionItems.push(...currentThreadActionItems);
  if (deleteBranchItem !== null) actionItems.push(deleteBranchItem);
  actionItems.push({
    kind: "action",
    value: "action:open-file-picker",
    searchTerms: ["go to file", "open file", "file picker", "find file", "quick open"],
    title: gt("Go to file"),
    icon: <FileSearchIcon className={ITEM_ICON_CLASS} />,
    keepOpen: true,
    shortcutCommand: "filePicker.toggle",
    run: async () => {
      openChildSearch("files", { query, linkedThreadSearch });
    },
  });
  actionItems.push({
    kind: "action",
    value: "action:search-project-contents",
    searchTerms: ["search project", "find in files", "grep", "content search", "text search"],
    title: tr("palette.searchProject"),
    icon: <TextSearchIcon className={ITEM_ICON_CLASS} />,
    keepOpen: true,
    shortcutCommand: "projectSearch.toggle",
    run: async () => {
      openChildSearch("content", { query, linkedThreadSearch });
    },
  });
  if (newProjectEnvironmentOptions.length > 0) {
    actionItems.push({
      kind: "action",
      value: "action:new-project",
      searchTerms: ["new project", "create project", "empty", "repository", "repo", "git init"],
      title: tr("palette.newProject"),
      icon: <FolderGit2Icon className={ITEM_ICON_CLASS} />,
      keepOpen: true,
      run: async () => {
        openNewProjectFlow();
      },
    });
  }
  const addProjectAction: CommandPaletteActionItem = {
    kind: "action",
    value: "action:add-project",
    searchTerms: [
      "add project",
      "folder",
      "directory",
      "browse",
      "clone",
      "remote",
      "repository",
      "repo",
      "git",
      ...sourceControlClients.definitions.flatMap((definition) =>
        definition.pickerLabel
          .toLowerCase()
          .split(/[^a-z0-9]+/u)
          .filter(Boolean),
      ),
      "url",
      "environment",
    ],
    title: tr("pulls.addProject"),
    icon: <FolderPlusIcon className={ITEM_ICON_CLASS} />,
    keepOpen: true,
    run: async () => {
      openAddProjectFlow();
    },
  };
  actionItems.push(addProjectAction);
  if (wslAddProjectEnvironmentOption) {
    actionItems.push({
      kind: "action",
      value: "action:add-project:wsl-folder",
      searchTerms: ["add project", "open", "wsl", "linux", "folder", "directory"],
      title: tr("palette.openWslFolder"),
      description: wslAddProjectEnvironmentOption.label,
      icon: <FolderPlusIcon className={ITEM_ICON_CLASS} />,
      keepOpen: true,
      run: async () => {
        await startAddProjectBrowse(wslAddProjectEnvironmentOption.environmentId);
      },
    });
  }
  if (changeThemeItem !== null) actionItems.push(changeThemeItem);
  actionItems.push(changeAppearanceItem);
  if (changeStyleItem !== null) actionItems.push(changeStyleItem);
  actionItems.push(themeEditorItem);
  // Appearance recovery (Layer 2): back to the default look; the current look stays in Recent themes.
  actionItems.push({
    kind: "action",
    value: "action:reset-appearance",
    searchTerms: ["reset appearance", "default theme", "safe", "undo theme", "layout", "broken"],
    title: tr("settings.appearance.palette.resetAppearance"),
    icon: <ResetAppearanceIcon className={ITEM_ICON_CLASS} />,
    run: async () => {
      await resetAppearanceToDefault();
    },
  });
  if (
    environments.some(
      (environment) => environment.serverConfig?.environment.capabilities.pullRequests === true,
    )
  ) {
    actionItems.push({
      kind: "action",
      value: "action:pull-requests",
      searchTerms: [
        ...new Set(
          sourceControlClients.definitions.flatMap((definition) => {
            const shortLabel = definition.changeRequest.shortLabel.toLowerCase();
            return [
              definition.changeRequest.plural,
              `${shortLabel}s`,
              shortLabel,
              ...definition.label.toLowerCase().split(/[^a-z0-9]+/u),
            ].filter(Boolean);
          }),
        ),
        "review",
        "merge",
        "branch",
      ],
      title: tr("palette.openPullRequests"),
      icon: <PullRequestGlyph.pullRequest className={ITEM_ICON_CLASS} />,
      run: async () => {
        await navigate({ to: "/pull-requests", search: readPullRequestListPreferences() });
      },
    });
  }
  actionItems.push({
    kind: "action",
    value: "action:fleet",
    searchTerms: ["fleet", "running", "machines", "agents", "graph", "activity"],
    title: tr("palette.openFleet"),
    icon: <ActivityIcon className={ITEM_ICON_CLASS} />,
    run: async () => {
      await navigate({ to: "/fleet" });
    },
  });
  const goatBotItems = goatBotPaletteItems(goatBots, navigate);
  actionItems.push(
    ...goatBotItems.actions,
    ...goatBotNewBot,
    ...webThreadFollowPaletteItems(activeThread),
  );
  actionItems.push(...notesPaletteItems((to) => navigate(to), canCreateNote));
  actionItems.push({
    kind: "action",
    value: "action:decisions",
    searchTerms: ["decisions", "waiting", "approval", "questions", "inbox"],
    title: tr("palette.openDecisions"),
    icon: <MessageCircleQuestionIcon className={ITEM_ICON_CLASS} />,
    run: async () => {
      await navigate({ to: "/decisions" });
    },
  });
  actionItems.push({
    kind: "action",
    value: "action:usage",
    searchTerms: ["usage", "use", "tokens", "cost", "spend", "limits", "stats", "analytics"],
    title: tr("palette.openUsage"),
    icon: <ChartNoAxesColumnIcon className={ITEM_ICON_CLASS} />,
    shortcutCommand: "usage.open",
    run: async () => {
      await navigate({ to: "/usage" });
    },
  });
  actionItems.push({
    kind: "action",
    value: "action:settings",
    searchTerms: ["settings", "preferences", "configuration", "keybindings"],
    title: tr("palette.openSettings"),
    icon: <SettingsIcon className={ITEM_ICON_CLASS} />,
    shortcutCommand: "settings.open",
    run: async () => {
      await navigate({ to: "/settings" });
    },
  });
  actionItems.push({
    kind: "action",
    value: "action:shortcuts-help",
    searchTerms: ["shortcuts", "keyboard", "keybindings", "cheatsheet", "help", "hotkeys"],
    title: tr("shortcuts.help.paletteAction"),
    icon: <KeyboardIcon className={ITEM_ICON_CLASS} />,
    shortcutCommand: "shortcuts.help",
    run: async () => {
      openShortcutsHelp();
    },
  });
  // The far-left rail's destinations with their Cmd+Option+1..9 chords (Ctrl+Alt+1..9 off macOS), read from the rail
  // the person sees, so a customized rail lists its own order.
  for (const slot of railSlotEntries(typeof document === "undefined" ? null : document)) {
    const command = RAIL_JUMP_KEYBINDING_COMMANDS[slot.index];
    if (!command) continue;
    actionItems.push({
      kind: "action",
      value: `action:rail-jump-${slot.index + 1}`,
      searchTerms: ["rail", "go", "jump", slot.name],
      title: tr("shortcuts.railJump.palette", { name: slot.name }),
      icon: <KeyboardIcon className={ITEM_ICON_CLASS} />,
      shortcutCommand: command,
      run: async () => {
        railSlotElement(typeof document === "undefined" ? null : document, slot.index)?.click();
      },
    });
  }
  // Every group, so an archived project's thread still opens its own settings.
  const currentProjectGroup =
    (contextualProjectRef
      ? projectGroups.find((group) =>
          group.memberProjectRefs.some(
            (ref) =>
              ref.environmentId === contextualProjectRef.environmentId &&
              ref.projectId === contextualProjectRef.projectId,
          ),
        )
      : null) ?? null;
  if (currentProjectGroup && canPinProjectGroup(currentProjectGroup)) {
    actionItems.push({
      kind: "action",
      value: "action:project-pin",
      searchTerms: ["pin", "unpin", "project", "favorite"],
      title: currentProjectGroup.pinned ? tr("palette.unpinProject") : tr("palette.pinProject"),
      description: currentProjectGroup.displayName,
      icon: currentProjectGroup.pinned ? (
        <PinOffIcon className={ITEM_ICON_CLASS} />
      ) : (
        <PinIcon className={ITEM_ICON_CLASS} />
      ),
      run: async () => toggleProjectGroupPin(currentProjectGroup),
    });
  }
  const contextualProjectGroup = currentProjectGroup ?? projectGroups[0] ?? null;
  if (contextualProjectGroup) {
    actionItems.push({
      kind: "action",
      value: "action:project-settings",
      searchTerms: [
        "project",
        "settings",
        "name",
        "icon",
        "scripts",
        "model",
        "workspace",
        "grouping",
        "checkout",
        "remove",
        "t3.json",
      ],
      title: tr("palette.projectSettings"),
      description: contextualProjectGroup.displayName,
      icon: <FolderIcon className={ITEM_ICON_CLASS} />,
      run: async () => {
        await navigate({
          to: "/projects/$projectKey",
          params: { projectKey: contextualProjectGroup.projectKey },
        });
      },
    });
  }
  const memoryEnvironmentId = activeThread?.environmentId ?? null;
  if (
    environments.some(
      (item) =>
        (memoryEnvironmentId === null || item.environmentId === memoryEnvironmentId) &&
        item.serverConfig?.environment.capabilities.memory?.protocolVersion === 1,
    )
  ) {
    actionItems.push({
      kind: "action",
      value: "action:memory",
      searchTerms: ["memory", "forget", "conflict", "revert", "sync", "import"],
      title: tr("palette.openMemory"),
      icon: <BrainIcon className={ITEM_ICON_CLASS} />,
      run: async () => {
        setOpen(false);
        const search = validateMemorySettingsSearch(
          activeThread
            ? { environmentId: activeThread.environmentId, originThreadId: activeThread.id }
            : {},
        );
        await navigate({ to: "/settings/memory", search, hash: "" });
      },
    });
  }
  if (isCssHighlightSupported()) actionItems.push(privacyMaskPaletteItem(privacyMaskEnabled, tr));
  return { actionItems, goatBotItems };
}

export type PaletteActionItemsBag = ReturnType<typeof usePaletteActionItems>;
