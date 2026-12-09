// Right-panel tab strip and surface container for browser, terminal, diff, files, pull requests,
// agents, and side-chat tabs (showing "Side N · <parent title>" tooltips, "Open as a full thread",
// "New side chat", unread dots, and an optional bottom-left overlay slot for SpacesChip).
import { useWebT, webT } from "../../../i18n/index";
import { sideChatNumber } from "../goat2/sideChat/sideChatTabs";
import { useSleepingBrowserTabIds } from "../goat2/browser/shownBrowserTabs";
import {
  LAUNCHER_SHORTCUT_BLOCKING_LAYERS,
  useRightPanelNewShortcut,
} from "../../components/useRightPanelNewShortcut";
import type {
  ContextMenuItem,
  EnvironmentId,
  PreviewSessionSnapshot,
  ResolvedKeybindingsConfig,
} from "@goat/contracts";
import { getTerminalLabel } from "@goat/shared/terminalLabels";
import {
  BrowserUseIcon as Globe2,
  PhoneUseIcon as Smartphone,
} from "../../../components/icons/SurfaceUseIcons.tsx";
import {
  ChevronDownIcon as ChevronDown,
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
  useEffect,
  useEffectEvent,
  useId,
  useState,
} from "react";

import { isElectron } from "~/env";
import type { DesktopPreviewOverlay } from "~/seam/previewStateStore";
import type { RightPanelSurface } from "~/rightPanelStore";
import { cn } from "~/lib/utils";
import { shortcutLabelForCommand, type ShortcutMatchContext } from "~/keybindings";
import { readLocalApi } from "~/localApi";
import { isImeComposingEvent } from "../../../ui-state/ime.ts";
import { useStableCallback } from "~/hooks/useStableCallback";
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
} from "../../components/rightPanelSurfaceAvailability";
import { DisabledReasonTooltip, SurfaceMenuItem } from "../../components/RightPanelSurfaceMenuItem";
import { PreviewPanelShell, type PreviewPanelMode } from "../../components/preview/PreviewPanelShell";
import { previewBridge } from "../../components/preview/previewBridge";
import { dispatchPreviewAction } from "../../components/preview/previewActionBus";
import { preventThumbButtonFocus, takeThumbButtonNavigation } from "../../components/preview/thumbButtons";
import { PullRequestGlyph } from "~/components/pullRequest/pullRequestIcons";
import {
  type PullRequestTabStatusSeed,
  panelTabKeyAction,
  previewFaviconOf,
  RightPanelTab,
  SortableTabList,
  tabAudioState,
} from "../../components/RightPanelTab";
import { usePanelTabLayout } from "../../components/usePanelTabLayout";
import { surfaceShortcutKey } from "~/lib/surfaceShortcutKey";

