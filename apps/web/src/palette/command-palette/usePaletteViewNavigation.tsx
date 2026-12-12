// GOAT 2: split out of components/CommandPalette.tsx (the adapted v1 lift), code moved unchanged.
import { useRef } from "react";
import { resolvePastedPath } from "@goat2/client/path";
import {
  addProjectRemoteSourceLabel,
  addProjectRemoteSourcePathHint,
  sortAddProjectProviderSources,
  type AddProjectRemoteSource,
  type AddProjectRemoteSourceReadiness,
} from "@goat2/client-runtime/operations/projects";
import { canCreateProjectInEnvironment } from "@goat2/client/connection-phase";
import { type EnvironmentId } from "@goat2/contracts";
import { FolderGitIcon as FolderGit2Icon, FolderPlusIcon, MonitorIcon } from "../../components/solar";
import { useOptionalHostClient } from "../../host/HostProvider.tsx";
import { useWebT } from "../../i18n/index.ts";
import { currentPalettePort } from "../palettePort";
import { useStableCallback } from "../../hooks/useStableCallback";
import {
  projectCloneSupportedIn,
  REMOTE_PROJECT_CLONE_SUPPORTED,
} from "../../state/sourceControl";
import {
  addProjectMachineFor,
  addProjectSourcesLabel,
  addProjectTargetMachine,
  cachedRemoteAddProjectCapability,
  consumePendingAddProjectMachine,
  fleetMachineStatusSummary,
  onlineFleetRemoteMachines,
  remoteAddProjectTarget,
  resolveRemoteAddProjectTarget,
} from "../../state/environments";
import { getBrowseDirectoryPath } from "../../lib/projectPaths";
import {
  ADDON_ICON_CLASS,
  type CommandPaletteActionItem,
  type CommandPaletteSubmenuItem,
  type CommandPaletteView,
  ITEM_ICON_CLASS,
  type AddProjectEnvironmentOption,
  buildPaletteRemoteSourceReadiness,
} from "../../components/CommandPalette.logic";
import { captureBrowseSelection } from "../../components/CommandPaletteSelection";
import { remoteProjectSourceIcon } from "../../components/CommandPaletteAddProject";
import { EnvironmentMachineIcon } from "../../components/EnvironmentMachineIcon";
import { stackedThreadToast, toastManager } from "../../components/ui/toast";
import type { NoticePaletteView } from "./types";
import type { PaletteSessionBag } from "./usePaletteSession";
import type { PaletteAddProjectStateBag } from "./usePaletteAddProjectState";
import type { PaletteBrowseBag } from "./usePaletteBrowse";

/** View stack navigation and the add-project / new-project flow entry points. */
type PaletteViewNavigationInput = Pick<
  PaletteSessionBag & PaletteAddProjectStateBag & PaletteBrowseBag,
  | "addProjectEnvironmentOptions"
  | "browseEnvironmentId"
  | "browseEnvironmentPlatform"
  | "browseNavigation"
  | "canBrowsePaths"
  | "clearTypedHighlight"
  | "cloneLookupGeneration"
  | "currentView"
  | "defaultAddProjectEnvironmentId"
  | "dispatchSearch"
  | "environments"
  | "getAddProjectInitialQueryForEnvironment"
  | "getBrowseCwdForEnvironment"
  | "gt"
  | "highlightClearedRef"
  | "isBrowsing"
  | "navigate"
  | "newProjectFlow"
  | "prefetchBrowsePath"
  | "query"
  | "remountSelectionRef"
  | "setAddProjectCloneFlow"
  | "setAddProjectEnvironmentId"
  | "setHighlightedItemValue"
  | "setIsRemoteProjectLookingUp"
  | "setNewProjectFlow"
  | "setNewProjectPublishKind"
  | "setNewProjectPublishes"
  | "setOpen"
  | "setQuery"
  | "sourceControlDiscovery"
  | "viewStack"
>;

