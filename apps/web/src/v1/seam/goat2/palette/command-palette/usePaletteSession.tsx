// GOAT 2: split out of components/CommandPalette.tsx (the adapted v1 lift), code moved unchanged.
import { useGT, useMessages } from "gt-react";
import { useCommandPaletteSettingsItems } from "../../../../components/useCommandPaletteSettingsItems";
import { scopeThreadRef } from "@goat/client-runtime/environment";
import {
  resolveThreadReferenceCopyTarget,
  threadChipCopyTarget,
} from "@goat/client-runtime/thread-reference";
import { copyThreadReference } from "../../../../lib/copyThreadReference";
import { type EnvironmentId } from "@goat/contracts";
import { useLocation, useNavigate } from "@tanstack/react-router";
import { useDeferredValue, useReducer, useRef, useState } from "react";
import type { LegendListRef } from "@legendapp/list/react";
import { notesRpc } from "../../../../rpc/notes/atoms";
import { useGoatBotPaletteBots } from "../../../../components/goatBot/goatBotPaletteItems";
import { useGoatBotPaletteNewBot } from "../../../../components/goatBot/goatBotPaletteNewBot";
import { useAtomValue } from "@effect/atom-react";
import { useDesktopLocalBootstraps } from "../../../../connection/useDesktopLocalBootstraps";
import { useSshWorkspaceFetchBack } from "../../../../hooks/useSshWorkspaceFetchBack";
import { useHandleNewThread } from "../../../../hooks/useHandleNewThread";
import { useOpenPanelPullRequestUrl } from "../../../../hooks/useOpenPanelPullRequestUrl";
import { useClientSettings } from "../../../../hooks/useSettings";
import { filesystemEnvironment } from "../../../../state/filesystem";
import { projectEnvironment } from "../../../../state/projects";
import { serverEnvironment } from "../../../../state/server";
import { threadEnvironment } from "../../../../state/threads";
import { sourceControlEnvironment } from "../../../../state/sourceControl";
import { useAtomCommand } from "../../../../state/use-atom-command";
import { useOrchestrationCommand } from "../../../../state/use-orchestration-command";
import { useAtomQueryRunner } from "../../../../state/use-atom-query-runner";
import { useScratchProject } from "../../../../hooks/useScratchProject";
import {
  useEnvironmentProviders,
  useEnvironments,
  usePrimaryEnvironmentId,
} from "../../../../state/environments";
import { useProjects, useServerConfigs } from "../../../../state/entities";
import { useCanPromoteThread, usePromoteThread } from "../../../../components/promoteThread";
import { useForkPaletteItems } from "../../../../hooks/useForkPaletteItems";
import { useSidebarActivityToggle } from "../../../../components/sidebar/SidebarViewToggles";
import { PULL_REQUESTS_PANEL_REF } from "../../../../rightPanelStore";
import {
  createCommandPaletteSearchState,
  reduceCommandPaletteSearchState,
} from "../../../../components/CommandPalette.logic";
import { type PendingInputSelection } from "../../../../components/CommandPaletteSelection";
import {
  selectCommandPaletteClientSettings,
  useProjectOpenThreadShells,
} from "../../../../components/CommandPaletteLookups";
import { useCommandPaletteThemeItems } from "../../../../components/CommandPaletteThemeItems";
import { canShareWithGuestAtom } from "../../../../components/chat/guestShareAvailability";
import { primaryServerKeybindingsAtom } from "../../../../state/server";
import { useThreadRouteTarget } from "../../../../hooks/useThreadRouteTarget";
import type { NoticePaletteView, OpenCommandPaletteDialogProps } from "./types";

