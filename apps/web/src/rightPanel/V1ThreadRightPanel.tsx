import "../i18n/groups/boardTab.ts";
import { webT } from "../i18n/index";
import { JoinAsidePlace } from "../onboarding/joinAsidePlace.tsx";
import { ContentPanelSurface, isContentSurface } from "./ContentPanelSurface.tsx";
import type { ContentSurface } from "../rightPanelContentTabs.ts";
import { AttachmentPanelSurface } from "./AttachmentPanelSurface.tsx";
import { PanelThreadContext } from "./panelThreadContext.ts";
import { findThreadCard } from "../host/threadIdentity.ts";
import { withBoardSurface } from "../board/boardPanel.ts";
import { closeThreadRightPanelTab, offeredRightPanelSurfaces, registerThreadSurfaceCloser, rightPanelThreadRef, toggleThreadRightPanelMaximized, useThreadRightPanel } from "./rightPanelControls.ts";
// The controls moved to rightPanelControls.ts; re-exported for the callers and tests that import them from here.
export { closeThreadRightPanelTab, offeredRightPanelSurfaces, OFFERED_SURFACES, OFFERED_SURFACES_WITH_FORGE, OFFERED_SURFACES_WITH_LINKED_PR, openThreadPullRequest, openThreadPullRequestsList, registerThreadSurfaceCloser, rightPanelThreadRef, toggleThreadBrowser, toggleThreadDiffPanel, toggleThreadRightPanel, toggleThreadRightPanelMaximized, useThreadRightPanel } from "./rightPanelControls.ts";
// Right-panel mount for GOAT 2 threads: connects per-thread surfaces (Browser, Terminal, Files, Changes, Pull Requests, Side
// Chat, Agents, Board, Artifact) to rightPanelStore, wires per-profile browser tabs, anchors the SpacesChip inside the surface area.
import { scopedThreadKey, scopeThreadRef } from "@goat2/client/scoped-refs";
import { formatFilePathForClipboard } from "@goat2/client/media-actions";
import { ThreadId, type ScopedThreadRef } from "@goat2/contracts";
import { resolvePathLinkTarget } from "@goat2/client/file-links";
import { lazy, Suspense, useEffect, useState, type MouseEvent as ReactMouseEvent, type ReactNode } from "react";
import { useLatestRef } from "../lib/useLatest.ts";
import type { PreviewSessionSnapshot } from "@goat2/contracts";
import type { PullRequestSummary } from "@goat2/contracts-rs";
import { useOptionalHostClient } from "../host/HostProvider.tsx";
import { closeHostBrowserTabs } from "../browser/hostBrowserTabClose.ts";
import { effectiveThreadCwd, worktreeNotReadyReason } from "../host/threadCwd.ts";
import { useWebT } from "../i18n/index.ts";
import { browserRecoveryRoute, LazyRouteBoundary, LazyRouteLoaded } from "../components/LazyRouteBoundary.tsx";
import { RouteSuspenseFallback } from "../components/RouteSuspenseFallback.tsx";
import { RightPanelTabs } from "../components/RightPanelTabs";
import { RightPanelSheet } from "../components/RightPanelSheet";
import {
  ArchiveIcon,
  ChevronDownIcon,
  ChevronRightIcon,
  ChevronLeftIcon,
  EllipsisIcon,
  ExternalLinkIcon,
  MessagesSquareIcon,
  UndoIcon,
} from "../components/solar";
import { Button } from "../components/ui/button";
import { Popover, PopoverPopup, PopoverTrigger } from "../components/ui/popover";
import { Tooltip, TooltipPopup, TooltipTrigger } from "../components/ui/tooltip";
import { stackedThreadToast, toastManager } from "../components/ui/toast";
import { V1DialogPortalContainer, v1SheetPortalRoot } from "../lib/base-ui/portalRoot";
import {
  type RightPanelLauncherSurface,
} from "../components/rightPanelSurfaceAvailability";
import { requestWorkspaceFocus, workspaceAreaProps } from "../lib/workspaceFocus";
import { PanelLayoutControls, RightPanelMaximizeControl } from "../components/chat/PanelLayoutControls";
import { usePreviewPanelInlineSize } from "../hooks/usePreviewPanelInlineSize";
import { useMediaQuery } from "../hooks/useMediaQuery";
import { useStableCallback } from "../hooks/useStableCallback";
import { usePanelAnimationSettings, usePanelPresence } from "../panelAnimations";
import { RIGHT_PANEL_INLINE_LAYOUT_MEDIA_QUERY } from "../rightPanelLayout";
import {
  selectThreadRightPanelState,
  useRightPanelStore,
  type RightPanelSurface,
} from "../rightPanelStore";
import type { ShortcutMatchContext } from "../keybindings";
import { shortcutLabelForCommand } from "../keybindings";
import { focusActivePanelTerminal, focusTerminal, getTerminalFocusOwner } from "../lib/terminalFocus";
import { randomUUID } from "../lib/utils";
import { isElectron } from "../electronEnv";
import { GOAT2_ENVIRONMENT_ID } from "../environment";
import { cardShell } from "../sidebar/cardShell";
import { PARENT_STATUS_KEYS, sideChatParentStatus } from "../components/sideChat/sideChat.logic";
import type { ThreadCard } from "@goat2/contracts-rs";
import { useSideChatUnread } from "./sideChatUnread";
import { retainViewedRightPanelThread } from "./viewedRightPanelThreads";
import { listArchivedSideChatThreads } from "../sideChat/sideChatTabs";
import { useSideChatSummaries } from "./sideChatSummaries.ts";
import { readPermanentSideChatLabels, restoreSideChat } from "../sideChat/sideChatPort";
import {
  goat2PreviewSnapshot,
  openGoat2BrowserTab,
  resolveGoat2RuntimeTabId,
  setGoat2BrowserTabViewport,
  useGoat2ThreadBrowser,
} from "../previewStateStore";
import { goat2RuntimeTabId } from "../browser/browserRuntimeTabId";
import { previewBridge } from "../components/preview/previewBridge";
import { PersistentThreadTerminalPanel } from "../components/PersistentThreadTerminals";
import { terminalLabelsOf, useThreadTerminals } from "../state/threadTerminals";
import { useLocalNodeId } from "../state/fleetSnapshot";
import { AppAtomRegistryProvider } from "../rpc/atomRegistry";
import { useThreadTerminalDrawer } from "../V1ThreadTerminal";
import { useResolvedKeybindings } from "../keybindingsStore";
import { useTerminalContextInserter } from "../terminal/terminalContextInsert";
import { terminalSurfaceCloses } from "../terminal/terminalSurfaceClose";
import { V1FilesSurface } from "../files/V1FilesSurface";
import { V1ChangesSurface } from "../changes/V1ChangesSurface";
import {
  resolveThreadCurrentBranch,
  resolveThreadPullRequests,
  useForgePort,
} from "../forge/forgePort";
import { V1PullRequestsSurface } from "../forge/V1PullRequestsSurface";
import { V1PullRequestDetailSurface } from "../forge/V1PullRequestDetailSurface";
import { SpacesChip } from "../preview/SpacesChip";
import type { Goat2BrowserAskPage } from "../browser/V1BrowserTab";
import { runPerceivedPerfPrewarm } from "../lib/perceivedPerfPrewarm.ts";
import { appPageId } from "../goat-apps/appPages.ts";
import { appsOffered } from "../goat-apps/deferredApps.ts";
import { goatAppHasDeviation, goatAppsStore, useGoatAppsState } from "../goat-apps/GoatAppsStore.ts";
import { GoatAppUtilityMenu } from "../goat-apps/GoatAppsTabBar.tsx";
import { openGoatAppsHub } from "../goat-apps/navigation.ts";

