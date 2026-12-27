// GOAT 2: split out of components/CommandPalette.tsx (the adapted v1 lift), code moved unchanged.
import { topLevelThreadCandidates } from "../../components/sidebar/topLevelThreadCandidates";
import { scopeProjectRef, scopeThreadRef } from "@goat2/client/scoped-refs";
import { MessageSquareDashedIcon } from "../../components/solar";
import { isScratchProject } from "@goat2/client/project-paths";
import { useOrderWhileOpen } from "../../hooks/useOrderWhileOpen";
import { getLatestThreadForProject, sortThreads } from "../../lib/threadSort";
import { buildThreadRouteParams } from "../../threadRoutes";
import {
  enumerateCommandPaletteItems,
  newThreadNoProjectIndex,
  ITEM_ICON_CLASS,
  RECENT_THREAD_LIMIT,
} from "../../components/CommandPalette.logic";
import { NEW_THREAD_NO_PROJECT_VALUE } from "../../components/CommandPaletteLookups";
import {
  buildNewThreadInProjectItems,
  buildProjectSearchItems,
  currentProjectPickerKey,
} from "../../components/CommandPaletteProjectItems";
import { useCommandPaletteThreadItems } from "../../components/CommandPaletteThreadItems";
import { threadRecentUse } from "@goat2/client/runtime/shared/paletteRanking";
import type { PaletteSessionBag } from "./usePaletteSession";
import type { PaletteAddProjectStateBag } from "./usePaletteAddProjectState";
import type { PaletteBrowseBag } from "./usePaletteBrowse";
import "../../i18n/groups/palette.ts";
import { useWebT } from "../../i18n/index.ts";

/** Project, new-thread and recent-thread rows. */
type PaletteProjectRowsInput = Pick<
  PaletteSessionBag & PaletteAddProjectStateBag & PaletteBrowseBag,
  | "activeThread"
  | "allThreads"
  | "clientSettings"
  | "contextualProjectRef"
  | "currentProjectId"
  | "handleNewThread"
  | "navigate"
  | "pickerProjects"
  | "projectEnvironmentLocationById"
  | "projectGroupByTargetKey"
  | "projectPickerEntries"
  | "projectPin"
  | "projects"
  | "rowOrderKey"
  | "scratchTargetEnvironmentId"
  | "scratchWorkspaceRootFor"
  | "startScratchThread"
  | "threadSearchQuery"
>;