export interface RightPanelTabsProps {
  mode: PreviewPanelMode;
  maximized?: boolean;
  open?: boolean;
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

function shouldOpenDefaultBrowserProfileFromMenuClick(pointerType: string | undefined): boolean {
  return pointerType !== "touch";
}

type TabContextMenuAction =
  | "rename"
  | "copy-path"
  | "duplicate"
  | "toggle-mute"
  | "close"
  | "close-others"
  | "close-to-right"
  | "close-all"
  | "open-full-thread";

function previewTabIdOf(
  surface: RightPanelSurface,
  sessions: Readonly<Record<string, PreviewSessionSnapshot>>,
): string | null {
  if (surface.kind !== "preview" || !surface.resourceId) return null;
  return sessions[surface.resourceId]?.tabId ?? null;
}

/**
 * Stays disabled until desktop overlay state arrives: a server session id can
 * resolve while the preview manager's createTab is still in flight, and muting
 * then fails with a PreviewTabNotFoundError nothing surfaces to the user.
 */
function tabMuteMenuItem(input: {
  overlay: DesktopPreviewOverlay | null;
  canResolveRuntimeTabId: boolean;
}): { label: string; disabled: boolean } {
  const muted = input.overlay?.audioMuted ?? false;
  return {
    label: muted ? webT("browser.preview.unmuteTab") : webT("browser.preview.muteTab"),
    disabled: input.overlay === null || !input.canResolveRuntimeTabId,
  };
}

type SurfaceShortcutEvent = Pick<
  KeyboardEvent,
  "altKey" | "ctrlKey" | "defaultPrevented" | "isComposing" | "key" | "metaKey"
> &
  Partial<Pick<KeyboardEvent, "code" | "getModifierState" | "keyCode">>;

export function surfaceShortcutActionForKey<
  const Action extends { available: boolean; shortcut: string },
>(actions: readonly Action[], event: SurfaceShortcutEvent): Action | null {
  if (event.defaultPrevented || isImeComposingEvent(event)) return null;
  if (event.metaKey || event.ctrlKey || event.altKey) return null;
  const key = surfaceShortcutKey(event);
  return (
    actions.find((action) => action.available && action.shortcut.toLowerCase() === key) ?? null
  );
}

/** Skip contenteditable=false islands to find their editable host, matching the composer typing guard. */
export function surfaceShortcutTargetsTypingContext(
  target: { closest(selectors: string): unknown } | null,
): boolean {
  return (
    target?.closest('input, textarea, select, [contenteditable]:not([contenteditable="false"])') !=
    null
  );
}

function RightPanelEmptyState(props: {
  onAddBrowser: () => void;
  onAddBrowserInProfile: (profileId: string) => void;
  browserProfiles: ReadonlyArray<{ readonly id: string; readonly name: string }>;
  onAddTerminal: () => void;
  onAddDiff: () => void;
  onAddFiles: () => void;
  onAddPullRequest: () => void;
  onAddPullRequests: () => void;
  onAddDevice: () => void;
  browserAvailable: boolean;
  terminalAvailable: boolean;
  diffAvailable: boolean;
  filesAvailable: boolean;
  pullRequestAvailable: boolean;
  pullRequestsAvailable: boolean;
  deviceAvailable: boolean;
  offeredSurfaces: ReadonlySet<RightPanelLauncherSurface> | undefined;
}) {
  const t = useWebT();
  const [highlight, setHighlight] = useState(-1);

  const allActions = [
    {
      label: t("settings.skillsMcp.builtin.browser.label"),
      kind: "browser",
      icon: Globe2,
      shortcut: "B",
      available: props.browserAvailable,
      disabledReason: t("rightPanel.onlyDesktop"),
      onClick: props.onAddBrowser,
    },
    {
      label: t("settings.projects.symbol.terminal"),
      kind: "terminal",
      icon: TerminalSquare,
      shortcut: "T",
      available: props.terminalAvailable,
      disabledReason: t("rightPanel.whenProject"),
      onClick: props.onAddTerminal,
    },
    {
      label: t("botSidebar.libraryFiles"),
      kind: "files",
      icon: Files,
      shortcut: "F",
      available: props.filesAvailable,
      disabledReason: t("rightPanel.whenProject"),
      onClick: props.onAddFiles,
    },
    {
      label: t("settings.general.jump.diff"),
      kind: "diff",
      icon: FileDiff,
      shortcut: "D",
      available: props.diffAvailable,
      disabledReason: t("rightPanel.gitRepos"),
      onClick: props.onAddDiff,
    },
    {
      label: t("rightPanel.pullRequest"),
      kind: "pullRequest",
      icon: PullRequestGlyph.pullRequest,
      shortcut: "P",
      available: props.pullRequestAvailable,
      disabledReason: t("rightPanel.noBranchPr"),
      onClick: props.onAddPullRequest,
    },
    {
      label: t("threadPr.switcherAria"),
      kind: "pullRequests",
      icon: PullRequestGlyph.link,
      shortcut: "L",
      available: props.pullRequestsAvailable,
      disabledReason: t("rightPanel.noLinkedPr"),
      onClick: props.onAddPullRequests,
    },
    {
      label: t("settings.memory.sync.columnDevice"),
      kind: "device",
      description: t("rightPanel.watchDevice"),
      icon: Smartphone,
      shortcut: "M",
      available: props.deviceAvailable,
      disabledReason: t("rightPanel.fromThread"),
      onClick: props.onAddDevice,
    },
  ] as const;
  const actions = allActions.filter((action) => surfaceOffered(props.offeredSurfaces, action.kind));

  type SurfaceAction = (typeof allActions)[number];

  const availableActions = actions.filter((action) => action.available);
  const highlightIndex =
    availableActions.length === 0 ? -1 : Math.min(highlight, availableActions.length - 1);

  const handleShortcut = useEffectEvent((event: KeyboardEvent) => {
    const action = surfaceShortcutActionForKey(availableActions, event);
    if (!action) return;
    if (document.querySelector(LAUNCHER_SHORTCUT_BLOCKING_LAYERS)) return;
    const target = event.composedPath()[0] ?? event.target;
    if (target instanceof Element && surfaceShortcutTargetsTypingContext(target)) return;
    event.preventDefault();
    event.stopPropagation();
    action.onClick();
  });
  useEffect(() => {
    const handler = (event: KeyboardEvent) => handleShortcut(event);
    window.addEventListener("keydown", handler, true);
    return () => window.removeEventListener("keydown", handler, true);
  }, []);

  const handleKeyDown = (event: ReactKeyboardEvent<HTMLDivElement>) => {
    if (event.defaultPrevented || event.metaKey || event.ctrlKey || event.altKey) return;
    if (availableActions.length === 0) return;
    if (event.key === "ArrowDown" || event.key === "ArrowRight") {
      event.preventDefault();
      setHighlight((highlightIndex + 1) % availableActions.length);
      return;
    }
    if (event.key === "ArrowUp" || event.key === "ArrowLeft") {
      event.preventDefault();
      setHighlight(
        highlightIndex === -1
          ? availableActions.length - 1
          : (highlightIndex - 1 + availableActions.length) % availableActions.length,
      );
      return;
    }
    if (event.key === "Enter") {
      if (event.target !== event.currentTarget) return;
      const action = availableActions[highlightIndex];
      if (!action) return;
      event.preventDefault();
      action.onClick();
    }
  };

  const isHighlighted = (action: SurfaceAction) =>
    highlightIndex !== -1 && availableActions[highlightIndex] === action;

  const actionIcon = (action: SurfaceAction, iconClassName = "size-4") => {
    const Icon = action.icon;
    return (
      <span className="relative inline-flex shrink-0">
        <Icon className={iconClassName} />
      </span>
    );
  };

  return (
    <div
      data-workspace-focus-default
      tabIndex={0}
      onKeyDown={handleKeyDown}
      aria-label={t("rightPanel.openSurface")}
      data-surface-launcher-keys={availableActions.map((action) => action.shortcut).join("")}
      className={cn(
        "scrollbar-gutter-both flex min-h-0 flex-1 items-center justify-center overflow-y-auto px-6 outline-none",
        "pb-(--workspace-topbar-height)",
      )}
    >
      <div className="w-full max-w-xs py-6">
        <h3 className="mb-3 text-center font-medium text-foreground text-sm">{t("rightPanel.openSurface")}</h3>
        <div className="flex flex-col gap-0.5">
          {actions.map((action) =>
            action.available ? (
              <div
                key={action.label}
                className="group relative"
                onMouseEnter={() => setHighlight(availableActions.indexOf(action))}
                onMouseLeave={() =>
                  setHighlight((current) =>
                    current === availableActions.indexOf(action) ? -1 : current,
                  )
                }
              >
                <button
                  type="button"
                  onClick={action.onClick}
                  className={cn(
                    "flex h-8 w-full cursor-pointer items-center gap-2.5 rounded-(--control-radius) px-2.5 text-left text-sm transition-colors group-hover:bg-accent/60",
                    isHighlighted(action) && "bg-accent/60",
                  )}
                >
                  {actionIcon(action, "size-4")}
                  <span
                    className={cn(
                      "min-w-0 flex-1 truncate",
                      action.kind === "browser" && props.browserProfiles.length > 1 && "pr-7",
                    )}
                  >
                    {action.label}
                  </span>
                  <Kbd>{action.shortcut}</Kbd>
                </button>
                {action.kind === "browser" && props.browserProfiles.length > 1 ? (
                  <Menu>
                    <MenuTrigger
                      render={
                        <Button
                          aria-label={t("rightPanel.browserProfile")}
                          className="absolute top-1/2 right-8 -translate-y-1/2"
                          size="icon-xs"
                          variant="ghost-muted"
                        />
                      }
                    >
                      <ChevronDown className="size-3.5" />
                    </MenuTrigger>
                    <MenuPopup align="end" side="bottom" sideOffset={6} className="max-w-56">
                      {props.browserProfiles.map((profile) => (
                        <MenuItem
                          key={profile.id}
                          onClick={() => props.onAddBrowserInProfile(profile.id)}
                        >
                          <span className="min-w-0 truncate">{profile.name}</span>
                        </MenuItem>
                      ))}
                    </MenuPopup>
                  </Menu>
                ) : null}
              </div>
            ) : (
              <DisabledReasonTooltip
                key={action.label}
                reason={action.disabledReason}
                trigger={
                  <div
                    tabIndex={0}
                    aria-disabled="true"
                    className="flex h-8 w-full cursor-default items-center gap-2.5 rounded-(--control-radius) px-2.5 text-left text-sm opacity-50"
                  >
                    {actionIcon(action, "size-4")}
                    <span className="min-w-0 flex-1 truncate">{action.label}</span>
                    <Kbd>{action.shortcut}</Kbd>
                  </div>
                }
              />
            ),
          )}
        </div>
      </div>
    </div>
  );
}

function surfaceTitle(
  surface: RightPanelSurface,
  sessions: Readonly<Record<string, PreviewSessionSnapshot>>,
  terminalLabelsById: ReadonlyMap<string, string>,
  agentsCount: number,
): string {
  switch (surface.kind) {
    case "agents":
      return webT(agentsCount === 1 ? "rightPanel.agentsOne" : "rightPanel.agentsOther", { count: agentsCount });
    case "diff":
      return webT("settings.general.jump.diff");
    case "files":
      return webT("botSidebar.libraryFiles");
    case "file":
      return surface.relativePath.slice(
        Math.max(surface.relativePath.lastIndexOf("/"), surface.relativePath.lastIndexOf("\\")) + 1,
      );
    case "terminal":
      const customLabel = terminalLabelsById.get(surface.activeTerminalId);
      if (customLabel !== undefined) return customLabel;
      const fallback = getTerminalLabel(surface.activeTerminalId);
      const terminalNumber = /^Terminal (\d+)$/.exec(fallback)?.[1];
      return terminalNumber ? webT("rightPanel.terminalNumber", { number: terminalNumber }) : fallback;
    case "pull-request":
      return `#${surface.number}`;
    case "pull-requests":
      return webT("nav.pullRequests");
    case "side-chat": {
      const title = "title" in surface ? surface.title : undefined;
      if (!title) return webT("sideChat.label");
      const number = sideChatNumber(title);
      return number === null ? title : webT("sideChat.numbered", { number });
    }
    case "device":
      return surface.title ?? surface.target?.name ?? webT("settings.memory.sync.columnDevice");
    case "artifact":
      return surface.title || webT("artifacts.panel.tab");
    case "preview": {
      const snapshot = surface.resourceId ? sessions[surface.resourceId] : null;
      if (!snapshot || snapshot.navStatus._tag === "Idle") return webT("settings.skillsMcp.builtin.browser.label");
      if (snapshot.navStatus.title.trim().length > 0) return snapshot.navStatus.title;
      try {
        return new URL(snapshot.navStatus.url).host || webT("settings.skillsMcp.builtin.browser.label");
      } catch {
        return webT("settings.skillsMcp.builtin.browser.label");
      }
    }
  }
}

// Module-level so React only runs this callback ref on mount and unmount;
// a fresh function would re-attach and re-focus on every render.
export function RightPanelTabs(props: RightPanelTabsProps) {
  const t = useWebT();
  const ownsDesktopTitleBar = isElectron && props.mode === "inline";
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
    const action = panelTabKeyAction(event.key, index, tabs.length);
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
          "flex h-[var(--workspace-topbar-height)] min-h-[var(--workspace-topbar-height)] shrink-0 items-center gap-1 pl-2",
          props.mode === "inline" && !props.layoutControls ? "pr-28" : "pr-3",
          ownsDesktopTitleBar && "drag-region",
          ownsDesktopTitleBar && "wco:pr-(--workspace-native-controls-inset)",
          props.mode === "inline" && props.maximized && COLLAPSED_SIDEBAR_TITLEBAR_INSET_CLASS,
        )}
        data-right-panel-tabbar
        onPointerLeave={releaseTabLayout}
        onBlur={(event) => {
          if (!event.currentTarget.contains(event.relatedTarget)) releaseTabLayout();
        }}
      >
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
                      panelId={panelId}
                      onActivate={onActivateTab}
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
                            className="shrink-0"
                            size="icon"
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
          <span aria-hidden className="hidden w-24 shrink-0 wco:block" />
        ) : null}
        {ownsDesktopTitleBar ? (
          <span
            aria-hidden
            className="pointer-events-none fixed top-[var(--workspace-controls-top)] right-[var(--workspace-controls-right)] h-[var(--workspace-topbar-height)] w-28 [-webkit-app-region:no-drag]"
          />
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