const loadBrowserTab = () => import("../browser/V1BrowserTab");
const loadDeviceTab = () => import("../device/V1DeviceTab");
const V1BrowserTab = lazy(() => loadBrowserTab().then((module) => ({ default: module.V1BrowserTab })));
const V1DeviceTab = lazy(() => loadDeviceTab().then((module) => ({ default: module.V1DeviceTab })));

function prewarmRightPanelSurface(key: string): void {
  void runPerceivedPerfPrewarm("right-panel-tab", key, key.startsWith("preview:") ? loadBrowserTab : loadDeviceTab).catch(() => undefined);
}

const NO_PENDING: ReadonlySet<string> = new Set();

type UnavailableKind = Exclude<RightPanelSurface["kind"], "side-chat" | "preview" | "agents" | "device" | ContentSurface["kind"]>;

function UnavailableSurface({ surface }: { surface: Extract<RightPanelSurface, { kind: UnavailableKind }> }) {
  const t = useWebT();
  // P3-T / P3-F / P3-D: terminal, files, and diff tabs are live; one kept from a thread that lacks a workspace folder or
  // thread id shows v1's disabled reason. A Pull Requests tab kept on a host without forge says so, as the Pulls screen does.
  if (surface.kind === "terminal") {
    return <p data-unavailable-surface="terminal" className="m-auto max-w-xs px-6 text-center text-muted-foreground text-sm">{t("rightPanel.terminalProjectOnly")}</p>;
  }
  if (surface.kind === "files" || surface.kind === "file") {
    return <p data-unavailable-surface="files" className="m-auto max-w-xs px-6 text-center text-muted-foreground text-sm">{t("rightPanel.filesProjectOnly")}</p>;
  }
  if (surface.kind === "board") {
    // A Board tab kept for a thread whose host no longer serves boards, or stopped forwarding them.
    return <p data-unavailable-surface="board" className="m-auto max-w-xs px-6 text-center text-muted-foreground text-sm">{t("boardTab.notServedHere")}</p>;
  }
  if (surface.kind === "diff") {
    return <p data-unavailable-surface="diff" className="m-auto max-w-xs px-6 text-center text-muted-foreground text-sm">{t("rightPanel.diffRepoOnly")}</p>;
  }
  if (surface.kind !== "pull-request" && surface.kind !== "pull-requests") {
    // A new right-panel kind must say its own reason here instead of inheriting the forge sentence.
    const unhandled: never = surface;
    return unhandled;
  }
  return <p data-unavailable-surface="pull-requests" className="m-auto max-w-xs px-6 text-center text-muted-foreground text-sm">{t("pulls.unavailableDescription")}</p>;
}

export interface V1ThreadRightPanelProps {
  readonly back?: { readonly label: string; readonly onClick: () => void };
  readonly threadId: string | null;
  /** An open external job (no thread) keeps its tabs under its own key, and names the thread each pull request came from. */
  readonly panelKey?: string | undefined;
  readonly pullRequestSource?: ((at: { readonly host?: string | undefined; readonly repository: string; readonly number: number }) => { readonly threadId: string; readonly cwd: string | null } | null) | undefined;
  /** The thread's workspace folder; v1 offers terminal and files only with an active project. */
  readonly cwd: string | null;
  /** The row the panel shares with the chat column (v1 workspaceLayoutElement): caps the panel's width. */
  readonly container: HTMLElement | null;
  /** The narrowest the chat column beside the panel may become (default 360 px); the bot chat keeps 480 (UX audit R13). */
  readonly siblingMinWidth?: number | undefined;
  /** The whole page (Artifacts, no chat): maximized frame while open, never a sheet, no Maximize (surfaces.types.ts). */
  readonly fullPane?: boolean | undefined;
  /** True when an outer host (Bot Chat's overlay sheet) already owns sheet presentation, keeping inline mode and its resize handle below 980px. */
  readonly disableSheet?: boolean | undefined;
  /** False when this panel sits below a shared TopBar (Artifacts, BotHome) rather than at the window's top edge. */
  readonly ownsDesktopTitleBar?: boolean | undefined;
  /** The page of a side chat tab, by side thread id (P3-T's V1SideChatSurface); null when the thread offers no side chat (v1 draws nothing). */
  readonly sideChat?: ((threadId: string) => ReactNode) | null;
  /** P3-T: closes side chat tabs (archives their side chats); without it they close as any tab. */
  readonly onCloseSideChats?: (threadIds: readonly string[]) => void;
  /** Restores an archived side chat from the archive drawer (defaults to host archive_thread { archived: false }). */
  readonly onRestoreSideChat?: ((threadId: string, label: string) => void) | undefined;
  /** P3-T: opens a side chat as a full thread; the tab menu's "Open as a full thread" (P3-W's RightPanelTabs) calls it. */
  readonly onOpenSideChatThread?: (threadId: string) => void;
  /** P3-T's newSideChat (focus its composer): the "+" menu's "New side chat"; absent when the thread offers no side chat. */
  readonly onNewSideChat?: (() => void) | undefined;
  readonly newSideChatShortcut?: string | undefined;
  /** The parent thread's card (and the cards its shell reads), for a side chat tab's tooltip "Side N · <title> · <status>"
   * (PRD part3/side-chat.md section 3); the status is v1's sideChatParentStatus, as V1SideChatSurface shows it. */
  readonly sideChatParent?: { readonly card: ThreadCard; readonly cards: Readonly<Record<string, ThreadCard>> } | null | undefined;
  /** Ask in a Browser tab: puts the page into this thread's composer. Absent when there is no composer (Ask hidden). */
  readonly onAsk?: ((page: Goat2BrowserAskPage) => void) | undefined;
  readonly onOpenThread?: ((threadId: string) => void) | undefined;
  /** Opens a store key a surface already resolved (a space's thread, spaceThreadKey) as it is: a local space seen from
   * a remote thread keeps its raw (local) key. onOpenThread when absent. */
  readonly onOpenThreadKey?: ((threadKey: string) => void) | undefined;
  readonly agentsCount?: number | undefined;
  readonly agentsSurface?: ((selectedAgentKey: string | undefined, selectionRevision: number | undefined, sourceThreadId: string | undefined, history?: boolean) => ReactNode) | undefined;
  /** The thread's Board tab page (the lazy board, Cycle 06); visible is false while the panel is closed or closing. Absent
   * when the host cannot serve boards for this thread: the launcher then offers no Board. */
  readonly boardSurface?: ((visible: boolean) => ReactNode) | undefined;
  /** The Board tab's needs-you count (lazy); id is the element the tab names in aria-describedby. */
  readonly boardBadge?: ((id: string) => ReactNode) | undefined;
  /** The board's needs-you chip (lazy, opens the Board tab), drawn by the panel controls while the strip has no Board tab. */
  readonly boardChip?: ReactNode;
}

