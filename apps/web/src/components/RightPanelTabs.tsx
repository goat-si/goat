// Right-panel tab strip and surface container for browser, terminal, diff, files, pull requests,
// agents, and side-chat tabs (showing "Side N · <parent title>" tooltips, "Open as a full thread",
// "New side chat", unread dots, and an optional bottom-left overlay slot for SpacesChip).
import { useWebT } from "../i18n/index";
import { useSleepingBrowserTabIds } from "../browser/shownBrowserTabs";
import { useRightPanelNewShortcut } from "./useRightPanelNewShortcut";
import type {
  ContextMenuItem,
  EnvironmentId,
  PreviewSessionSnapshot,
  ResolvedKeybindingsConfig,
} from "@goat2/contracts";
import {
  BrowserUseIcon as Globe2,
  PhoneUseIcon as Smartphone,
} from "./icons/SurfaceUseIcons.tsx";
import {
  ChevronLeftIcon as ChevronLeft,
  ChevronRightIcon as ChevronRight,
  FileDiffIcon as FileDiff,
  FilesIcon as Files,
  PlusIcon as Plus,
  MessagesSquareIcon,
  TerminalIcon as TerminalSquare,
} from "~/components/solar";
import {
  type KeyboardEvent as ReactKeyboardEvent,
  type MouseEvent as ReactMouseEvent,
  type ReactNode,
  useId,
  useState,
} from "react";

import { isElectronRenderer } from "~/electronEnv";
import type { DesktopPreviewOverlay } from "~/previewStateStore";
import type { RightPanelSurface } from "~/rightPanelStore";
import { cn } from "~/lib/utils";
import { shortcutLabelForCommand, type ShortcutMatchContext } from "~/keybindings";
import { readLocalApi } from "~/localApi";
import { isImeComposingEvent } from "../ui-state/ime.ts";
import { useStableCallback } from "~/hooks/useStableCallback";
import { usePerceivedPerfPrewarmList } from "~/hooks/usePerceivedPerfPrewarm";
import { Button } from "~/components/ui/button";
import { Tooltip, TooltipPopup, TooltipTrigger } from "~/components/ui/tooltip";
import { Kbd } from "~/components/ui/kbd";
import {
  Menu,
  MenuItem,
  MenuPopup,
  MenuShortcut,
  MenuSub,
  MenuSubPopup,
  MenuSubTrigger,
  MenuTrigger,
} from "~/components/ui/menu";
import { useBrowserDefaults } from "~/browser/browserDefaults";
import { ScrollArea } from "~/components/ui/scroll-area";
import { useTheme } from "~/hooks/useTheme";
import type { PreviewPanelInlineSize } from "~/hooks/usePreviewPanelInlineSize";
import { COLLAPSED_SIDEBAR_TITLEBAR_INSET_CLASS } from "~/workspaceTitlebar";

import {
  surfaceOffered,
  type RightPanelLauncherSurface,
} from "./rightPanelSurfaceAvailability";
import { SurfaceMenuItem } from "./RightPanelSurfaceMenuItem";
import { PreviewPanelShell, type PreviewPanelMode } from "./preview/PreviewPanelShell";
import { previewBridge } from "./preview/previewBridge";
import { dispatchPreviewAction } from "./preview/previewActionBus";
import { preventThumbButtonFocus, takeThumbButtonNavigation } from "./preview/thumbButtons";
import { PullRequestGlyph } from "~/components/pullRequest/pullRequestIcons";
import { BoardGlyph } from "~/board/BoardGlyph";
import "~/i18n/groups/boardTab.ts";
import {
  type PullRequestTabStatusSeed,
  panelTabKeyAction,
  previewFaviconOf,
  RightPanelTab,
  SortableTabList,
  tabAudioState,
} from "./RightPanelTab";
import { usePanelTabLayout } from "./usePanelTabLayout";
import { RightPanelEmptyState } from "./RightPanelEmptyState";
import {
  previewTabIdOf,
  shouldOpenDefaultBrowserProfileFromMenuClick,
  surfaceShortcutActionForKey,
  surfaceShortcutTargetsTypingContext,
  surfaceTitle,
  tabMuteMenuItem,
  type TabContextMenuAction,
} from "./rightPanelSurfaceMenu";

