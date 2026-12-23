// GOAT 2: split out of components/CommandPalette.tsx (the adapted v1 lift), code moved unchanged.
import { scopeThreadRef } from "@goat2/client/scoped-refs";
import {
  getCloneDestinationBrowsePath,
  getCloneDestinationPath,
  getNewProjectPathPreview,
  getNewProjectRepository,
} from "@goat2/client/runtime/operations/projects";
import { type EnvironmentId } from "@goat2/contracts";
import {
  CheckIcon,
  ChevronRightIcon,
  CornerLeftUpIcon,
  FolderIcon,
  FolderPlusIcon,
  MessageSquareIcon,
} from "../../components/solar";
import { useGoatBotTaskSearch } from "../../components/goatBot/useGoatBotTaskSearch";
import {
  appendBrowsePathSegment,
  getBrowseDirectoryPath,
  hasTrailingPathSeparator,
} from "../../lib/projectPaths";
import { isWindowsPlatform } from "../../lib/utils";
import { buildThreadRouteParams } from "../../threadRoutes";
import {
  buildBrowseGroups,
  buildRootGroups,
  buildLinkedThreadActionItems,
  buildCommandPaletteRows,
  type CommandPaletteView,
  filterCommandPaletteGroups,
  buildNestedSearchItems,
  ITEM_ICON_CLASS,
  buildPaletteRemoteSourceReadiness,
} from "../../components/CommandPalette.logic";
import {
  NewProjectPublishHostPicker,
  sourceControlHostIcon,
} from "../../components/CommandPaletteAddProject";
import { Checkbox } from "../../components/ui/checkbox";
import { stackedThreadToast, toastManager } from "../../components/ui/toast";
import { newFolderErrorMessage } from "../../files/newFolderErrors";
import { webT } from "../../i18n/index";
import { addProjectMachineFor } from "../addProjectTarget";
import { currentPalettePort } from "../palettePort";
import type { PaletteSessionBag } from "./usePaletteSession";
import type { PaletteAddProjectStateBag } from "./usePaletteAddProjectState";
import type { PaletteBrowseBag } from "./usePaletteBrowse";
import type { PaletteProjectRowsBag } from "./usePaletteProjectRows";
import type { PaletteViewNavigationBag } from "./usePaletteViewNavigation";
import type { PaletteActionItemsBag } from "./usePaletteActionItems";
import type { PaletteProjectSubmitBag } from "./paletteProjectSubmit";

/** Root and active groups filtered by the query. */
type PaletteFilteredGroupsInput = Pick<
  PaletteSessionBag &
    PaletteAddProjectStateBag &
    PaletteBrowseBag &
    PaletteProjectRowsBag &
    PaletteViewNavigationBag &
    PaletteActionItemsBag,
  | "actionItems"
  | "addProjectEnvironmentId"
  | "allThreadItems"
  | "buildAddProjectSourceGroups"
  | "changeAppearanceItem"
  | "changeThemeItem"
  | "currentView"
  | "deferredQuery"
  | "deleteBranchItem"
  | "goatBotItems"
  | "goatBots"
  | "gt"
  | "linkedThreadSearch"
  | "navigate"
  | "projectSearchItems"
  | "props"
  | "query"
  | "recentThreadItems"
  | "searchNow"
  | "settingsSearchItems"
  | "sourceControlDiscovery"
  | "threadMessageItems"
>;