export function usePaletteProjectRows(ctx: PaletteProjectRowsInput) {
  const t = useWebT();
  const {
    activeThread,
    allThreads,
    clientSettings,
    contextualProjectRef,
    currentProjectId,
    handleNewThread,
    navigate,
    pickerProjects,
    projectEnvironmentLocationById,
    projectGroupByTargetKey,
    projectPickerEntries,
    projectPin,
    projects,
    rowOrderKey,
    scratchTargetEnvironmentId,
    scratchWorkspaceRootFor,
    startScratchThread,
    threadSearchQuery,
  } = ctx;
  const openProjectFromSearch = async (project: (typeof projects)[number]) => {
    const group = projectGroupByTargetKey.get(`${project.environmentId}:${project.id}`);
    const groupedProjectKeys = group
      ? new Set(
          group.memberProjectRefs.map(
            (projectRef) => `${projectRef.environmentId}:${projectRef.projectId}`,
          ),
        )
      : null;
    const projectThreads = topLevelThreadCandidates(allThreads);
    const latestThread = groupedProjectKeys
      ? (sortThreads(
          projectThreads.filter(
            (thread) =>
              thread.archivedAt === null &&
              groupedProjectKeys.has(`${thread.environmentId}:${thread.projectId}`),
          ),
          clientSettings.sidebarThreadSortOrder,
        )[0] ?? null)
      : getLatestThreadForProject(
          projectThreads.filter((thread) => thread.environmentId === project.environmentId),
          project.id,
          clientSettings.sidebarThreadSortOrder,
        );
    if (latestThread) {
      await navigate({
        to: "/$environmentId/$threadId",
        params: buildThreadRouteParams(scopeThreadRef(latestThread.environmentId, latestThread.id)),
      });
      return;
    }
    await handleNewThread(scopeProjectRef(project.environmentId, project.id));
  };
  // Pinning from a row keeps rows in place while the palette is open.
  const projectSearchItems = useOrderWhileOpen(
    buildProjectSearchItems({
      projects: pickerProjects,
      projectGroupByTargetKey,
      locationByEnvironmentId: projectEnvironmentLocationById,
      runProject: openProjectFromSearch,
      pin: projectPin,
    }),
    rowOrderKey("project"),
    true,
  );
  const openingOrderThreadItems = useOrderWhileOpen(
    (() => {
      const projectItems = buildNewThreadInProjectItems({
        projects: pickerProjects,
        scratchWorkspaceRootFor,
        currentProjectKey: currentProjectPickerKey(currentProjectId !== null, projectPickerEntries),
        projectGroupByTargetKey,
        locationByEnvironmentId: projectEnvironmentLocationById,
        pin: projectPin,
        runProject: async (project) => {
          const group = projectGroupByTargetKey.get(`${project.environmentId}:${project.id}`);
          const contextualRefBelongsToGroup =
            contextualProjectRef !== null &&
            group?.memberProjectRefs.some(
              (projectRef) =>
                projectRef.environmentId === contextualProjectRef.environmentId &&
                projectRef.projectId === contextualProjectRef.projectId,
            );
          await handleNewThread(
            contextualRefBelongsToGroup
              ? contextualProjectRef
              : scopeProjectRef(project.environmentId, project.id),
          );
        },
      });
      if (scratchTargetEnvironmentId === null) return projectItems;
      const noProjectIndex = newThreadNoProjectIndex(
        projectPickerEntries.map(({ group, targetProject, isPreferred }) => ({
          isScratch: isScratchProject(
            targetProject,
            scratchWorkspaceRootFor(targetProject.environmentId),
          ),
          pinned: group.pinned,
          isPreferred,
        })),
      );
      return [
        ...projectItems.slice(0, noProjectIndex),
        {
          kind: "action" as const,
          value: NEW_THREAD_NO_PROJECT_VALUE,
          searchTerms: ["no project", "without project", "none"],
          title: t("palette.noProject"),
          icon: <MessageSquareDashedIcon className={ITEM_ICON_CLASS} />,
          shortcutCommand: "chat.newWithoutProject" as const,
          run: () => startScratchThread(scratchTargetEnvironmentId),
        },
        ...projectItems.slice(noProjectIndex),
      ];
    })(),
    rowOrderKey("new-thread-in"),
    true,
  );
  // Jump shortcuts follow the rows as shown, so a pin cannot move a number to another row.
  const projectJumpItems = new Map(
    enumerateCommandPaletteItems(
      openingOrderThreadItems.filter((item) => item.value !== NEW_THREAD_NO_PROJECT_VALUE),
    ).map((item) => [item.value, item] as const),
  );
  const projectThreadItems = openingOrderThreadItems.map(
    (item) => projectJumpItems.get(item.value) ?? item,
  );
  const {
    threadItems: allThreadItems,
    threadMessageItems,
    now: searchNow,
    isSearchPending: isThreadSearchPending,
    isSearchFailed: isThreadSearchFailed,
  } = useCommandPaletteThreadItems({ activeThread: activeThread ?? null, threadSearchQuery });
  // Recent means used recently: written in or opened, whichever is later. The
  // open thread would always lead that list, so it is left out.
  const activeThreadValue = activeThread
    ? `thread:${activeThread.environmentId}:${activeThread.id}`
    : null;
  const recentThreadItems = allThreadItems
    .filter((item) => item.value !== activeThreadValue)
    .toSorted(
      (left, right) =>
        (right.threadSearch ? threadRecentUse(right.threadSearch) : 0) -
        (left.threadSearch ? threadRecentUse(left.threadSearch) : 0),
    )
    .slice(0, RECENT_THREAD_LIMIT);
  return {
    allThreadItems,
    isThreadSearchFailed,
    isThreadSearchPending,
    projectSearchItems,
    projectThreadItems,
    recentThreadItems,
    searchNow,
    threadMessageItems,
  };
}

export type PaletteProjectRowsBag = ReturnType<typeof usePaletteProjectRows>;