export { surfaceShortcutActionForKey, surfaceShortcutTargetsTypingContext };

export interface RightPanelTabsProps {
  readonly leadingControl?: ReactNode;
  mode: PreviewPanelMode;
  maximized?: boolean;
  open?: boolean;
  /** False when this right panel renders below a shared TopBar (e.g. Artifacts, BotHome) and does not own the window titlebar row. */
  ownsDesktopTitleBar?: boolean | undefined;
  keybindings: ResolvedKeybindingsConfig;
  getShortcutContext: () => ShortcutMatchContext;
  widthStorageKey?: string;
  defaultWidth?: number;
  inlineSize?: PreviewPanelInlineSize;
  layoutControls?: ReactNode;
  surfaces: readonly RightPanelSurface[];
  environmentId: EnvironmentId | null;
  activeSurfaceId: string | null;
  pendingSurfaceIds: ReadonlySet<string>;
  previewSessions: Readonly<Record<string, PreviewSessionSnapshot>>;
  desktopByTabId: Readonly<Record<string, DesktopPreviewOverlay>>;
  /** Maps server-local session ids to desktop runtime ids; session ids cannot address desktop operations. */
  previewRuntimeTabId?: ((tabId: string) => string) | undefined;
  terminalLabelsById: ReadonlyMap<string, string>;
  agentsCount?: number;
  onActivate: (surface: RightPanelSurface) => void;
  /** Optional Hook 4 (right-panel-tab): speculative prewarm when hovering/focusing an inactive tab. */
  onPrewarmSurface?: ((key: string) => void) | undefined;
  onRenameDevice?: (surfaceId: string, title: string) => void;
  onCloseSurface: (surface: RightPanelSurface) => void;
  onCloseOtherSurfaces: (surface: RightPanelSurface) => void;
  onCloseSurfacesToRight: (surface: RightPanelSurface) => void;
  onCloseAllSurfaces: () => void;
  onMoveSurface?: (surfaceId: string, toIndex: number) => void;
  onCopyFilePath: (relativePath: string) => void;
  onDuplicateBrowser?: (surface: RightPanelSurface) => void;
  onAddBrowser: () => void;
  /** Keep separate from the DOM click handler so a MouseEvent cannot become a profile id. */
  onAddBrowserInProfile: (profileId: string) => void;
  onAddTerminal: () => void;
  onAddDiff: () => void;
  onAddFiles: () => void;
  onAddPullRequest: () => void;
  onAddPullRequests: () => void;
  onAddDevice: () => void;
  /** The thread's board tab (Cycle 06): offered when the host serves boards and the thread is on this machine. */
  onAddBoard?: (() => void) | undefined;
  boardAvailable?: boolean | undefined;
  /** The Board tab's needs-you count, drawn after its title; id is the element the tab names in aria-describedby. */
  boardBadge?: ((id: string) => ReactNode) | undefined;
  browserAvailable: boolean;
  terminalAvailable: boolean;
  diffAvailable: boolean;
  filesAvailable: boolean;
  pullRequestAvailable: boolean;
  pullRequestsAvailable: boolean;
  deviceAvailable: boolean;
  /** Surfaces this page offers; omitted means all. The rest are left out of the launcher and menu. */
  offeredSurfaces?: ReadonlySet<RightPanelLauncherSurface> | undefined;
  pullRequestStatusSeeds?: Readonly<Record<string, PullRequestTabStatusSeed>>;
  children: ReactNode;
  /** GOAT 2: the "+" menu's "New side chat" (P3-T's newSideChat); absent when the thread offers no side chat. */
  onAddSideChat?: (() => void) | undefined;
  addSideChatShortcut?: string | undefined;
  /** GOAT 2: a side chat tab's menu item "Open as a full thread". */
  onOpenSideChatThread?: ((threadId: string) => void) | undefined;
  /** GOAT 2: the parent thread's title and status ("<title> · <status>"), for a side chat tab's tooltip "Side N · <parent>". */
  sideChatParentTitle?: string | null | undefined;
  /** Optional 40-char auto-summary per side chat thread id, shown in each Side N tab's tooltip. */
  sideChatSummariesByThreadId?: Readonly<Record<string, string>> | undefined;
  /** Tabs with an unseen reply: renders an unread indicator dot on the tab icon. */
  unreadSurfaceIds?: ReadonlySet<string> | undefined;
  /** Optional non-tab-bar bottom slot inside the right-panel surface area (floating chip on browser tabs or docked status bar on non-browser tabs). */
  bottomOverlay?: ReactNode;
}