export function usePaletteFilteredGroups(ctx: PaletteFilteredGroupsInput) {
  const {
    actionItems,
    addProjectEnvironmentId,
    allThreadItems,
    buildAddProjectSourceGroups,
    changeAppearanceItem,
    changeThemeItem,
    currentView,
    deferredQuery,
    deleteBranchItem,
    goatBotItems,
    goatBots,
    gt,
    linkedThreadSearch,
    navigate,
    projectSearchItems,
    props,
    query,
    recentThreadItems,
    searchNow,
    settingsSearchItems,
    sourceControlDiscovery,
    threadMessageItems,
  } = ctx;
  const rootGroups = buildRootGroups({ actionItems, recentThreadItems });
  const sourceSelectionViewValue =
    addProjectEnvironmentId === null ? null : `sources:${addProjectEnvironmentId}`;
  const activeGroups =
    addProjectEnvironmentId !== null &&
    currentView !== null &&
    currentView.groups[0]?.value === sourceSelectionViewValue
      ? buildAddProjectSourceGroups(
          addProjectEnvironmentId,
          buildPaletteRemoteSourceReadiness(sourceControlDiscovery.data),
        )
      : currentView?.groups[0]?.value === "themes"
        ? (changeThemeItem?.groups ?? changeAppearanceItem.groups)
        : currentView?.groups[0]?.value === "appearance"
          ? changeAppearanceItem.groups
          : currentView?.groups[0]?.value === "git-delete-branch"
            ? (deleteBranchItem?.groups ?? rootGroups)
            : (currentView?.groups ?? rootGroups);
  const botTaskSearch = useGoatBotTaskSearch(goatBots, query, props.open && !currentView, navigate);
  const isLinkedThreadSearch =
    linkedThreadSearch?.linkedThreads !== undefined && deferredQuery === linkedThreadSearch.query;
  const filteredGroups = filterCommandPaletteGroups({
    activeGroups,
    query: deferredQuery,
    isInSubmenu: currentView !== null,
    ...(deferredQuery.trim().length > 0
      ? {
          allOptions: {
            rootGroups,
            nestedItems: buildNestedSearchItems(actionItems, deferredQuery),
          },
        }
      : {}),
    projectSearchItems: projectSearchItems,
    botSearchItems: goatBotItems.search,
    settingsSearchItems,
    settingsSearchLabel: gt("Settings"),
    threadSearchItems:
      isLinkedThreadSearch && linkedThreadSearch?.linkedThreads
        ? buildLinkedThreadActionItems({
            ...linkedThreadSearch.linkedThreads,
            query: linkedThreadSearch.query,
            icon: <MessageSquareIcon className={ITEM_ICON_CLASS} />,
            runThread: async (thread) => {
              await navigate({
                to: "/$environmentId/$threadId",
                params: buildThreadRouteParams(scopeThreadRef(thread.environmentId, thread.id)),
              });
            },
          })
        : allThreadItems,
    threadMessageItems: isLinkedThreadSearch ? [] : threadMessageItems,
    now: searchNow,
  });
  return { botTaskSearch, filteredGroups, isLinkedThreadSearch };
}

export type PaletteFilteredGroupsBag = ReturnType<typeof usePaletteFilteredGroups>;

/** Browse, clone-destination and new-project groups, and the rows the list shows. */
type PaletteDisplayedGroupsInput = Pick<
  PaletteSessionBag &
    PaletteAddProjectStateBag &
    PaletteBrowseBag &
    PaletteViewNavigationBag &
    PaletteFilteredGroupsBag &
    PaletteProjectSubmitBag,
  | "addProjectCloneFlow"
  | "botTaskSearch"
  | "browseEnvironmentId"
  | "browseEnvironmentPlatform"
  | "browseNavigation"
  | "browsePath"
  | "browseResult"
  | "buildEnvironmentItem"
  | "dispatchSearch"
  | "environmentLabelById"
  | "exactBrowseEntry"
  | "filteredGroups"
  | "isBrowsing"
  | "isCreatingNewProject"
  | "isRemoteProjectCloneFlow"
  | "newProjectEnvironmentOptions"
  | "newProjectFlow"
  | "newProjectName"
  | "newProjectPublishTarget"
  | "newProjectPublishTargets"
  | "newProjectPublishes"
  | "newProjectsRootFor"
  | "pinnedCloneDirectoryName"
  | "popView"
  | "prefetchBrowsePath"
  | "query"
  | "relativePathNeedsActiveProject"
  | "setAddProjectEnvironmentId"
  | "setBrowseGeneration"
  | "setHighlightedItemValue"
  | "setNewProjectFlow"
  | "setNewProjectPublishKind"
  | "setNewProjectPublishes"
  | "setQuery"
  | "startAddProjectSourceSelection"
  | "visibleBrowseEntries"