// The side chat tooltip's parent part (v1 sideChatParentStatus over the parent's shell, the same call V1SideChatSurface
// makes for its empty-state status, so both always agree).
const IDLE_PARENT = { runtime: null, latestRun: null, hasPendingApprovals: false, hasPendingUserInput: false, goal: null } as const;
function sideChatParentLabel(parent: V1ThreadRightPanelProps["sideChatParent"], localNodeId: string | null, t: ReturnType<typeof useWebT>): string | null {
  if (!parent) return null;
  const status = sideChatParentStatus(cardShell(parent.card, parent.cards, localNodeId) ?? IDLE_PARENT);
  const key = PARENT_STATUS_KEYS[status.label];
  return parent.card.title + " · " + (key === undefined ? status.label : t(key));
}

const sideChatThreadId = (surface: RightPanelSurface): string | null =>
  surface.kind === "side-chat" && "threadId" in surface ? surface.threadId : null;

const NO_CARDS: Readonly<Record<string, ThreadCard>> = {};

export function V1ThreadRightPanel(props: V1ThreadRightPanelProps) {
  const panel = useThreadRightPanel(props.panelKey ?? props.threadId, props.fullPane === true, props.disableSheet === true);
  const panelKey = scopedThreadKey(panel.ref);
  // ratchet-allow react-effect-hooks -- tracks the currently viewed thread so Goat2BrowserHost auto-reveals agent tabs only for the active thread
  useEffect(() => retainViewedRightPanelThread(panelKey), [panelKey]);
  const { active: animationsActive, durationMs } = usePanelAnimationSettings();
  // v1 ChatView.tsx:996-1003,4115: the panel stays mounted only while open and for its close animation, so a closed
  // panel keeps no tab row, resize observers or surface mounted.
  const presence = usePanelPresence(panel.open, true, animationsActive, panelKey, durationMs);
  if (!presence.present) return null;
  return <PresentRightPanel {...props} panel={panel} animationsActive={animationsActive} durationMs={durationMs} />;
}