export function usePaletteViewNavigation(ctx: PaletteViewNavigationInput) {
  const {
    addProjectEnvironmentOptions,
    browseEnvironmentId,
    browseEnvironmentPlatform,
    browseNavigation,
    canBrowsePaths,
    clearTypedHighlight,
    cloneLookupGeneration: cloneLookupGenerationRef,
    currentView,
    defaultAddProjectEnvironmentId,
    dispatchSearch,
    environments,
    getAddProjectInitialQueryForEnvironment,
    getBrowseCwdForEnvironment,
    gt,
    highlightClearedRef,
    isBrowsing,
    navigate,
    newProjectFlow,
    prefetchBrowsePath,
    query,
    remountSelectionRef,
    setAddProjectCloneFlow,
    setAddProjectEnvironmentId,
    setHighlightedItemValue,
    setIsRemoteProjectLookingUp,
    setNewProjectFlow,
    setNewProjectPublishKind,
    setNewProjectPublishes,
    setOpen,
    setQuery,
    sourceControlDiscovery,
    viewStack,
  } = ctx;
  const webT = useWebT();
  const hostClient = useOptionalHostClient();
  const remoteResolveGenRef = useRef(0);
  const remoteResolvePendingRef = useRef<string | null>(null);
  const pushPaletteView = useStableCallback((view: CommandPaletteView): void => {
    browseNavigation.invalidate();
    dispatchSearch({ type: "push", view });
    highlightClearedRef.current = true;
    setHighlightedItemValue(null);
  });
  const popView = useStableCallback((): void => {
    remoteResolveGenRef.current += 1;
    remoteResolvePendingRef.current = null;
    browseNavigation.invalidate();
    cloneLookupGenerationRef.current += 1;
    setIsRemoteProjectLookingUp(false);
    setAddProjectCloneFlow(null);
    setNewProjectFlow(null);
    if (viewStack.length <= 1) setAddProjectEnvironmentId(null);
    else if (newProjectFlow?.sourcesEnvironmentId)
      setAddProjectEnvironmentId(newProjectFlow.sourcesEnvironmentId);
    dispatchSearch({ type: "back" });
    setHighlightedItemValue(null);
  });
  function handleQueryChange(nextQuery: string, source: EventTarget | null): void {
    browseNavigation.invalidate();
    clearTypedHighlight();
    const resolvedQuery = canBrowsePaths ? resolvePastedPath(query, nextQuery) : nextQuery;
    captureBrowseSelection(
      remountSelectionRef,
      source,
      nextQuery,
      resolvedQuery,
      browseEnvironmentPlatform,
      canBrowsePaths,
      isBrowsing,
    );
    setQuery(resolvedQuery);
    if (nextQuery === "" && currentView?.initialQuery) {
      popView();
    }
  }
  const startAddProjectBrowse = async (environmentId: EnvironmentId): Promise<void> => {
    const initialQuery = getAddProjectInitialQueryForEnvironment(environmentId);
    const initialBrowsePath = getBrowseDirectoryPath(initialQuery);
    const browseCwd = getBrowseCwdForEnvironment(environmentId);
    const view: CommandPaletteView = {
      addonIcon: <FolderPlusIcon className={ADDON_ICON_CLASS} />,
      groups: [],
      initialQuery,
    };

    await browseNavigation.run(
      () =>
        initialBrowsePath.length > 0
          ? prefetchBrowsePath(initialBrowsePath, environmentId, browseCwd)
          : Promise.resolve(),
      () => {
        setAddProjectEnvironmentId(environmentId);
        setAddProjectCloneFlow(null);
        pushPaletteView(view);
      },
    );
  };
  const startAddProjectClone = (
    environmentId: EnvironmentId,
    source: AddProjectRemoteSource,
  ): void => {
    setAddProjectEnvironmentId(environmentId);
    setAddProjectCloneFlow({ step: "repository", environmentId, source });
    pushPaletteView({
      addonIcon: remoteProjectSourceIcon(source, ADDON_ICON_CLASS),
      groups: [],
      initialQuery: "",
    });
  };
  const newProjectsRootFor = (environmentId: EnvironmentId | null): string | null =>
    environments.find((environment) => environment.environmentId === environmentId)?.serverConfig
      ?.newProjectsRoot ?? null;
  const offerSettingsFor = (environmentId: EnvironmentId | null) =>
    environments.find((environment) => environment.environmentId === environmentId)?.serverConfig
      ?.settings;
  const startNewProject = (
    environmentId: EnvironmentId,
    sourcesEnvironmentId: EnvironmentId | null,
  ): void => {
    setAddProjectEnvironmentId(environmentId);
    setAddProjectCloneFlow(null);
    setNewProjectFlow({ environmentId, sourcesEnvironmentId });
    setNewProjectPublishes(false);
    setNewProjectPublishKind(null);
    pushPaletteView({
      addonIcon: <FolderGit2Icon className={ADDON_ICON_CLASS} />,
      groups: [],
    });
  };
  const buildAddProjectSourceGroups = (
    environmentId: EnvironmentId,
    readinessBySource: AddProjectRemoteSourceReadiness,
  ): CommandPaletteView["groups"] => {
    const remoteMachine = addProjectMachineFor(environmentId);
    const remoteName = remoteMachine ? remoteMachine.name.trim() || remoteMachine.nodeId : null;
    const sourceItems: Array<CommandPaletteActionItem | CommandPaletteSubmenuItem> = [
      {
        kind: "action",
        value: `action:add-project:${environmentId}:local`,
        searchTerms: ["Local folder", "local", "folder", "directory", "browse"],
        searchNameCount: 1,
        title: gt("Local folder"),
        description: remoteName
          ? webT("newThread.addProject.browseRemoteFolder", { name: remoteName })
          : gt("Browse a folder on disk"),
        icon: <FolderPlusIcon className={ITEM_ICON_CLASS} />,
        keepOpen: true,
        run: async () => {
          await startAddProjectBrowse(environmentId);
        },
      },
    ];

    if (newProjectsRootFor(environmentId) !== null) {
      sourceItems.unshift({
        kind: "action",
        value: `action:add-project:${environmentId}:new`,
        searchTerms: ["New project", "create", "empty", "repository", "git init"],
        searchNameCount: 1,
        title: gt("New project"),
        description: gt("Start a new Git repository from a name"),
        icon: <FolderGit2Icon className={ITEM_ICON_CLASS} />,
        keepOpen: true,
        run: async () => {
          startNewProject(environmentId, environmentId);
        },
      });
    }

    if (REMOTE_PROJECT_CLONE_SUPPORTED && projectCloneSupportedIn(environmentId)) {
      const orderedSources: ReadonlyArray<AddProjectRemoteSource> = [
        "url",
        ...sortAddProjectProviderSources(readinessBySource, offerSettingsFor(environmentId)),
      ];

      for (const source of orderedSources) {
        if (source !== "url" && !readinessBySource(source).ready) continue;
        const label = addProjectRemoteSourceLabel(source);
        const englishTitle = source === "url" ? "Git URL" : `${label} repository`;
        const title =
          source === "url" ? gt("Git URL") : gt("{provider} repository", { provider: label });
        const description =
          source === "url"
            ? gt("Clone from a remote URL")
            : gt("Clone {provider} {path}", {
                provider: label,
                path: addProjectRemoteSourcePathHint(source),
              });
        sourceItems.push({
          kind: "action",
          value: `action:add-project:${environmentId}:${source}`,
          searchTerms: [englishTitle, "clone", "remote", "repository", "repo", "git", label],
          searchNameCount: 1,
          title,
          description,
          icon: remoteProjectSourceIcon(source, ITEM_ICON_CLASS),
          keepOpen: true,
          run: async () => {
            startAddProjectClone(environmentId, source);
          },
        });
      }
    }

    const connectedMachineCount = addProjectEnvironmentOptions.filter((option) => option.isConnected).length;
    if (connectedMachineCount > 1) {
      sourceItems.push({
        kind: "action",
        value: `action:add-project:${environmentId}:switch-machine`,
        searchTerms: ["another machine", "remote machine", "switch machine", "other computer", "machine", "다른 머신"],
        searchNameCount: 1,
        title: webT("newThread.addProject.anotherMachine"),
        description: webT("newThread.addProject.anotherMachineHint"),
        icon: <MonitorIcon className={ITEM_ICON_CLASS} />,
        keepOpen: true,
        run: async () => {
          // If the previous view is already "Choose a machine", pop back instead of stacking duplicate views.
          if (viewStack.length >= 2 && viewStack[viewStack.length - 2]?.view.groups[0]?.value === "environments") {
            popView();
            return;
          }
          pushPaletteView({
            addonIcon: <FolderPlusIcon className={ADDON_ICON_CLASS} />,
            groups: addProjectEnvironmentGroups,
          });
        },
      });
    }

    return [
      {
        value: `sources:${environmentId}`,
        // GOAT 2 (lane RP): another machine's sources name it ("Add project on cc-07").
        label: addProjectSourcesLabel(environmentId) ?? gt("Sources"),
        items: sourceItems,
      },
    ];
  };
  const openRemoteMachineSources = async (machine: { readonly nodeId: string; readonly name: string }): Promise<void> => {
    if (remoteResolvePendingRef.current === machine.nodeId) return;
    const gen = remoteResolveGenRef.current + 1;
    remoteResolveGenRef.current = gen;
    const needsFetch = cachedRemoteAddProjectCapability(machine.nodeId) === null;
    if (needsFetch) {
      remoteResolvePendingRef.current = machine.nodeId;
      const connectingView: NoticePaletteView = {
        addonIcon: <FolderPlusIcon className={ADDON_ICON_CLASS} />,
        groups: [],
        notice: webT("newThread.addProject.connectingMachine", { name: machine.name.trim() || machine.nodeId }),
      };
      pushPaletteView(connectingView);
    }
    const target = await resolveRemoteAddProjectTarget(hostClient, machine);
    if (remoteResolvePendingRef.current === machine.nodeId) {
      remoteResolvePendingRef.current = null;
    }
    if (remoteResolveGenRef.current !== gen) return;
    if (needsFetch) dispatchSearch({ type: "back" });
    if (target.ok) {
      startAddProjectSourceSelection(target.environmentId);
      return;
    }
    const noticeView: NoticePaletteView = {
      addonIcon: <FolderPlusIcon className={ADDON_ICON_CLASS} />,
      groups: [],
      notice: target.notice,
    };
    pushPaletteView(noticeView);
  };
  const startAddProjectSourceSelection = (environmentId: EnvironmentId): void => {
    const environment = environments.find((candidate) => candidate.environmentId === environmentId);
    if (!canCreateProjectInEnvironment(environment?.connection.phase)) {
      toastManager.add(
        stackedThreadToast({
          type: "error",
          title: "Environment unavailable",
          description: `${environment?.label ?? "The selected environment"} is not connected.`,
        }),
      );
      return;
    }
    setAddProjectEnvironmentId(environmentId);
    setAddProjectCloneFlow(null);
    pushPaletteView({
      addonIcon: <FolderPlusIcon className={ADDON_ICON_CLASS} />,
      groups: buildAddProjectSourceGroups(
        environmentId,
        buildPaletteRemoteSourceReadiness(
          browseEnvironmentId === environmentId ? sourceControlDiscovery.data : null,
        ),
      ),
    });
  };
  const selectAddProjectEnvironment = async (option: AddProjectEnvironmentOption): Promise<void> => {
    if (option.isPrimary) {
      startAddProjectSourceSelection(option.environmentId);
      return;
    }
    const remote = onlineFleetRemoteMachines().find((m) => m.nodeId === option.environmentId) ?? {
      nodeId: option.environmentId,
      name: option.label,
    };
    await openRemoteMachineSources(remote);
  };
  const buildEnvironmentItem = (
    option: AddProjectEnvironmentOption,
    value: string,
    run: (environmentId: EnvironmentId) => void | Promise<void>,
  ): CommandPaletteActionItem => ({
    kind: "action",
    value,
    searchTerms: [option.label, option.environmentId, option.isPrimary ? "this device" : "remote"],
    title: option.label,
    description: option.isConnected
      ? (fleetMachineStatusSummary(option.environmentId, option.isPrimary) ??
          webT("settings.machines.status.online"))
      : option.status,
    disabled: !option.isConnected,
    icon: <EnvironmentMachineIcon kind={option.machine} className={ITEM_ICON_CLASS} />,
    keepOpen: true,
    run: async () => {
      await run(option.environmentId);
    },
  });
  const addProjectEnvironmentItems = addProjectEnvironmentOptions.map((option) =>
    buildEnvironmentItem(
      option,
      `action:add-project:environment:${option.environmentId}`,
      () => selectAddProjectEnvironment(option),
    ),
  );
  const newProjectEnvironmentOptions = addProjectEnvironmentOptions.filter(
    (option) => option.isConnected && newProjectsRootFor(option.environmentId) !== null,
  );
  const addProjectEnvironmentGroups = [
    {
      value: "environments",
      label: webT("newThread.addProject.chooseMachine"),
      items: addProjectEnvironmentItems,
    },
  ];
  const openAddProjectFlow = () => {
    // 1. Explicit machine passed via openCommandPalette({ open: "add-project", machine }) (e.g. machine picker + button).
    const explicitMachine = consumePendingAddProjectMachine();
    if (explicitMachine !== null) {
      void openRemoteMachineSources(explicitMachine);
      return;
    }
    // 2. GOAT 2 (lane RP, owner P0 2026-12-07): New chat on another machine adds the project there (its sources, its
    // folders). A machine that cannot take it from here says so in place; never fall back to this machine's sources.
    const remoteTarget = addProjectTargetMachine();
    if (remoteTarget !== null) {
      const target = remoteAddProjectTarget(remoteTarget);
      if (target.ok) {
        startAddProjectSourceSelection(target.environmentId);
        return;
      }
      const noticeView: NoticePaletteView = {
        addonIcon: <FolderPlusIcon className={ADDON_ICON_CLASS} />,
        groups: [],
        notice: target.notice,
      };
      pushPaletteView(noticeView);
      return;
    }
    if (addProjectEnvironmentOptions.length === 0) {
      setOpen(false);
      void navigate({ to: "/settings/connections" });
      return;
    }
    // 3. When New chat is open on This machine, open its sources directly (with "Choose another machine…" right inside)
    // so New chat stays 1-click fast; from Sidebar +, Command Palette, or any thread, show the GOAT 1 machine picker!
    if (currentPalettePort()?.isNewChatOpen?.() === true && defaultAddProjectEnvironmentId !== null) {
      startAddProjectSourceSelection(defaultAddProjectEnvironmentId);
      return;
    }
    if (addProjectEnvironmentOptions.length > 1 || defaultAddProjectEnvironmentId === null) {
      pushPaletteView({
        addonIcon: <FolderPlusIcon className={ADDON_ICON_CLASS} />,
        groups: addProjectEnvironmentGroups,
      });
      return;
    }

    void startAddProjectSourceSelection(defaultAddProjectEnvironmentId);
  };
  const openNewProjectFlow = () => {
    if (addProjectTargetMachine() !== null) {
      openAddProjectFlow();
      return;
    }
    const firstOption = newProjectEnvironmentOptions[0];
    if (firstOption) startNewProject(firstOption.environmentId, null);
  };
  return {
    buildAddProjectSourceGroups,
    buildEnvironmentItem,
    handleQueryChange,
    newProjectEnvironmentOptions,
    newProjectsRootFor,
    offerSettingsFor,
    openAddProjectFlow,
    openNewProjectFlow,
    popView,
    pushPaletteView,
    startAddProjectBrowse,
    startAddProjectSourceSelection,
  };
}

export type PaletteViewNavigationBag = ReturnType<typeof usePaletteViewNavigation>;