>;

export function buildPaletteDisplayedGroups(ctx: PaletteDisplayedGroupsInput) {
  const {
    addProjectCloneFlow,
    botTaskSearch,
    browseEnvironmentId,
    browseEnvironmentPlatform,
    browseNavigation,
    browsePath,
    browseResult,
    buildEnvironmentItem,
    dispatchSearch,
    environmentLabelById,
    exactBrowseEntry,
    filteredGroups,
    isBrowsing,
    isCreatingNewProject,
    isRemoteProjectCloneFlow,
    newProjectEnvironmentOptions,
    newProjectFlow,
    newProjectName,
    newProjectPublishTarget,
    newProjectPublishTargets,
    newProjectPublishes,
    newProjectsRootFor,
    pinnedCloneDirectoryName,
    popView,
    prefetchBrowsePath,
    query,
    relativePathNeedsActiveProject,
    setAddProjectEnvironmentId,
    setBrowseGeneration,
    setHighlightedItemValue,
    setNewProjectFlow,
    setNewProjectPublishKind,
    setNewProjectPublishes,
    setQuery,
    startAddProjectSourceSelection,
    visibleBrowseEntries,
  } = ctx;
  const browseTo = async (name: string): Promise<void> => {
    const nextQuery = pinnedCloneDirectoryName
      ? getCloneDestinationBrowsePath({
          browseDirectoryPath: browsePath.directoryPath,
          selectedDirectoryName: name,
          cloneDirectoryName: pinnedCloneDirectoryName,
          caseSensitive: !isWindowsPlatform(browseEnvironmentPlatform),
        })
      : appendBrowsePathSegment(browsePath.directoryPath, name);
    await browseNavigation.run(
      () => prefetchBrowsePath(getBrowseDirectoryPath(nextQuery)),
      () => {
        setHighlightedItemValue(null);
        setQuery(nextQuery);
        setBrowseGeneration((generation) => generation + 1);
      },
    );
  };
  const browseUp = async (): Promise<void> => {
    const parentPath = browsePath.parentPath;
    if (parentPath === null) {
      return;
    }

    const nextQuery = getCloneDestinationPath(parentPath, pinnedCloneDirectoryName);
    await browseNavigation.run(
      () => prefetchBrowsePath(parentPath),
      () => {
        setHighlightedItemValue(null);
        setQuery(nextQuery);
        setBrowseGeneration((generation) => generation + 1);
      },
    );
  };
  const resolvedAddProjectPath = hasTrailingPathSeparator(query)
    ? (browseResult?.parentPath ?? query.trim())
    : (exactBrowseEntry?.fullPath ?? query.trim());
  const canBrowseUp = !relativePathNeedsActiveProject && browsePath.canBrowseUp;
  const browseGroups = buildBrowseGroups({
    browseEntries: visibleBrowseEntries,
    browseQuery: query,
    canBrowseUp,
    upIcon: <CornerLeftUpIcon className={ITEM_ICON_CLASS} />,
    directoryIcon: <FolderIcon className={ITEM_ICON_CLASS} />,
    browseUp,
    browseTo,
  });
  // GOAT 2 New folder: a typed name no folder here has can be made here (on the browsed machine), then browsed into.
  const createDirectory = currentPalettePort()?.createDirectory;
  const newFolderName = browsePath.filterQuery.trim();
  const newFolderParent = browseResult?.parentPath ?? null;
  const newFolderGroup: CommandPaletteView["groups"][number] | null =
    createDirectory === undefined ||
    addProjectCloneFlow !== null ||
    relativePathNeedsActiveProject ||
    newFolderParent === null ||
    newFolderName.length === 0 ||
    exactBrowseEntry
      ? null
      : {
          value: "new-folder",
          label: "",
          items: [
            {
              kind: "action",
              value: "browse:new-folder",
              searchTerms: [query, newFolderName],
              title: webT("newThread.addProject.newFolder", { name: newFolderName }),
              description: webT("newThread.addProject.newFolderIn", { parent: newFolderParent }),
              icon: <FolderPlusIcon className={ITEM_ICON_CLASS} />,
              keepOpen: true,
              run: async () => {
                const machine = addProjectMachineFor(browseEnvironmentId);
                const made = await (machine === null
                  ? createDirectory(newFolderParent, newFolderName)
                  : createDirectory(newFolderParent, newFolderName, machine));
                if ("error" in made) {
                  toastManager.add(
                    stackedThreadToast({
                      type: "error",
                      title: webT("newThread.addProject.newFolderFailed"),
                      description: newFolderErrorMessage(made.error),
                    }),
                  );
                  return;
                }
                await browseTo(made.name);
              },
            },
          ],
        };
  const cloneDestinationBrowseGroups = browseGroups.map((group) =>
    group.value === "directories" ? { ...group, label: webT("search.palette.selectCloneDestination") } : group,
  );
  const newProjectsRoot = newProjectFlow ? newProjectsRootFor(newProjectFlow.environmentId) : null;
  const newProjectPathPreview =
    newProjectsRoot === null ? null : getNewProjectPathPreview(newProjectsRoot, newProjectName);
  const newProjectPublishToggleValue = "new-project:publish";
  const showExistingProjectSources = (environmentId: EnvironmentId) => {
    const sourcesEnvironmentId = newProjectFlow?.sourcesEnvironmentId ?? null;
    if (sourcesEnvironmentId === environmentId) {
      popView();
      return;
    }
    if (sourcesEnvironmentId !== null) {
      dispatchSearch({ type: "back" });
    }
    popView();
    startAddProjectSourceSelection(environmentId);
  };
  const switchNewProjectEnvironment = (environmentId: EnvironmentId) => {
    setNewProjectFlow((flow) => (flow === null ? flow : { ...flow, environmentId }));
    setAddProjectEnvironmentId(environmentId);
  };
  const selectedNewProjectEnvironment =
    newProjectFlow === null
      ? undefined
      : newProjectEnvironmentOptions.find(
          (option) => option.environmentId === newProjectFlow.environmentId,
        );
  const showNewProjectMachines =
    newProjectFlow !== null &&
    (newProjectEnvironmentOptions.length > 1 ||
      (selectedNewProjectEnvironment === undefined && newProjectEnvironmentOptions.length > 0));
  const newProjectEnvironmentLabel = showNewProjectMachines
    ? (selectedNewProjectEnvironment?.label ??
      environmentLabelById.get(newProjectFlow.environmentId) ??
      null)
    : null;
  const newProjectMachineGroup: CommandPaletteView["groups"][number] | null =
    !showNewProjectMachines || newProjectFlow === null
      ? null
      : {
          value: "new-project-machines",
          label: webT("search.palette.environments"),
          items: newProjectEnvironmentOptions.map((option) => ({
            ...buildEnvironmentItem(
              option,
              `new-project:environment:${option.environmentId}`,
              switchNewProjectEnvironment,
            ),
            ...(isCreatingNewProject ? { disabled: true } : {}),
            ...(option.environmentId === newProjectFlow.environmentId
              ? {
                  titleTrailingContent: (
                    <CheckIcon aria-hidden="true" className="ms-auto size-4 shrink-0 text-muted-foreground" />
                  ),
                }
              : {}),
          })),
        };
  const newProjectExistingGroup: CommandPaletteView["groups"][number] | null =
    newProjectFlow === null
      ? null
      : {
          value: "new-project-existing",
          label: "",
          items: [
            {
              kind: "action",
              value: "new-project:existing",
              searchTerms: [],
              title: webT("search.palette.addExistingProject"),
              description: webT("search.palette.addExistingProjectDesc"),
              icon: <FolderPlusIcon aria-hidden="true" className={ITEM_ICON_CLASS} />,
              titleTrailingContent: (
                <ChevronRightIcon aria-hidden="true" className="-me-0.5 ms-auto size-4 shrink-0 text-muted-foreground" />
              ),
              keepOpen: true,
              run: async () => {
                showExistingProjectSources(newProjectFlow.environmentId);
              },
            },
          ],
        };
  const newProjectOptionGroups: CommandPaletteView["groups"] =
    newProjectPublishTarget === null || newProjectPathPreview === null
      ? []
      : [
          {
            value: "new-project-options",
            label: webT("search.palette.options"),
            items: [
              {
                kind: "action",
                value: newProjectPublishToggleValue,
                searchTerms: [],
                title:
                  newProjectPublishTargets.length > 1
                    ? webT("search.palette.createPrivateRepo")
                    : webT("search.palette.createPrivateRepoOn", { host: newProjectPublishTarget.definition.label }),
                description:
                  newProjectName.length > 0
                    ? getNewProjectRepository(newProjectPublishTarget, newProjectPathPreview)
                    : (newProjectPublishTarget.owner ??
                      webT("search.palette.yourHostAccount", { host: newProjectPublishTarget.definition.label })),
                icon: sourceControlHostIcon(newProjectPublishTarget.definition, ITEM_ICON_CLASS),
                titleTrailingContent: (
                  <span className="ms-auto flex items-center gap-2">
                    {newProjectPublishTargets.length > 1 ? (
                      <NewProjectPublishHostPicker
                        disabled={isCreatingNewProject}
                        targets={newProjectPublishTargets}
                        value={newProjectPublishTarget.definition.kind}
                        onValueChange={setNewProjectPublishKind}
                      />
                    ) : null}
                    <span className="pointer-events-none flex">
                      <Checkbox checked={newProjectPublishes} tabIndex={-1} aria-hidden />
                    </span>
                  </span>
                ),
                ...(isCreatingNewProject ? { disabled: true } : {}),
                keepOpen: true,
                checked: newProjectPublishes,
                run: async () => {
                  setNewProjectPublishes((publishes) => !publishes);
                },
              },
            ],
          },
        ];
  let displayedGroups: CommandPaletteView["groups"] = [...filteredGroups, ...botTaskSearch.groups];
  if (newProjectFlow !== null) {
    displayedGroups = [
      ...(newProjectMachineGroup ? [newProjectMachineGroup] : []),
      ...newProjectOptionGroups,
      ...(newProjectExistingGroup ? [newProjectExistingGroup] : []),
    ];
  } else if (addProjectCloneFlow?.step === "repository") {
    displayedGroups = [];
  } else if (addProjectCloneFlow?.step === "confirm") {
    displayedGroups = relativePathNeedsActiveProject ? [] : cloneDestinationBrowseGroups;
  } else if (isBrowsing) {
    displayedGroups = relativePathNeedsActiveProject
      ? []
      : [...browseGroups, ...(newFolderGroup ? [newFolderGroup] : [])];
  }
  const resultRows = buildCommandPaletteRows(displayedGroups);
  const autoHighlightsFirstRow =
    !isBrowsing && !isRemoteProjectCloneFlow && newProjectFlow === null;
  return {
    autoHighlightsFirstRow,
    browseTo,
    browseUp,
    displayedGroups,
    newProjectEnvironmentLabel,
    newProjectPathPreview,
    newProjectPublishToggleValue,
    newProjectsRoot,
    resolvedAddProjectPath,
    resultRows,
  };
}

export type PaletteDisplayedGroupsBag = ReturnType<typeof buildPaletteDisplayedGroups>;