// Module-level so React only runs this callback ref on mount and unmount;
// a fresh function would re-attach and re-focus on every render.
export function RightPanelTabs(props: RightPanelTabsProps) {
  const t = useWebT();
  // Separate titlebar-row geometry (both Electron and Web in Threads inline mode, opted out in Artifacts/BotHome/Sheet)
  // from native Electron titlebar chrome (drag-region, WCO right inset, no-drag hit regions).
  const claimsTitleBarRow = props.mode === "inline" && props.ownsDesktopTitleBar !== false;
  const ownsDesktopTitleBar = isElectronRenderer() && claimsTitleBarRow;
  const browserProfiles = useBrowserDefaults().profiles;
  const { resolvedTheme } = useTheme();
  const sleepingBrowserTabIds = useSleepingBrowserTabIds();
  const [renamingDevice, setRenamingDevice] = useState<string | null>(null);
  const {
    attachTabList,
    attachAddButton,
    addButtonRef: addSurfaceTriggerRef,
    scrollState: tabScrollState,
    scrollTabs,
    tabWidth,
    retainedWidth,
    prepareClose,
    release: releaseTabLayout,
  } = usePanelTabLayout({
    ids: props.surfaces.map((surface) => surface.id),
    activeId: props.activeSurfaceId,
    open: props.open !== false,
  });

  const allAddSurfaceActions = [
    {
      label: t("settings.skillsMcp.builtin.browser.label"),
      kind: "browser",
      icon: Globe2,
      shortcut: "B",
      available: props.browserAvailable,
      disabledReason: t("rightPanel.browserDesktopOnly"),
      onClick: props.onAddBrowser,
    },
    {
      label: t("settings.projects.symbol.terminal"),
      kind: "terminal",
      icon: TerminalSquare,
      shortcut: "T",
      available: props.terminalAvailable,
      disabledReason: t("rightPanel.terminalProjectOnly"),
      onClick: props.onAddTerminal,
    },
    {
      label: t("botSidebar.libraryFiles"),
      kind: "files",
      icon: Files,
      shortcut: "F",
      available: props.filesAvailable,
      disabledReason: t("rightPanel.filesProjectOnly"),
      onClick: props.onAddFiles,
    },
    {
      label: t("settings.general.jump.diff"),
      kind: "diff",
      icon: FileDiff,
      shortcut: "D",
      available: props.diffAvailable,
      disabledReason: t("rightPanel.diffRepoOnly"),
      onClick: props.onAddDiff,
    },
    {
      label: t("rightPanel.pullRequest"),
      kind: "pullRequest",
      icon: PullRequestGlyph.pullRequest,
      shortcut: "P",
      available: props.pullRequestAvailable,
      disabledReason: t("rightPanel.branchNoPr"),
      onClick: props.onAddPullRequest,
    },
    {
      label: t("threadPr.switcherAria"),
      kind: "pullRequests",
      icon: PullRequestGlyph.link,
      shortcut: "L",
      available: props.pullRequestsAvailable,
      disabledReason: t("rightPanel.threadNoLinkedPr"),
      onClick: props.onAddPullRequests,
    },
    {
      label: t("settings.memory.sync.columnDevice"),
      kind: "device",
      icon: Smartphone,
      shortcut: "M",
      available: props.deviceAvailable,
      disabledReason: t("rightPanel.devicesThreadOnly"),
      onClick: props.onAddDevice,
    },
    {
      label: t("boardTab.title"),
      kind: "board",
      icon: BoardGlyph,
      shortcut: "O",
      available: props.boardAvailable === true,
      disabledReason: t("rightPanel.fromThread"),
      onClick: () => props.onAddBoard?.(),
    },
  ] as const;
  const addSurfaceActions = allAddSurfaceActions.filter((action) =>
    surfaceOffered(props.offeredSurfaces, action.kind),
  );
  const { addSurfaceMenuOpen, setAddSurfaceMenuOpen, canAddSurface } = useRightPanelNewShortcut(
    props,
    addSurfaceActions,
    addSurfaceTriggerRef,
  );

  const handleAddSurfaceMenuKeyDown = (event: ReactKeyboardEvent<HTMLDivElement>) => {
    const action = surfaceShortcutActionForKey(addSurfaceActions, event.nativeEvent);
    if (!action) return;
    event.preventDefault();
    event.stopPropagation();
    setAddSurfaceMenuOpen(false);
    action.onClick();
  };

  const handleTabContextMenu = async (event: ReactMouseEvent, surface: RightPanelSurface) => {
    event.preventDefault();
    event.stopPropagation();

    const api = readLocalApi();
    if (!api) return;

    const surfaceIndex = props.surfaces.findIndex((entry) => entry.id === surface.id);
    if (surfaceIndex < 0) return;

    const items: ContextMenuItem<TabContextMenuAction>[] = [];
    if (surface.kind === "device" && props.onRenameDevice)
      items.push({ id: "rename", label: t("rightPanel.rename") });
    if (surface.kind === "file" && surface.attachment === undefined) {
      items.push({ id: "copy-path", label: t("settings.skillsMcp.copyPath") });
    }
    const menuPreviewTabId = previewTabIdOf(surface, props.previewSessions);
    const menuOverlay = menuPreviewTabId ? (props.desktopByTabId[menuPreviewTabId] ?? null) : null;
    const menuMuted = menuOverlay?.audioMuted ?? false;
    if (surface.kind === "preview") {
      items.push({
        id: "duplicate",
        label: t("rightPanel.duplicate"),
        disabled: !props.browserAvailable || !menuPreviewTabId || !props.onDuplicateBrowser,
      });
      items.push({
        id: "toggle-mute",
        ...tabMuteMenuItem({
          overlay: menuOverlay,
          canResolveRuntimeTabId: props.previewRuntimeTabId !== undefined,
        }),
      });
    }
    if (surface.kind === "side-chat" && "threadId" in surface && props.onOpenSideChatThread) {
      items.push({ id: "open-full-thread", label: t("sideChat.overflow.openFullThread") });
    }
    items.push(
      { id: "close", label: t("settings.memory.prompt.close") },
      {
        id: "close-others",
        label: t("rightPanel.closeOthers"),
        disabled: props.surfaces.length <= 1,
      },
      {
        id: "close-to-right",
        label: t("rightPanel.closeRight"),
        disabled: surfaceIndex >= props.surfaces.length - 1,
      },
      {
        id: "close-all",
        label: t("rightPanel.closeAll"),
        disabled: props.surfaces.length === 0,
      },
    );

    const action = await api.contextMenu.show(items, { x: event.clientX, y: event.clientY });
    switch (action) {
      case "rename":
        setRenamingDevice(surface.id);
        break;
      case "copy-path":
        if (surface.kind === "file" && surface.attachment === undefined) {
          props.onCopyFilePath(surface.relativePath);
        }
        break;
      case "duplicate":
        props.onDuplicateBrowser?.(surface);
        break;
      case "toggle-mute": {
        const runtimeTabId =
          menuPreviewTabId && menuOverlay
            ? (props.previewRuntimeTabId?.(menuPreviewTabId) ?? null)
            : null;
        if (runtimeTabId) {
          void previewBridge?.setAudioMuted(runtimeTabId, !menuMuted).catch(() => undefined);
        }
        break;
      }
      case "open-full-thread":
        if (surface.kind === "side-chat" && "threadId" in surface) props.onOpenSideChatThread?.(surface.threadId);
        break;
      case "close":
        props.onCloseSurface(surface);
        break;
      case "close-others":
        props.onCloseOtherSurfaces(surface);
        break;
      case "close-to-right":
        props.onCloseSurfacesToRight(surface);
        break;
      case "close-all":
        props.onCloseAllSurfaces();
        break;
      case null:
        break;
    }
  };
  const handleTabAuxClick = (event: ReactMouseEvent, surface: RightPanelSurface) => {
    if (event.button !== 1) return;
    event.preventDefault();
    event.stopPropagation();
    prepareClose(surface.id);
    props.onCloseSurface(surface);
  };
  // Every tab receives these. Parents pass fresh closures on each render, so
  // stable forwarders keep a tab's props equal unless its own surface changed.
  const tabIdPrefix = useId();
  const panelId = `${tabIdPrefix}-panel`;
  const tabIdOf = (surfaceId: string) => `${tabIdPrefix}-tab-${surfaceId}`;
  const newSurfaceShortcut = shortcutLabelForCommand(props.keybindings, "rightPanel.new");
  const handleTabListKeyDown = (event: ReactKeyboardEvent<HTMLDivElement>) => {
    if (
      event.defaultPrevented ||
      isImeComposingEvent(event) ||
      event.altKey ||
      event.ctrlKey ||
      event.metaKey
    )
      return;
    const tabs = [...event.currentTarget.querySelectorAll<HTMLElement>('[role="tab"]')];
    const index = tabs.findIndex((tab) => tab === event.target);
    const surface = props.surfaces[index];
    if (surface === undefined) return;
    if (event.key.toLowerCase() === "m") {
      if (event.repeat) return;
      const previewTabId = previewTabIdOf(surface, props.previewSessions);
      const overlay = previewTabId ? props.desktopByTabId[previewTabId] : null;
      const runtimeTabId = previewTabId && overlay ? props.previewRuntimeTabId?.(previewTabId) : null;
      if (runtimeTabId && overlay) {
        event.preventDefault();
        void previewBridge?.setAudioMuted(runtimeTabId, !overlay.audioMuted).catch(() => undefined);
      }
      return;
    }
    const action = panelTabKeyAction(event, index, tabs.length);
    if (action === null) return;
    event.preventDefault();
    releaseTabLayout();
    switch (action.type) {
      case "focus":
        tabs[action.index]?.focus();
        tabs[action.index]?.scrollIntoView({ block: "nearest", inline: "nearest" });
        break;
      case "activate":
        props.onActivate(surface);
        break;
      case "close":
        // Keep focus in the tab list instead of dropping it on the page.
        (tabs[index + 1] ?? tabs[index - 1])?.focus();
        props.onCloseSurface(surface);
        break;
    }
  };
  const onActivateTab = useStableCallback((surface: RightPanelSurface) => {
    releaseTabLayout();
    props.onActivate(surface);
  });
  const tabPrewarm = usePerceivedPerfPrewarmList("right-panel-tab", props.onPrewarmSurface);
  const onCloseTab = useStableCallback((surface: RightPanelSurface, pointer: boolean) => {
    if (pointer) prepareClose(surface.id);
    else releaseTabLayout();
    props.onCloseSurface(surface);
  });
  const onTabAuxClick = useStableCallback(handleTabAuxClick);
  const onTabContextMenu = useStableCallback(
    (event: ReactMouseEvent, surface: RightPanelSurface) => {
      void handleTabContextMenu(event, surface);
    },
  );
  const onStartRenameTab = useStableCallback((surfaceId: string) => {
    releaseTabLayout();
    setRenamingDevice(surfaceId);
  });
  const onFinishRenameTab = useStableCallback((surfaceId: string, title: string) => {
    props.onRenameDevice?.(surfaceId, title);
    setRenamingDevice(null);
  });

  return (
    <PreviewPanelShell
      workspaceArea
      workspaceFocusKey={`panel:${props.environmentId}:${props.activeSurfaceId ?? "empty"}`}
      mode={props.mode}
      {...(props.maximized !== undefined ? { maximized: props.maximized } : {})}
      {...(props.open !== undefined ? { open: props.open } : {})}
      {...(props.widthStorageKey !== undefined ? { widthStorageKey: props.widthStorageKey } : {})}
      {...(props.defaultWidth !== undefined ? { defaultWidth: props.defaultWidth } : {})}
      {...(props.inlineSize ? { inlineSize: props.inlineSize } : {})}
      onMouseDown={preventThumbButtonFocus}
      onMouseUp={(event) =>
        takeThumbButtonNavigation(
          event,
          props.surfaces.find((surface) => surface.id === props.activeSurfaceId)?.kind === "preview"
            ? dispatchPreviewAction
            : undefined,
        )
      }
    >
      <div
        className={cn(
          "@container/panel-tabs flex h-[var(--workspace-topbar-height)] min-h-[var(--workspace-topbar-height)] shrink-0 items-center gap-1 pl-2",
          props.mode === "inline" && !props.layoutControls ? "pr-28" : "pr-3",
          ownsDesktopTitleBar && "drag-region",
          ownsDesktopTitleBar && "wco:pr-(--workspace-native-controls-inset)",
          claimsTitleBarRow && props.maximized && COLLAPSED_SIDEBAR_TITLEBAR_INSET_CLASS,
        )}
        data-right-panel-tabbar
        data-right-panel-titlebar-owner={ownsDesktopTitleBar ? "true" : "false"}
        onPointerLeave={releaseTabLayout}
        onBlur={(event) => {
          if (!event.currentTarget.contains(event.relatedTarget)) releaseTabLayout();
        }}
      >
        {props.leadingControl ? (
          <div className="flex shrink-0 items-center gap-1 [-webkit-app-region:no-drag]">
            {props.leadingControl}
            <span aria-hidden className="h-4 w-px bg-border" />
          </div>
        ) : null}
        <ScrollArea
          radius="none"
          ref={attachTabList}
          hideScrollbars
          scrollFade
          className={cn(
            "min-w-0 flex-1",
            ownsDesktopTitleBar && tabScrollState.hasOverflow && "[-webkit-app-region:no-drag]",
          )}
          data-right-panel-tab-list
        >
          <div className="flex h-full w-max min-w-full items-center gap-1">
            <div
              {...tabPrewarm.containerProps}
              role="tablist"
              aria-label={t("rightPanel.tabs")}
              aria-orientation="horizontal"
              className="flex shrink-0 items-center gap-1"
              style={{ width: retainedWidth }}
              onKeyDown={handleTabListKeyDown}
            >
              <SortableTabList
                surfaces={props.surfaces}
                onMove={props.onMoveSurface}
                onDragStart={releaseTabLayout}
              >
                {props.surfaces.map((surface) => {
                  const previewTabId = previewTabIdOf(surface, props.previewSessions);
                  const title = surfaceTitle(surface, props.previewSessions, props.terminalLabelsById, props.agentsCount ?? 0);
                  const favicon = previewFaviconOf(
                    surface,
                    props.previewSessions,
                    props.desktopByTabId,
                  );
                  const runtimeTabId = previewTabId ? props.previewRuntimeTabId?.(previewTabId) : undefined;
                  return (
                    <RightPanelTab
                      key={surface.id}
                      surface={surface}
                      width={tabWidth}
                      dragDisabled={!props.onMoveSurface || renamingDevice === surface.id}
                      active={surface.id === props.activeSurfaceId}
                      pending={props.pendingSurfaceIds.has(surface.id)}
                      unread={props.unreadSurfaceIds?.has(surface.id) === true}
                      title={title}
                      tooltip={
                        surface.kind === "side-chat"
                          ? (() => {
                              const summary =
                                "threadId" in surface
                                  ? props.sideChatSummariesByThreadId?.[surface.threadId]
                                  : undefined;
                              const parts = [title, summary, props.sideChatParentTitle].filter(
                                (part): part is string => Boolean(part),
                              );
                              return parts.length > 1 ? parts.join(" · ") : undefined;
                            })()
                          : undefined
                      }
                      audio={tabAudioState(
                        previewTabId ? (props.desktopByTabId[previewTabId] ?? null) : null,
                      )}
                      sleeping={runtimeTabId !== undefined && sleepingBrowserTabIds.has(runtimeTabId)}
                      canToggleAudio={Boolean(previewTabId && props.desktopByTabId[previewTabId] && props.previewRuntimeTabId)}
                      audioRuntimeTabId={
                        previewTabId ? (props.previewRuntimeTabId?.(previewTabId) ?? null) : null
                      }
                      previewUrl={favicon.url}
                      previewCapturedUrl={favicon.capturedUrl}
                      theme={resolvedTheme}
                      environmentId={props.environmentId}
                      pullRequestStatusSeed={props.pullRequestStatusSeeds?.[surface.id]}
                      renaming={renamingDevice === surface.id}
                      canRename={props.onRenameDevice !== undefined}
                      ownsDesktopTitleBar={ownsDesktopTitleBar}
                      tabId={tabIdOf(surface.id)}
                      {...(surface.kind === "board" && props.boardBadge
                        ? { badge: props.boardBadge(tabIdOf(surface.id) + "-count"), badgeId: tabIdOf(surface.id) + "-count" }
                        : {})}
                      panelId={panelId}
                      onActivate={onActivateTab}
                      prewarmHandlers={
                        props.onPrewarmSurface &&
                        surface.id !== props.activeSurfaceId &&
                        (surface.kind === "preview" || surface.kind === "device")
                          ? tabPrewarm.propsFor(`${surface.kind}:${surface.id}`)
                          : undefined
                      }
                      onClose={onCloseTab}
                      onAuxClick={onTabAuxClick}
                      onContextMenu={onTabContextMenu}
                      onStartRename={onStartRenameTab}
                      onFinishRename={onFinishRenameTab}
                    />
                  );
                })}
              </SortableTabList>
            </div>
            {props.open !== false && canAddSurface ? (
              <Menu
                open={addSurfaceMenuOpen}
                onOpenChange={(open) => {
                  releaseTabLayout();
                  setAddSurfaceMenuOpen(open);
                }}
              >
                <Tooltip>
                  <TooltipTrigger
                    render={
                      <MenuTrigger
                        ref={attachAddButton}
                        render={
                          <Button
                            aria-label={t("rightPanel.addSurface")}
                            aria-keyshortcuts={newSurfaceShortcut ?? undefined}
                            className="size-7 shrink-0 rounded-[var(--chrome-radius-btn)] focus-visible:ring-[var(--goat2-focus-ring)] sm:size-7"
                            size="icon-sm"
                            variant="ghost-muted"
                          />
                        }
                      />
                    }
                  >
                    <Plus className="size-4" />
                  </TooltipTrigger>
                  <TooltipPopup side="bottom">
                    {t("rightPanel.openSurface")}
                    {newSurfaceShortcut ? <Kbd className="ms-2">{newSurfaceShortcut}</Kbd> : null}
                  </TooltipPopup>
                </Tooltip>
                <MenuPopup
                  align="start"
                  side="bottom"
                  sideOffset={6}
                  onKeyDownCapture={handleAddSurfaceMenuKeyDown}
                >
                  {addSurfaceActions.map((action) => {
                    const Icon = action.icon;
                    if (action.kind === "browser" && action.available) {
                      return (
                        <MenuSub key={action.label}>
                          <MenuSubTrigger
                            className="[&>svg:last-child]:ms-0"
                            aria-keyshortcuts={action.shortcut}
                            onClick={(event) => {
                              const pointerType =
                                "pointerType" in event.nativeEvent &&
                                typeof event.nativeEvent.pointerType === "string"
                                  ? event.nativeEvent.pointerType
                                  : undefined;
                              if (!shouldOpenDefaultBrowserProfileFromMenuClick(pointerType))
                                return;
                              setAddSurfaceMenuOpen(false);
                              action.onClick();
                            }}
                          >
                            <Icon />
                            {action.label}
                            <MenuShortcut>{action.shortcut}</MenuShortcut>
                          </MenuSubTrigger>
                          <MenuSubPopup className="max-w-56">
                            {browserProfiles.map((profile) => (
                              <MenuItem
                                key={profile.id}
                                onClick={() => props.onAddBrowserInProfile(profile.id)}
                              >
                                <span className="min-w-0 truncate">{profile.name}</span>
                              </MenuItem>
                            ))}
                          </MenuSubPopup>
                        </MenuSub>
                      );
                    }
                    return (
                      <SurfaceMenuItem
                        key={action.label}
                        available={action.available}
                        disabledReason={action.disabledReason}
                        shortcut={action.shortcut}
                        onClick={action.onClick}
                      >
                        <Icon />
                        {action.label}
                      </SurfaceMenuItem>
                    );
                  })}
                  {props.onAddSideChat ? (
                    <MenuItem
                      onClick={() => {
                        setAddSurfaceMenuOpen(false);
                        props.onAddSideChat?.();
                      }}
                    >
                      <MessagesSquareIcon />
                      {t("sideChat.overflow.newSideChat")}
                      {props.addSideChatShortcut ? <MenuShortcut>{props.addSideChatShortcut}</MenuShortcut> : null}
                    </MenuItem>
                  ) : null}
                </MenuPopup>
              </Menu>
            ) : null}
          </div>
        </ScrollArea>
        {tabScrollState.hasOverflow ? (
          <div
            className="flex shrink-0 items-center gap-0.5 [-webkit-app-region:no-drag]"
            data-right-panel-scroll-controls=""
            role="group"
            aria-label={t("rightPanel.scrollTabs")}
          >
            <Tooltip>
              <TooltipTrigger
                render={
                  <span className="inline-flex">
                    <Button
                      aria-label={t("rightPanel.scrollLeft")}
                      disabled={!tabScrollState.canScrollLeft}
                      onClick={() => scrollTabs(-1)}
                      size="icon-xs"
                      variant="ghost"
                    >
                      <ChevronLeft />
                    </Button>
                  </span>
                }
              />
              <TooltipPopup>{t("rightPanel.scrollLeft")}</TooltipPopup>
            </Tooltip>
            <Tooltip>
              <TooltipTrigger
                render={
                  <span className="inline-flex">
                    <Button
                      aria-label={t("rightPanel.scrollRight")}
                      disabled={!tabScrollState.canScrollRight}
                      onClick={() => scrollTabs(1)}
                      size="icon-xs"
                      variant="ghost"
                    >
                      <ChevronRight />
                    </Button>
                  </span>
                }
              />
              <TooltipPopup>{t("rightPanel.scrollRight")}</TooltipPopup>
            </Tooltip>
          </div>
        ) : null}
        {props.layoutControls}
        {ownsDesktopTitleBar && !props.layoutControls ? (
          <>
            <span aria-hidden className="hidden w-24 shrink-0 wco:block" />
            <span
              aria-hidden
              className="pointer-events-none fixed top-[var(--workspace-controls-top)] right-[var(--workspace-controls-right)] h-[var(--workspace-topbar-height)] w-28 [-webkit-app-region:no-drag]"
            />
          </>
        ) : null}
      </div>
      <div
        className="relative flex min-h-0 min-w-0 flex-1 flex-col"
        data-right-panel-surface-content
        {...(props.activeSurfaceId === null
          ? {}
          : { role: "tabpanel", id: panelId, "aria-labelledby": tabIdOf(props.activeSurfaceId) })}
      >
        {props.activeSurfaceId === null ? (
          <RightPanelEmptyState
            onAddBrowser={props.onAddBrowser}
            onAddBrowserInProfile={props.onAddBrowserInProfile}
            browserProfiles={browserProfiles}
            onAddTerminal={props.onAddTerminal}
            onAddDiff={props.onAddDiff}
            onAddFiles={props.onAddFiles}
            onAddPullRequest={props.onAddPullRequest}
            onAddPullRequests={props.onAddPullRequests}
            onAddDevice={props.onAddDevice}
            onAddBoard={props.onAddBoard}
            boardAvailable={props.boardAvailable === true}
            browserAvailable={props.browserAvailable}
            terminalAvailable={props.terminalAvailable}
            diffAvailable={props.diffAvailable}
            filesAvailable={props.filesAvailable}
            pullRequestAvailable={props.pullRequestAvailable}
            pullRequestsAvailable={props.pullRequestsAvailable}
            deviceAvailable={props.deviceAvailable}
            offeredSurfaces={props.offeredSurfaces}
          />
        ) : (
          props.children
        )}
        {props.bottomOverlay}
      </div>
    </PreviewPanelShell>
  );
}