function PresentRightPanel(
  props: V1ThreadRightPanelProps & {
    readonly panel: ReturnType<typeof useThreadRightPanel>;
    readonly animationsActive: boolean;
    readonly durationMs: number;
  },
) {
  const { panel, animationsActive, durationMs } = props;
  const webT = useWebT();
  const localNodeId = useLocalNodeId(props.sideChatParent != null);
  const { ref, open, maximized, sheet } = panel;
  const state = useRightPanelStore((s) => selectThreadRightPanelState(s.byThreadKey, ref));
  const inlineSize = usePreviewPanelInlineSize({
    container: props.container,
    siblingMinWidth: props.siblingMinWidth,
    // One width for every thread (PRD part3/side-chat.md section 3: "스레드 상관없이 마지막 폭 기억"): v1's default key
    // goat:preview-panel-width, where v1 ChatView.tsx:4119 keeps one per thread.
  });
  const store = useRightPanelStore.getState;
  const hasWorkspace = props.cwd !== null && props.cwd !== "";
  const client = useOptionalHostClient();
  const worktreeNotice =
    !hasWorkspace && client && props.threadId
      ? worktreeNotReadyReason(findThreadCard(client.getSnapshot().state.cards, props.threadId))
      : null;
  // A tab another thread opened reads that thread's folder: an agent can run in its own worktree.
  const sourceCwd = (threadId: string | undefined) => {
    const source = threadId !== undefined && client ? findThreadCard(client.getSnapshot().state.cards, threadId) : null;
    return source ? effectiveThreadCwd(source) : props.cwd;
  };
  const { port: forgePort, enabled: forgeEnabled, reconnecting, version: forgeVersion } = useForgePort(client);
  const showForge = forgeEnabled || reconnecting;
  const linkedPrScope = `${props.threadId ?? ""}\u0000${props.cwd ?? ""}`;
  const currentBranch = resolveThreadCurrentBranch(client, props.threadId);
  const [linkedPrEntry, setLinkedPrEntry] = useState<{
    readonly scope: string;
    readonly prs: ReadonlyArray<PullRequestSummary>;
  }>({ scope: linkedPrScope, prs: [] });
  const linkedPrs = linkedPrEntry.scope === linkedPrScope ? linkedPrEntry.prs : [];
  const linkedPr = linkedPrs[0] ?? null;
  // ratchet-allow react-effect-hooks -- resolves all thread-linked PRs for launcher availability only while right panel is open and forge capability is active
  useEffect(() => {
    if (reconnecting && open && props.threadId !== null) return;
    if (!forgeEnabled || !open || props.threadId === null) {
      setLinkedPrEntry({ scope: linkedPrScope, prs: [] });
      return;
    }
    setLinkedPrEntry((prev) =>
      prev.scope === linkedPrScope ? prev : { scope: linkedPrScope, prs: [] },
    );
    let cancelled = false;
    void forgePort
      .getThreadPullRequest({ threadId: props.threadId })
      .then((res) => {
        if (!cancelled) {
          setLinkedPrEntry({
            scope: linkedPrScope,
            prs: resolveThreadPullRequests(res, currentBranch),
          });
        }
      })
      .catch(() => {
        if (!cancelled) setLinkedPrEntry({ scope: linkedPrScope, prs: [] });
      });
    return () => { cancelled = true; };
  }, [forgeEnabled, reconnecting, open, props.threadId, props.cwd, linkedPrScope, currentBranch, forgeVersion, forgePort]);
  // The thread's terminal registry, for "+" -> Terminal: a new tab gets a host terminal, never a made-up id.
  // Its summaries also name the terminal tabs, as the drawer names its rows (v1 ChatView.tsx:902-910, 4138).
  const { registry: terminals, state: terminalState } = useThreadTerminals(client, hasWorkspace ? props.threadId : null);
  const terminalLabels = terminalLabelsOf(terminalState.summaries);
  const terminalDrawer = useThreadTerminalDrawer(props.threadId, props.cwd);
  const keybindings = useResolvedKeybindings();
  const terminalShortcutLabels = {
    split: shortcutLabelForCommand(keybindings, "terminal.split") ?? undefined,
    splitVertical: shortcutLabelForCommand(keybindings, "terminal.splitVertical") ?? undefined,
    create: shortcutLabelForCommand(keybindings, "terminal.new") ?? undefined,
    close: shortcutLabelForCommand(keybindings, "terminal.close") ?? undefined,
  };
  const handleAddTerminalContext = useTerminalContextInserter(props.threadId);
  const activeSurface = state.surfaces.find((surface) => surface.id === state.activeSurfaceId) ?? null;
  const pullRequestSource = activeSurface?.kind === "pull-request" ? props.pullRequestSource?.(activeSurface) : undefined;
  // v1 ChatView feeds the tab frame its preview sessions and desktop overlays; GOAT 2's come from the local registry.
  const browser = useGoat2ThreadBrowser(ref);
  const previewSessions: Record<string, PreviewSessionSnapshot> = {};
  for (const tab of Object.values(browser.tabs)) {
    previewSessions[tab.tabId] = goat2PreviewSnapshot(
      ref.threadId,
      tab,
      browser.desktopByTabId[tab.tabId] ?? null,
      browser.viewportByTabId[tab.tabId],
    );
  }
  const previewRuntimeTabId = useStableCallback(
    (tabId: string) => resolveGoat2RuntimeTabId(ref, browser.tabs[tabId], goat2RuntimeTabId, tabId) ?? goat2RuntimeTabId(ref, tabId),
  );
  const getShortcutContext = useStableCallback(
    (): ShortcutMatchContext => ({
      // v1 ChatView.tsx:2741 (terminalFocus: getTerminalFocusOwner() !== null): any focused terminal, drawer or panel tab,
      // keeps mod+t ("rightPanel.new" only when !terminalFocus, keybindings.ts:181).
      terminalFocus: getTerminalFocusOwner() !== null,
      terminalOpen: terminalDrawer.open,
      previewFocus: false,
      previewOpen: activeSurface?.kind === "preview",
      isWeb: !isElectron,
      isDesktop: isElectron,
    }),
  );
  const parentCards = props.sideChatParent?.cards ?? NO_CARDS;
  const parentCardId = props.sideChatParent?.card.id ?? null;
  const sideChatSummariesByThreadId = useSideChatSummaries(client, parentCardId, parentCards);
  const archivedSideChatCards =
    parentCardId !== null ? listArchivedSideChatThreads(parentCards, parentCardId) : [];
  const sideChatPermanentLabels =
    parentCardId !== null && archivedSideChatCards.length > 0
      ? readPermanentSideChatLabels(parentCards, parentCardId)
      : null;
  const archivedSideChats = archivedSideChatCards.map((card) => ({
    threadId: card.id,
    label: sideChatPermanentLabels?.get(card.id) ?? card.title,
    summary: sideChatSummariesByThreadId[card.id] ?? null,
  }));
  const [sideChatMenuOpen, setSideChatMenuOpen] = useState(false);
  const [archivedListExpanded, setArchivedListExpanded] = useState(false);
  const [goatAppMenuState, setGoatAppMenuState] = useState<{
    readonly source: "button" | "context";
    readonly surfaceId: string;
    readonly appId: string;
    readonly anchor: { readonly x: number; readonly y: number } | null;
  } | null>(null);
  const hasGoatAppSurface = appsOffered() && state.surfaces.some((surface) => surface.kind === "goat-app");
  const goatAppsSnap = useGoatAppsState();
  if (hasGoatAppSurface) goatAppsStore.ensureLoaded();
  const rightPanelPlace = scopedThreadKey(ref);
  const activeGoatApp =
    appsOffered() && activeSurface?.kind === "goat-app"
      ? (goatAppsSnap.installed.find((entry) => entry.manifest.id === activeSurface.appId) ?? null)
      : null;
  const contextGoatApp =
    appsOffered() && goatAppMenuState?.source === "context"
      ? (goatAppsSnap.installed.find((entry) => entry.manifest.id === goatAppMenuState.appId) ?? null)
      : null;
  const pendingSurfaceIds = (() => {
    if (!hasGoatAppSurface) return NO_PENDING;
    let ids: Set<string> | null = null;
    for (const surface of state.surfaces) {
      if (surface.kind !== "goat-app") continue;
      const installed = goatAppsSnap.installed.find((entry) => entry.manifest.id === surface.appId);
      if (installed && goatAppHasDeviation(installed)) {
        if (ids === null) ids = new Set<string>();
        ids.add(surface.id);
      }
    }
    return ids ?? NO_PENDING;
  })();
  const handleAppTabContextMenuCapture = (event: ReactMouseEvent<HTMLDivElement>) => {
    if (!hasGoatAppSurface) return;
    const target = event.target instanceof Element ? event.target : null;
    const tabEl = target?.closest<HTMLElement>("[data-right-panel-tab]");
    if (!tabEl) return;
    const tabList = tabEl.closest('[role="tablist"]');
    if (!tabList) return;
    const allTabs = [...tabList.querySelectorAll<HTMLElement>("[data-right-panel-tab]")];
    const idx = allTabs.indexOf(tabEl);
    const clickedSurface = idx >= 0 ? state.surfaces[idx] : undefined;
    if (!clickedSurface || clickedSurface.kind !== "goat-app") return;
    const targetApp = goatAppsSnap.installed.find((entry) => entry.manifest.id === clickedSurface.appId);
    if (!targetApp) return;
    event.preventDefault();
    event.stopPropagation();
    setGoatAppMenuState({
      source: "context",
      surfaceId: clickedSurface.id,
      appId: targetApp.manifest.id,
      anchor: { x: event.clientX, y: event.clientY },
    });
  };
  const handleRestoreArchivedSideChat = (threadId: string, label: string) => {
    setSideChatMenuOpen(false);
    setArchivedListExpanded(false);
    if (props.onRestoreSideChat) {
      props.onRestoreSideChat(threadId, label);
      return;
    }
    if (client && parentCardId !== null) {
      void restoreSideChat(client, parentCardId, threadId, label);
    }
  };
  const layoutControls = open ? (
    <div className="mr-px flex items-center gap-0.5">
      {maximized ? <JoinAsidePlace /> : null}
      {props.boardChip && !state.surfaces.some((surface) => surface.kind === "board") ? props.boardChip : null}
      {activeGoatApp && activeSurface?.kind === "goat-app" ? (
        <GoatAppUtilityMenu
          app={activeGoatApp}
          place={rightPanelPlace}
          slot="right_dock"
          open={goatAppMenuState?.source === "button" && goatAppMenuState.appId === activeGoatApp.manifest.id}
          onOpenChange={(nextOpen) =>
            setGoatAppMenuState(
              nextOpen
                ? { source: "button", surfaceId: activeSurface.id, appId: activeGoatApp.manifest.id, anchor: null }
                : null,
            )
          }
          onOpenPermissions={() =>
            goatAppsStore.togglePermissionsOpen(appPageId(rightPanelPlace, activeGoatApp.manifest.id))
          }
          onOpenFullTab={() => {
            goatAppsStore.openTab(activeGoatApp.manifest.id);
            openGoatAppsHub(activeGoatApp.manifest.id);
          }}
        />
      ) : null}
      {props.fullPane ? null : <RightPanelMaximizeControl maximized={maximized} onToggle={panel.toggleMaximized} />}
      <PanelLayoutControls
        showThreadPanelControl={false}
        showTerminalControl={false}
        terminalAvailable={terminalDrawer.available}
        terminalOpen={terminalDrawer.open}
        terminalShortcutLabel={terminalDrawer.shortcutLabel}
        threadPanelOpen={false}
        threadPanelPresentation="popover"
        threadPanelShortcutLabel={null}
        rightPanelAvailable
        rightPanelOpen={open}
        rightPanelShortcutLabel={shortcutLabelForCommand(keybindings, "rightPanel.toggle")}
        onToggleTerminal={terminalDrawer.toggle}
        onToggleThreadPanel={() => {}}
        onToggleRightPanel={panel.toggle}
      />
    </div>
  ) : null;
  const activeSideChat = activeSurface ? sideChatThreadId(activeSurface) : null;
  const hasTopSideChatActions = Boolean(
    props.onNewSideChat || (props.onOpenSideChatThread && activeSideChat !== null),
  );
  const showSideChatOverflow =
    hasTopSideChatActions || archivedSideChats.length > 0;
  const sideChatOverflowMenu =
    showSideChatOverflow && activeSideChat !== null ? (
      <div className="pointer-events-none absolute top-1.5 right-2 z-10 flex items-center">
        <Popover
          open={sideChatMenuOpen}
          onOpenChange={(nextOpen) => {
            setSideChatMenuOpen(nextOpen);
            if (!nextOpen) setArchivedListExpanded(false);
          }}
        >
          <Tooltip>
            <TooltipTrigger
              render={
                <PopoverTrigger
                  render={
                    <Button
                      type="button"
                      size="icon-xs"
                      variant="ghost-muted"
                      aria-label={webT("sideChat.overflow.moreActions")}
                      aria-haspopup="menu"
                      aria-expanded={sideChatMenuOpen}
                      data-side-chat-overflow-trigger=""
                      className="pointer-events-auto [-webkit-app-region:no-drag]"
                    />
                  }
                />
              }
            >
              <EllipsisIcon aria-hidden="true" className="size-3.5" />
            </TooltipTrigger>
            <TooltipPopup side="bottom">
              {webT("sideChat.overflow.moreActions")}
            </TooltipPopup>
          </Tooltip>
          <PopoverPopup
            align="end"
            side="bottom"
            sideOffset={6}
            padding="compact"
            width="sm"
            data-side-chat-overflow-menu=""
          >
            <div role="menu" aria-label={webT("sideChat.overflow.moreActions")} className="flex flex-col gap-0.5">
              {props.onNewSideChat ? (
                <button
                  type="button"
                  role="menuitem"
                  data-side-chat-menu-new=""
                  onClick={() => {
                    setSideChatMenuOpen(false);
                    setArchivedListExpanded(false);
                    props.onNewSideChat?.();
                  }}
                  className="flex w-full cursor-pointer items-center gap-2 rounded-md px-2 py-1.5 text-left text-xs text-foreground transition-colors hover:bg-accent/60 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring"
                >
                  <MessagesSquareIcon aria-hidden="true" className="size-3.5 shrink-0 text-muted-foreground" />
                  <span className="min-w-0 flex-1 truncate">{webT("sideChat.overflow.newSideChat")}</span>
                </button>
              ) : null}
              {props.onOpenSideChatThread ? (
                <button
                  type="button"
                  role="menuitem"
                  data-side-chat-menu-open-full=""
                  onClick={() => {
                    setSideChatMenuOpen(false);
                    setArchivedListExpanded(false);
                    props.onOpenSideChatThread?.(activeSideChat);
                  }}
                  className="flex w-full cursor-pointer items-center gap-2 rounded-md px-2 py-1.5 text-left text-xs text-foreground transition-colors hover:bg-accent/60 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring"
                >
                  <ExternalLinkIcon aria-hidden="true" className="size-3.5 shrink-0 text-muted-foreground" />
                  <span className="min-w-0 flex-1 truncate">{webT("sideChat.overflow.openFullThread")}</span>
                </button>
              ) : null}
              {archivedSideChats.length > 0 ? (
                <>
                  {hasTopSideChatActions ? (
                    <div role="separator" className="my-1 h-px bg-border/60" />
                  ) : null}
                  <button
                    type="button"
                    role="menuitem"
                    aria-expanded={archivedListExpanded}
                    data-side-chat-archived-toggle=""
                    onClick={() => setArchivedListExpanded((prev) => !prev)}
                    className="flex w-full cursor-pointer items-center gap-2 rounded-md px-2 py-1.5 text-left text-xs font-medium text-foreground transition-colors hover:bg-accent/60 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring"
                  >
                    <ArchiveIcon aria-hidden="true" className="size-3.5 shrink-0 text-muted-foreground" />
                    <span className="min-w-0 flex-1 truncate tabular-nums">
                      {webT("sideChat.overflow.archivedCount", { count: archivedSideChats.length })}
                    </span>
                    {archivedListExpanded ? (
                      <ChevronDownIcon aria-hidden="true" className="size-3.5 shrink-0 text-muted-foreground" />
                    ) : (
                      <ChevronRightIcon aria-hidden="true" className="size-3.5 shrink-0 text-muted-foreground" />
                    )}
                  </button>
                  {archivedListExpanded ? (
                    <ul
                      data-side-chat-archive-drawer=""
                      className="m-0 mt-0.5 flex max-h-60 list-none flex-col gap-0.5 overflow-y-auto border-t border-border/60 p-0 pt-1"
                    >
                      {archivedSideChats.map((entry) => (
                        <li key={entry.threadId} className="list-none">
                          <button
                            type="button"
                            data-archived-side-chat={entry.threadId}
                            onClick={() => handleRestoreArchivedSideChat(entry.threadId, entry.label)}
                            className="group flex w-full cursor-pointer items-center gap-2 rounded-md px-2 py-1.5 text-left text-xs transition-colors hover:bg-accent/60 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring"
                          >
                            <span className="shrink-0 font-medium text-foreground">{entry.label}</span>
                            <span className="min-w-0 flex-1 truncate text-muted-foreground">
                              {entry.summary ?? webT("sideChat.overflow.noMessages")}
                            </span>
                            <span className="inline-flex shrink-0 items-center gap-1 text-2xs font-medium text-muted-foreground group-hover:text-foreground">
                              <UndoIcon aria-hidden="true" className="size-3" />
                              {webT("sideChat.overflow.restore")}
                            </span>
                          </button>
                        </li>
                      ))}
                    </ul>
                  ) : null}
                </>
              ) : null}
            </div>
          </PopoverPopup>
        </Popover>
      </div>
    ) : null;
  const sideChatTabs = state.surfaces.flatMap((surface) => {
    const threadId = sideChatThreadId(surface);
    return threadId === null ? [] : [{ surfaceId: surface.id, threadId }];
  });
  const unreadSurfaceIds = useSideChatUnread(sideChatTabs, open ? activeSideChat : null, props.sideChatParent?.cards ?? NO_CARDS);
  // The terminal tab runs the drawer's atom commands (write, resize) in the app registry.
  const content = activeSurface === null ? null : activeSurface.kind === "agents" ? (
    open ? props.agentsSurface?.(activeSurface.selectedAgentKey, activeSurface.selectionRevision, activeSurface.threadId, activeSurface.history) ?? null : null
  ) : activeSurface.kind === "side-chat" ? (
    props.sideChat && activeSideChat !== null
      ? (
        <div data-right-panel="side-chat" className="relative flex min-h-0 min-w-0 flex-1 flex-col">
          {sideChatOverflowMenu}
          {props.sideChat(activeSideChat)}
        </div>
      )
      : null
  ) : activeSurface.kind === "board" ? (
    props.boardSurface
      ? <div data-right-panel="board" className="flex min-h-0 min-w-0 flex-1 flex-col">{props.boardSurface(open)}</div>
      : <UnavailableSurface surface={activeSurface} />
  ) : isContentSurface(activeSurface) ? <ContentPanelSurface key={activeSurface.id} surface={activeSurface} panelId={scopedThreadKey(ref)} threadId={props.threadId} visible={open} closesPane={props.fullPane === true && state.surfaces.length === 1} />
  : activeSurface.kind === "file" && activeSurface.attachment ? <AttachmentPanelSurface key={activeSurface.id} attachment={activeSurface.attachment} threadId={activeSurface.threadId ?? ref.threadId} />
  : worktreeNotice !== null &&
    (activeSurface.kind === "files" ||
      activeSurface.kind === "file" ||
      activeSurface.kind === "terminal" ||
      activeSurface.kind === "diff" ||
      activeSurface.kind === "pull-requests" ||
      activeSurface.kind === "pull-request") ? (
    <div
      role="status"
      data-worktree-not-ready={activeSurface.kind}
      className="flex min-h-0 flex-1 flex-col items-center justify-center gap-2 px-6 text-center"
    >
      <p className="max-w-xs text-muted-foreground text-sm">{worktreeNotice}</p>
    </div>
  ) : activeSurface.kind === "terminal" && hasWorkspace && props.cwd !== null && props.threadId !== null && client !== null ? (
    <AppAtomRegistryProvider><PersistentThreadTerminalPanel
      key={activeSurface.id}
      threadRef={ref}
      threadId={ref.threadId}
      surface={activeSurface}
      cwd={props.cwd}
      visible={open}
      keybindings={keybindings}
      splitShortcutLabel={terminalShortcutLabels.split}
      splitVerticalShortcutLabel={terminalShortcutLabels.splitVertical}
      newShortcutLabel={terminalShortcutLabels.create}
      closeShortcutLabel={terminalShortcutLabels.close}
      onAddTerminalContext={handleAddTerminalContext}
    /></AppAtomRegistryProvider>
  ) : activeSurface.kind === "preview" ? (
    <LazyRouteBoundary key={browserRecoveryRoute(scopedThreadKey(ref), activeSurface.resourceId)} route={browserRecoveryRoute(scopedThreadKey(ref), activeSurface.resourceId)}><Suspense fallback={<RouteSuspenseFallback />}>
      <V1BrowserTab
        key={activeSurface.id}
        threadRef={ref}
        tabId={activeSurface.resourceId}
        visible={open}
        surfaces={state.surfaces}
        onAsk={props.onAsk}
      />
      <LazyRouteLoaded route={browserRecoveryRoute(scopedThreadKey(ref), activeSurface.resourceId)} />
    </Suspense></LazyRouteBoundary>
  ) : activeSurface.kind === "device" ? (
    <Suspense fallback={<RouteSuspenseFallback />}>
      <V1DeviceTab
        key={activeSurface.id}
        mode={sheet ? "sheet" : "inline"}
        threadRef={ref}
        surface={activeSurface}
        visible={open}
      />
    </Suspense>
  ) : (activeSurface.kind === "files" || activeSurface.kind === "file") && hasWorkspace ? (
    // P3-F / Wave 2C: the Files tab (or a file tab opened via MarkdownFileLink) shows the file viewer on the left
    // and the tree on the right edge.
    <V1FilesSurface
      key={`${scopedThreadKey(ref)}:${activeSurface.id}:${props.cwd ?? ""}`}
      cwd={props.cwd ?? ""}
      surfaceId={`${scopedThreadKey(ref)}:${activeSurface.id}`}
      threadRef={ref}
      visible={open}
      {...(activeSurface.kind === "file"
        ? {
            initialPath: activeSurface.relativePath,
            initialLine: activeSurface.revealLine,
            initialRevealId: activeSurface.revealRequestId,
          }
        : {})}
    />
  ) : activeSurface.kind === "diff" && props.threadId !== null ? (
    // P3-D: the Changes tab (seam goat2/changes/V1ChangesSurface.tsx).
    <div data-right-panel="diff" className="flex min-h-0 min-w-0 flex-1 flex-col">
      {/* A diff opened from a Side Chat reads that thread, whose runs and checkpoints the main thread does not have. */}
      <V1ChangesSurface key={activeSurface.threadId ?? props.threadId} threadId={activeSurface.threadId ?? props.threadId} cwd={sourceCwd(activeSurface.threadId)} panelCwd={props.cwd} visible={open} />
    </div>
  ) : showForge && activeSurface.kind === "pull-requests" ? (
    // P3-G / S12: the Pull Requests list tab (gated on host forge capability).
    <V1PullRequestsSurface
      key={`${scopedThreadKey(ref)}:${props.cwd ?? ""}`}
      threadId={props.threadId}
      cwd={props.cwd}
      visible={open}
      onSelectPullRequest={(summary) =>
        store().openPullRequest(ref, {
          projectId: "forge",
          host: summary.host,
          repository: summary.repository,
          number: summary.number,
          url: summary.url,
        })}
    />
  ) : showForge && activeSurface.kind === "pull-request" ? (
    // P3-G / S12: the Pull Request detail tab (Summary / Guide / Timeline / Code, gated on host forge capability).
    <V1PullRequestDetailSurface
      key={`${scopedThreadKey(ref)}:${activeSurface.id}:${props.cwd ?? ""}`}
      surfaceId={activeSurface.id}
      threadId={pullRequestSource?.threadId ?? props.threadId}
      cwd={pullRequestSource?.cwd ?? props.cwd}
      reference={{
        host: activeSurface.host ?? "github.com",
        repository: activeSurface.repository,
        number: activeSurface.number,
      }}
      detailTab={activeSurface.detailTab ?? "summary"}
      revealUrl={activeSurface.revealUrl}
      onRevealSettled={(url) => store().settlePullRequestReveal(ref, activeSurface.id, url)}
      visible={open}
      onChangeDetailTab={(tab) => {
        if (tab === "summary") store().setPullRequestDetailTab(ref, activeSurface.id, "summary");
        else if (tab === "guide") store().setPullRequestDetailTab(ref, activeSurface.id, "guide");
        else if (tab === "timeline") store().setPullRequestDetailTab(ref, activeSurface.id, "timeline");
        else if (tab === "code") store().setPullRequestDetailTab(ref, activeSurface.id, "code");
      }}
      onBackToList={() => store().open(ref, "pull-requests")}
      onOpenDiffTab={hasWorkspace ? () => store().open(ref, "diff") : undefined}
      onOpenThread={props.onOpenThread}
    />
  ) : (
    <UnavailableSurface surface={activeSurface} />
  );
  // Whatever a tab draws (a side chat, an agent's transcript, a document) opens its links in this panel.
  const page = content === null ? null : <PanelThreadContext value={ref.threadId}>{content}</PanelThreadContext>;
  // P3-T: side chat tabs among the closed ones are archived (onCloseSideChats removes each tab once its side chat is);
  // the others close through terminalSurfaceCloses (terminal tabs close their host terminals; other kinds use v1's own
  // store closes). Without a side chat among them, closeOthers is the whole close (a single terminal tab asks first).
  const closeSurfaces = (closed: readonly RightPanelSurface[], closeOthers: () => void) => {
    if (!props.onCloseSideChats || !closed.some((surface) => sideChatThreadId(surface) !== null)) {
      closeOthers();
      return;
    }
    closes.closeSideChatsAfter(closed, props.onCloseSideChats);
  };
  const indexOf = (surface: RightPanelSurface) => state.surfaces.findIndex((entry) => entry.id === surface.id);
  const addTerminal = () => {
    if (!terminals || !props.cwd) return;
    void terminals.launch(props.cwd, "panel", ({ terminalId }) => {
      store().openTerminal(ref, terminalId);
      focusTerminal(ref, terminalId);
    });
  };
  const addBrowserInProfile = (profileId: string) => {
    const nextTabId = randomUUID();
    openGoat2BrowserTab(ref, nextTabId, null, undefined, profileId);
    store().openBrowser(ref, nextTabId);
  };
  const duplicateBrowser = (surface: RightPanelSurface) => {
    if (surface.kind !== "preview" || !surface.resourceId) return;
    const session = previewSessions[surface.resourceId];
    const sourceTab = browser.tabs[surface.resourceId];
    const url =
      session && session.navStatus._tag !== "Idle"
        ? session.navStatus.url
        : (sourceTab?.url ?? null);
    const nextTabId = randomUUID();
    openGoat2BrowserTab(ref, nextTabId, url, undefined, sourceTab?.profileId);
    const sourceViewport = browser.viewportByTabId[surface.resourceId];
    if (sourceViewport) {
      setGoat2BrowserTabViewport(ref, nextTabId, sourceViewport);
    }
    store().openBrowser(ref, nextTabId);
  };
  const copyFilePath = (relativePath: string) => {
    if (typeof window === "undefined" || !navigator.clipboard?.writeText) {
      toastManager.add(
        stackedThreadToast({
          type: "error",
          title: webT("rightPanel.pathCopyFailed"),
          description: webT("browser.clipboardUnavailable"),
        }),
      );
      return;
    }
    const clipboardPath = formatFilePathForClipboard(
      relativePath,
      props.cwd ? resolvePathLinkTarget(relativePath, props.cwd) : relativePath,
    );
    void navigator.clipboard.writeText(clipboardPath).then(
      () => {
        toastManager.add({
          type: "success",
          title: webT("rightPanel.pathCopied"),
          description: clipboardPath,
        });
      },
      (error) => {
        toastManager.add(
          stackedThreadToast({
            type: "error",
            title: webT("rightPanel.pathCopyFailed"),
            description: error instanceof Error ? error.message : webT("settings.archived.errorGeneric"),
          }),
        );
      },
    );
  };
  // A person's close of a Browser tab whose page lives in a host's browser closes that tab there too.
  const closes = terminalSurfaceCloses(ref, terminals, (closed) => void closeHostBrowserTabs(client, ref, closed));
  // The registered closer calls the latest committed closes.
  const closesRef = useLatestRef(closes);
  useEffect(
    () => registerThreadSurfaceCloser(ref, (surface) => closesRef.current.closeSurface(surface)),
    [ref],
  );
  const tabs = (mode: "inline" | "sheet") => (
    <div style={{ display: "contents" }} onContextMenuCapture={handleAppTabContextMenuCapture}>
      <RightPanelTabs
      leadingControl={props.back && (
        <Tooltip>
          <TooltipTrigger render={
            <Button size="xs" variant="ghost" aria-label={props.back.label} onClick={props.back.onClick}>
              <ChevronLeftIcon className="size-3.5" aria-hidden />
              <span className="hidden @lg/panel-tabs:inline">{webT("split.back")}</span>
            </Button>
          } />
          <TooltipPopup side="bottom">{props.back.label}</TooltipPopup>
        </Tooltip>
      )}
      mode={mode}
      open={open}
      ownsDesktopTitleBar={props.ownsDesktopTitleBar}
      maximized={mode === "inline" ? maximized : false}
      inlineSize={inlineSize}
      layoutControls={layoutControls}
      keybindings={keybindings}
      getShortcutContext={getShortcutContext}
      surfaces={state.surfaces}
      environmentId={ref.environmentId}
      activeSurfaceId={activeSurface?.id ?? null}
      pendingSurfaceIds={pendingSurfaceIds}
      unreadSurfaceIds={unreadSurfaceIds}
      previewSessions={previewSessions}
      desktopByTabId={browser.desktopByTabId}
      previewRuntimeTabId={previewRuntimeTabId}
      terminalLabelsById={terminalLabels}
      agentsCount={props.agentsCount ?? 0}
      onActivate={(surface) => {
        store().activateSurface(ref, surface.id);
        if (surface.kind === "terminal") {
          focusTerminal(ref, surface.activeTerminalId);
        }
      }}
      onPrewarmSurface={prewarmRightPanelSurface}
      onRenameDevice={(surfaceId, title) => store().renameDevice(ref, surfaceId, title)}
      onCloseSurface={(surface) => closeSurfaces([surface], () => closes.closeSurface(surface))}
      onCloseOtherSurfaces={(surface) =>
        closeSurfaces(state.surfaces.filter((entry) => entry.id !== surface.id), () => closes.closeOtherSurfaces(surface))}
      onCloseSurfacesToRight={(surface) =>
        closeSurfaces(state.surfaces.slice(indexOf(surface) + 1), () => closes.closeSurfacesToRight(surface))}
      onCloseAllSurfaces={() => closeSurfaces(state.surfaces, () => closes.closeAllSurfaces())}
      onMoveSurface={(surfaceId, toIndex) => store().moveSurface(ref, surfaceId, toIndex)}
      onCopyFilePath={copyFilePath}
      onDuplicateBrowser={duplicateBrowser}
      onAddBrowser={() => store().openBrowser(ref, null)}
      onAddBrowserInProfile={addBrowserInProfile}
      onAddTerminal={addTerminal}
      onAddDiff={() => store().open(ref, "diff")}
      onAddFiles={() => store().open(ref, "files")}
      onAddPullRequest={() => {
        if (!linkedPr) return;
        store().openPullRequest(ref, {
          projectId: "forge",
          host: linkedPr.host,
          repository: linkedPr.repository,
          number: linkedPr.number,
          url: linkedPr.url,
        });
      }}
      onAddPullRequests={() => store().open(ref, "pull-requests")}
      onAddDevice={() => store().open(ref, "device")}
      onAddBoard={() => store().open(ref, "board")}
      boardAvailable={props.boardSurface !== undefined}
      boardBadge={props.boardBadge}
      onAddSideChat={props.onNewSideChat}
      addSideChatShortcut={props.newSideChatShortcut}
      onOpenSideChatThread={props.onOpenSideChatThread}
      sideChatParentTitle={sideChatParentLabel(props.sideChatParent, localNodeId, webT)}
      sideChatSummariesByThreadId={sideChatSummariesByThreadId}
      browserAvailable
      terminalAvailable={hasWorkspace && terminals !== null}
      diffAvailable={hasWorkspace}
      filesAvailable={hasWorkspace}
      pullRequestAvailable={showForge && hasWorkspace && linkedPr !== null}
      pullRequestsAvailable={showForge && hasWorkspace}
      deviceAvailable={props.threadId !== null}
      offeredSurfaces={withBoardSurface(offeredRightPanelSurfaces({
        forgeEnabled: showForge,
        hasLinkedPr: linkedPr !== null,
      }), props.boardSurface !== undefined)}
      bottomOverlay={
        <SpacesChip
          currentThreadId={props.threadId}
          activeSurfaceKind={activeSurface?.kind ?? null}
          mode={mode}
          cards={props.sideChatParent?.cards}
          onOpenThread={props.onOpenThreadKey ?? props.onOpenThread}
        />
      }
    >
      {page}
      {contextGoatApp && goatAppMenuState?.source === "context" ? (
        <GoatAppUtilityMenu
          app={contextGoatApp}
          place={rightPanelPlace}
          slot="right_dock"
          showTrigger={false}
          open
          contextAnchor={goatAppMenuState.anchor}
          onOpenChange={(nextOpen) => {
            if (!nextOpen) setGoatAppMenuState(null);
          }}
          onOpenPermissions={() => {
            store().activateSurface(ref, goatAppMenuState.surfaceId);
            goatAppsStore.togglePermissionsOpen(appPageId(rightPanelPlace, contextGoatApp.manifest.id));
          }}
          onOpenFullTab={() => {
            goatAppsStore.openTab(contextGoatApp.manifest.id);
            openGoatAppsHub(contextGoatApp.manifest.id);
          }}
        />
      ) : null}
    </RightPanelTabs>
    </div>
  );
  // v1 ChatRightPanel.tsx:19-50: inline beside the chat column, or a sheet below 980px.
  // One artifact on the Artifacts page shows without the tab chrome, still as the workspace's panel area so opening it
  // moves focus into the artifact (workspaceFocus.ts) as it does with tabs.
  if (props.fullPane && open && state.surfaces.length === 1 && activeSurface?.kind === "artifact") {
    return (
      <div
        {...workspaceAreaProps("panel", 4, webT("rightPanel.workspacePanel"))}
        data-workspace-focus-key={`panel:${ref.environmentId}:${activeSurface.id}`}
        className="flex min-h-0 min-w-0 flex-1 flex-col outline-none"
      >
        {page}
      </div>
    );
  }
  if (!sheet) return tabs("inline");
  // The sheet portals to a body-level root as v1's does to <body>, so a Browser tab's webview shows above it (gap G32,
  // seam/base-ui/portalRoot.ts); dialogs opened from the panel still use the v1 portal root.
  return (
    <V1DialogPortalContainer value={v1SheetPortalRoot()}>
      <RightPanelSheet animationDurationMs={animationsActive ? durationMs : 0} open={open} onClose={panel.close}>
        <V1DialogPortalContainer value={null}>{tabs("sheet")}</V1DialogPortalContainer>
      </RightPanelSheet>
    </V1DialogPortalContainer>
  );
}