/** Route, search, session and command state the palette reads first. */
export function usePaletteSession(props: OpenCommandPaletteDialogProps) {
  const gt = useGT();
  const m = useMessages();
  const navigate = useNavigate();
  const pathname = useLocation({ select: (location) => location.pathname });
  const paletteRouteTarget = useThreadRouteTarget();
  const routeThreadRef =
    paletteRouteTarget?.kind === "server" ? paletteRouteTarget.threadRef : null;
  const sshFetchBack = useSshWorkspaceFetchBack(routeThreadRef);
  const { clearOpenIntent, openIntent, openChildSearch, setOpen } = props;
  const initialSearch = props.initialContext ?? {
    query: openIntent?.kind === "search" ? openIntent.query : "",
    linkedThreadSearch: openIntent?.kind === "search" ? openIntent : null,
  };
  const [searchState, dispatchSearch] = useReducer(
    reduceCommandPaletteSearchState,
    initialSearch.query,
    createCommandPaletteSearchState,
  );
  const { query, views: viewStack } = searchState;
  const setQuery = (query: string) => dispatchSearch({ type: "query", query });
  const [linkedThreadSearch, setLinkedThreadSearch] = useState(initialSearch.linkedThreadSearch);
  const deferredQuery = useDeferredValue(query);
  const isActionsOnly = deferredQuery.startsWith(">");
  const [highlightedItemValue, setHighlightedItemValue] = useState<string | null>(null);
  const resultListRef = useRef<LegendListRef | null>(null);
  const highlightClearedRef = useRef(false);
  const remountSelectionRef = useRef<PendingInputSelection | null>(null);
  function clearTypedHighlight(): void {
    highlightClearedRef.current = true;
    setHighlightedItemValue(null);
  }
  const clientSettings = useClientSettings(selectCommandPaletteClientSettings);
  const {
    activityActive,
    toggleActivity,
    supported: activitySupported = true,
  } = useSidebarActivityToggle();
  const createProject = useAtomCommand(projectEnvironment.create, {
    reportFailure: false,
  });
  const updateProject = useOrchestrationCommand(projectEnvironment.update, {
    label: "project unarchive",
  });
  const { scratchEnvironmentId, scratchWorkspaceRootFor, startScratchThread } = useScratchProject();
  const lookupRepository = useAtomQueryRunner(sourceControlEnvironment.repository, {
    reportFailure: false,
  });
  const loadBrowsePath = useAtomQueryRunner(filesystemEnvironment.browse, {
    reportFailure: false,
    reportDefect: false,
  });
  const cloneRepository = useAtomCommand(sourceControlEnvironment.cloneRepository, {
    reportFailure: false,
  });
  const startProjectClone = useAtomCommand(sourceControlEnvironment.startProjectClone, {
    reportFailure: false,
  });
  const stopThreadSession = useAtomCommand(threadEnvironment.stopSession, {
    reportFailure: false,
  });
  const refreshProviders = useAtomCommand(serverEnvironment.refreshProviders, {
    reportFailure: false,
  });
  const { environments } = useEnvironments();
  const desktopLocalBootstraps = useDesktopLocalBootstraps();
  const primaryEnvironmentId = usePrimaryEnvironmentId();
  const canCreateNote = useAtomValue(notesRpc.write.permissionAtom(primaryEnvironmentId));
  const goatBots = useGoatBotPaletteBots();
  const goatBotNewBot = useGoatBotPaletteNewBot(props.openTemplates);
  const settingsSearchItems = useCommandPaletteSettingsItems(deferredQuery.trim().length > 0);
  const { activeDraftThread, activeThread, defaultProjectRef, handleNewThread } =
    useHandleNewThread();
  const projects = useProjects();
  const referenceThreadRef =
    pathname === "/pull-requests"
      ? environments.some(
          (environment) => environment.serverConfig?.environment.capabilities.pullRequests === true,
        )
        ? PULL_REQUESTS_PANEL_REF
        : null
      : activeThread
        ? scopeThreadRef(activeThread.environmentId, activeThread.id)
        : null;
  const openPanelPullRequestUrl = useOpenPanelPullRequestUrl(referenceThreadRef);
  const activeThreadServerConfig = useServerConfigs().get(
    activeThread?.environmentId ?? ("" as EnvironmentId),
  );
  const canPromoteActiveThread = useCanPromoteThread(activeThread);
  const forkPaletteItems = useForkPaletteItems(activeThread ?? null);
  const promoteThread = usePromoteThread();
  const canShareActiveThreadWithGuest = useAtomValue(
    canShareWithGuestAtom(activeThread?.environmentId ?? ("" as EnvironmentId)),
  );
  const activeThreadReferenceCopyTarget =
    referenceThreadRef === null || (pathname === "/pull-requests" && !openPanelPullRequestUrl)
      ? null
      : resolveThreadReferenceCopyTarget({
          threadId: referenceThreadRef.threadId,
          openPanelPullRequestUrl,
          pullRequests: activeThread?.pullRequests,
          linkedPullRequestUrl:
            activeThread?.linkedPullRequest?.url ?? activeThread?.branchPullRequest?.url ?? null,
        });
  const copyActiveThreadReference = async () => {
    const target = activeThreadReferenceCopyTarget;
    if (target === null) return;
    await copyThreadReference(
      target.kind === "thread" && referenceThreadRef !== null
        ? threadChipCopyTarget(referenceThreadRef, activeThread?.title ?? "Thread")
        : target,
    );
  };
  const allThreads = useProjectOpenThreadShells();
  const keybindings = useAtomValue(primaryServerKeybindingsAtom);
  const providersByEnvironment = useEnvironmentProviders();
  const { changeThemeItem, changeAppearanceItem, changeStyleItem, themeEditorItem } =
    useCommandPaletteThemeItems();
  const currentView = viewStack.at(-1)?.view ?? null;
  // GOAT 2 (lane RP): a view that only explains, in place, why its action cannot run.
  const paletteNotice = (currentView as NoticePaletteView | null)?.notice ?? null;
  const threadSearchQuery = currentView === null && !isActionsOnly ? deferredQuery : "";
  return {
    props,
    activeDraftThread,
    activeThread,
    activeThreadReferenceCopyTarget,
    activeThreadServerConfig,
    activityActive,
    activitySupported,
    allThreads,
    canCreateNote,
    canPromoteActiveThread,
    canShareActiveThreadWithGuest,
    changeAppearanceItem,
    changeStyleItem,
    changeThemeItem,
    clearOpenIntent,
    clearTypedHighlight,
    clientSettings,
    cloneRepository,
    copyActiveThreadReference,
    createProject,
    currentView,
    defaultProjectRef,
    deferredQuery,
    desktopLocalBootstraps,
    dispatchSearch,
    environments,
    forkPaletteItems,
    goatBotNewBot,
    goatBots,
    gt,
    handleNewThread,
    highlightClearedRef,
    highlightedItemValue,
    isActionsOnly,
    keybindings,
    linkedThreadSearch,
    loadBrowsePath,
    lookupRepository,
    m,
    navigate,
    openChildSearch,
    openIntent,
    paletteNotice,
    paletteRouteTarget,
    primaryEnvironmentId,
    projects,
    promoteThread,
    providersByEnvironment,
    query,
    referenceThreadRef,
    refreshProviders,
    remountSelectionRef,
    resultListRef,
    routeThreadRef,
    scratchEnvironmentId,
    scratchWorkspaceRootFor,
    setHighlightedItemValue,
    setLinkedThreadSearch,
    setOpen,
    setQuery,
    settingsSearchItems,
    sshFetchBack,
    startProjectClone,
    startScratchThread,
    stopThreadSession,
    themeEditorItem,
    threadSearchQuery,
    toggleActivity,
    updateProject,
    viewStack,
  };
}

export type PaletteSessionBag = ReturnType<typeof usePaletteSession>;
