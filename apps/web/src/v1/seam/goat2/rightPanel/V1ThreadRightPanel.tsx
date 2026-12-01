// GOAT 2 mount of v1's right panel tab frame (P3-W, docs/lanes/PART3.md; PRD part3/sidebar.md section 8).
// The tab row, tabs, widths, "+" menu, "Open a surface" launcher, sheet and resize shell are the lifted v1 files
// (RightPanelTabs.tsx, RightPanelTab.tsx, usePanelTabLayout.ts, RightPanelSheet.tsx, PreviewPanelShell.tsx) and the
// tab list is v1's rightPanelStore (per-thread, persisted on this device). This file is GOAT 2 code doing what v1
// ChatView.tsx:4116-4168 and chat/useRightPanelActions.ts do: wire the store's actions into the frame.
// Changes from v1, each written down in docs/PROVENANCE.md:
// - The top row holds only tabs, "+", full view and collapse (PRD part3/sidebar.md "맨 위 줄"): the inline panel passes
//   v1's PanelLayoutControls with only the right panel toggle and the maximize control as layoutControls, where v1 ChatView
//   overlays the window controls (ChatRightPanel.tsx drops layoutControls inline; WorkspaceTitlebarControls).
// - A surface whose page has not landed yet shows a Planned shell naming what it will do (structure/60_planned.md);
//   each lane (P3-T terminal, P3-F files, P3-D diff, P3-G pull requests) replaces its shell. The side chat
//   tabs draw P3-T's V1SideChatSurface, passed in by the thread view (sideChat).
// - Browser tabs (P3-B slice 1) draw seam goat2/browser/V1BrowserTab.tsx (v1 PreviewView's role); their titles and
//   favicons come from GOAT 2's local Browser tab registry (seam previewStateStore.ts) as v1's previewSessions /
//   desktopByTabId, and the tab's mute item reaches the desktop through v1's previewRuntimeTabId with no server epoch.
//   The thread view passes onAsk (Ask hands the page to its composer); without it Ask is hidden.
// - Availability follows v1's rules in GOAT 2 terms: a workspace folder stands in for v1's active project, the
//   browser/device need nothing more. The two pull request surfaces are not offered until GOAT 2 threads carry pull
//   requests (P3-G adds them back): v1's disabled reasons ("This thread's branch has no pull request yet") would state
//   something GOAT 2 does not know (review finding on 34b31a17), so they use v1's offeredSurfaces filter instead.
// - P3-T side chat tabs (PRD part3/side-chat.md): a "side-chat:<threadId>" surface draws sideChat(threadId), and
//   closing one (its x, the tab menu's close others / to the right / all) goes through onCloseSideChats, which archives
//   the side chat (asking first when it has a conversation) before its tab goes; other tabs close as in v1.
//   P3-W's tab row (seam components/RightPanelTabs.tsx) shows a side chat tab as its "Side N" title with the tooltip
//   "Side N · <parent title> · <parent status>", its tab menu's "Open as a full thread" calls onOpenSideChatThread, and the "+" menu's
//   "New side chat" calls onNewSideChat (P3-T's newSideChat). A Side tab not on screen gets the blue unread dot when its
//   side chat's answer changes (sideChatUnread.ts, PRD part3/side-chat.md section 3).
// - P3-T: a terminal tab draws the thread's terminals (PersistentThreadTerminalPanel, v1 ChatRightPanel terminal
//   surface); "+" -> Terminal opens a host terminal into a new tab (v1 usePanelTerminalActions addTerminalSurface).
//   Closing terminal tabs closes their host terminals, a single terminal tab after v1's confirmation
//   (terminal/terminalSurfaceClose.ts, v1 useRightPanelSurfaceClose.ts).
import { scopedThreadKey, scopeThreadRef } from "@goat/client-runtime/environment";
import { formatFilePathForClipboard } from "@goat/client-runtime/media-actions";
import { ThreadId, type ScopedThreadRef } from "@goat/contracts";
import { resolvePathLinkTarget } from "@goat/shared/fileLinks";
import { useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import type { PreviewSessionSnapshot } from "@goat/contracts";
import type { PullRequestSummary } from "@goat2/contracts-rs";
import { useOptionalHostClient } from "../../../../host/HostProvider.tsx";
import { RightPanelTabs } from "../../../components/RightPanelTabs";
import { RightPanelSheet } from "../../../components/RightPanelSheet";
import { stackedThreadToast, toastManager } from "../../../components/ui/toast";
import { V1DialogPortalContainer, v1SheetPortalRoot } from "../../base-ui/portalRoot";
import {
  SURFACE_DISABLED_REASONS,
  type RightPanelLauncherSurface,
} from "../../../components/rightPanelSurfaceAvailability";
import { PanelLayoutControls } from "../../../components/chat/PanelLayoutControls";
import { usePreviewPanelInlineSize } from "../../../hooks/usePreviewPanelInlineSize";
import { useMediaQuery } from "../../../hooks/useMediaQuery";
import { useStableCallback } from "../../../hooks/useStableCallback";
import { usePanelAnimationSettings, usePanelPresence } from "../../../panelAnimations";
import { RIGHT_PANEL_INLINE_LAYOUT_MEDIA_QUERY } from "../../../rightPanelLayout";
import {
  selectThreadRightPanelState,
  useRightPanelStore,
  type RightPanelSurface,
} from "../../../rightPanelStore";
import type { ShortcutMatchContext } from "../../../keybindings";
import { shortcutLabelForCommand } from "../../../keybindings";
import { focusActivePanelTerminal, focusTerminal, getTerminalFocusOwner } from "../../../lib/terminalFocus";
import { randomUUID } from "../../../lib/utils";
import { isElectron } from "../../../env";
import { Planned } from "../../../../planned/Planned.tsx";
import { PLANNED, type PlannedId } from "../../../../planned/registry.ts";
import { GOAT2_ENVIRONMENT_ID } from "../environment";
import { cardShell } from "../sidebar/cardShell";
import { sideChatParentStatus } from "../../../components/sideChat/sideChat.logic";
import type { ThreadCard } from "@goat2/contracts-rs";
import { useSideChatUnread } from "./sideChatUnread";
import { retainViewedRightPanelThread } from "./viewedRightPanelThreads";
import {
  goat2PreviewSnapshot,
  openGoat2BrowserTab,
  resolveGoat2RuntimeTabId,
  setGoat2BrowserTabViewport,
  useGoat2ThreadBrowser,
} from "../../previewStateStore";
import { V1BrowserTab, type Goat2BrowserAskPage } from "../browser/V1BrowserTab";
import { goat2RuntimeTabId } from "../browser/Goat2BrowserHost";
import { PersistentThreadTerminalPanel } from "../../components/PersistentThreadTerminals";
import { terminalLabelsOf, useThreadTerminals } from "../../state/threadTerminals";
import { AppAtomRegistryProvider } from "../../../rpc/atomRegistry";
import { useThreadTerminalDrawer } from "../V1ThreadTerminal";
import { useResolvedKeybindings } from "../keybindingsStore";
import { useTerminalContextInserter } from "../terminal/terminalContextInsert";
import { terminalSurfaceCloses } from "../terminal/terminalSurfaceClose";
import { V1FilesSurface } from "../files/V1FilesSurface";
import { V1ChangesSurface } from "../changes/V1ChangesSurface";
import { useForgePort } from "../forge/forgePort";
import { V1PullRequestsSurface } from "../forge/V1PullRequestsSurface";
import { V1PullRequestDetailSurface } from "../forge/V1PullRequestDetailSurface";

/** The thread whose panel this is; the new-thread page keeps its own panel (v1 keeps one for its draft thread too). */
export function rightPanelThreadRef(threadId: string | null): ScopedThreadRef {
  return scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make(threadId ?? "goat2-new-thread"));
}

const NO_PENDING: ReadonlySet<string> = new Set();
/** Live v1 launcher surfaces (excludes the unimplemented device stub; pull requests appear when host forge capability is active). */
export const OFFERED_SURFACES: ReadonlySet<RightPanelLauncherSurface> = new Set(["browser", "terminal", "files", "diff"]);
export const OFFERED_SURFACES_WITH_FORGE: ReadonlySet<RightPanelLauncherSurface> = new Set([
  "browser",
  "terminal",
  "files",
  "diff",
  "pullRequests",
]);
export const OFFERED_SURFACES_WITH_LINKED_PR: ReadonlySet<RightPanelLauncherSurface> = new Set([
  "browser",
  "terminal",
  "files",
  "diff",
  "pullRequest",
  "pullRequests",
]);

export function offeredRightPanelSurfaces(options: {
  readonly forgeEnabled: boolean;
  readonly hasLinkedPr: boolean;
}): ReadonlySet<RightPanelLauncherSurface> {
  if (!options.forgeEnabled) return OFFERED_SURFACES;
  return options.hasLinkedPr ? OFFERED_SURFACES_WITH_LINKED_PR : OFFERED_SURFACES_WITH_FORGE;
}

type PlannedKind = Exclude<RightPanelSurface["kind"], "side-chat" | "preview" | "terminal" | "agents" | "files" | "file" | "diff">;
const PLANNED_BY_KIND: Record<PlannedKind, PlannedId> = {
  "pull-request": "panel-pull-requests",
  "pull-requests": "panel-pull-requests",
  device: "panel-device",
};

function PlannedSurface({ surface }: { surface: Extract<RightPanelSurface, { kind: PlannedKind | "terminal" | "files" | "file" | "diff" }> }) {
  // P3-T / P3-F / P3-D: terminal, files, and diff tabs are live; one kept from a thread that lacks a workspace folder or
  // thread id shows v1's disabled reason instead of a stale Planned shell.
  if (surface.kind === "terminal") {
    return <p data-unavailable-surface="terminal" className="m-auto max-w-xs px-6 text-center text-muted-foreground text-sm">{SURFACE_DISABLED_REASONS.terminal}</p>;
  }
  if (surface.kind === "files" || surface.kind === "file") {
    return <p data-unavailable-surface="files" className="m-auto max-w-xs px-6 text-center text-muted-foreground text-sm">{SURFACE_DISABLED_REASONS.files}</p>;
  }
  if (surface.kind === "diff") {
    return <p data-unavailable-surface="diff" className="m-auto max-w-xs px-6 text-center text-muted-foreground text-sm">{SURFACE_DISABLED_REASONS.diff}</p>;
  }
  const id = PLANNED_BY_KIND[surface.kind];
  return (
    <div data-planned-surface={surface.kind} className="flex min-h-0 flex-1 flex-col items-center justify-center gap-2 px-6 text-center">
      <Planned id={id} />
      <p className="max-w-xs text-muted-foreground text-sm">{PLANNED[id].what}</p>
    </div>
  );
}

export interface V1ThreadRightPanelProps {
  readonly threadId: string | null;
  /** The thread's workspace folder; v1 offers terminal and files only with an active project. */
  readonly cwd: string | null;
  /** The row the panel shares with the chat column (v1 workspaceLayoutElement): caps the panel's width. */
  readonly container: HTMLElement | null;
  /** The page of a side chat tab, by side thread id (P3-T's V1SideChatSurface); null when the thread offers no side chat (v1 draws nothing). */
  readonly sideChat?: ((threadId: string) => ReactNode) | null;
  /** P3-T: closes side chat tabs (archives their side chats); without it they close as any tab. */
  readonly onCloseSideChats?: (threadIds: readonly string[]) => void;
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
  readonly agentsCount?: number | undefined;
  readonly agentsSurface?: ((selectedAgentKey: string | undefined, selectionRevision: number | undefined) => ReactNode) | undefined;
}

// The side chat tooltip's parent part (v1 sideChatParentStatus over the parent's shell, the same call V1SideChatSurface
// makes for its empty-state status, so both always agree).
const IDLE_PARENT = { runtime: null, latestRun: null, hasPendingApprovals: false, hasPendingUserInput: false, goal: null } as const;
function sideChatParentLabel(parent: V1ThreadRightPanelProps["sideChatParent"]): string | null {
  if (!parent) return null;
  const status = sideChatParentStatus(cardShell(parent.card, parent.cards) ?? IDLE_PARENT);
  return parent.card.title + " · " + status.label;
}

const sideChatThreadId = (surface: RightPanelSurface): string | null =>
  surface.kind === "side-chat" && "threadId" in surface ? surface.threadId : null;

const NO_CARDS: Readonly<Record<string, ThreadCard>> = {};

export function useThreadRightPanel(threadId: string | null) {
  const ref = useMemo(() => rightPanelThreadRef(threadId), [threadId]);
  // Booleans only: the thread view (ThreadMode) uses this hook, and a tab opening or closing must not re-render it.
  const open = useRightPanelStore((s) => selectThreadRightPanelState(s.byThreadKey, ref).isOpen);
  const savedMaximized = useRightPanelStore((s) => selectThreadRightPanelState(s.byThreadKey, ref).maximized === true);
  const sheet = useMediaQuery(RIGHT_PANEL_INLINE_LAYOUT_MEDIA_QUERY) && !savedMaximized;
  const maximized = open && savedMaximized;
  // v1 useRightPanelActions.ts:170-184, 222-231, 248-252.
  const close = useStableCallback(() => {
    const store = useRightPanelStore.getState();
    store.setMaximized(ref, false);
    store.close(ref);
  });
  const toggle = useStableCallback(() => {
    if (open) close();
    else {
      useRightPanelStore.getState().toggleVisibility(ref);
      focusActivePanelTerminal(ref);
    }
  });
  const toggleMaximized = useStableCallback(() => {
    if (!open) return;
    useRightPanelStore.getState().setMaximized(ref, !maximized);
  });
  const openAgents = useStableCallback((selectedAgentKey?: string) => {
    if (threadId !== null) useRightPanelStore.getState().openAgents(ref, selectedAgentKey);
  });
  return { ref, open, maximized, sheet, close, toggle, toggleMaximized, openAgents };
}

/** Imperative right-panel toggles for app-level daily keyboard shortcuts (Cmd+Alt+B / Cmd+\, Cmd+D, Cmd+W). */
export function toggleThreadRightPanel(threadId: string | null): void {
  const ref = rightPanelThreadRef(threadId);
  const store = useRightPanelStore.getState();
  const state = selectThreadRightPanelState(store.byThreadKey, ref);
  if (state.isOpen) {
    store.setMaximized(ref, false);
    store.close(ref);
  } else {
    store.toggleVisibility(ref);
    focusActivePanelTerminal(ref);
  }
}

export function toggleThreadDiffPanel(threadId: string | null): void {
  useRightPanelStore.getState().toggle(rightPanelThreadRef(threadId), "diff");
}

/** Opens the thread's Pull Requests list tab in the right panel (S12 / P3-G). */
export function openThreadPullRequestsList(threadId: string | null): void {
  useRightPanelStore.getState().open(rightPanelThreadRef(threadId), "pull-requests");
}

/** Opens a specific Pull Request detail tab in the right panel (S12 / P3-G). */
export function openThreadPullRequest(threadId: string | null, summary: PullRequestSummary): void {
  useRightPanelStore.getState().openPullRequest(rightPanelThreadRef(threadId), {
    projectId: "forge",
    host: summary.host,
    repository: summary.repository,
    number: summary.number,
    url: summary.url,
  });
}

type ThreadSurfaceCloser = (surface: RightPanelSurface) => void;
const threadSurfaceClosers = new Map<string, ThreadSurfaceCloser>();

/** Registers the mounted right panel's surface closer (terminalSurfaceCloses) for imperative Cmd+W closes. */
export function registerThreadSurfaceCloser(ref: ScopedThreadRef, closer: ThreadSurfaceCloser): () => void {
  const key = scopedThreadKey(ref);
  threadSurfaceClosers.set(key, closer);
  return () => {
    if (threadSurfaceClosers.get(key) === closer) threadSurfaceClosers.delete(key);
  };
}

/** Closes the active non-side-chat tab in the thread's right panel (or closes an empty open panel). Side-chat tabs
 * return false so ThreadMode's sideChat close flow (with close confirmation + archive) handles them. Terminal tabs
 * route through the registered terminalSurfaceCloses handler so close confirmation and host PTY termination run. */
export function closeThreadRightPanelTab(threadId: string | null): boolean {
  const ref = rightPanelThreadRef(threadId);
  const store = useRightPanelStore.getState();
  const state = selectThreadRightPanelState(store.byThreadKey, ref);
  if (!state.isOpen) return false;
  const active = state.surfaces.find((surface) => surface.id === state.activeSurfaceId) ?? null;
  if (active?.kind === "side-chat") return false;
  if (active) {
    const registered = threadSurfaceClosers.get(scopedThreadKey(ref));
    if (registered) {
      registered(active);
      return true;
    }
    // Never drop a terminal tab directly without its terminalSurfaceCloses handler (which confirms and sends
    // terminal_close to the host); still return true so Cmd+W prevents closing the app window.
    if (active.kind === "terminal") return true;
    store.closeSurface(ref, active.id);
    return true;
  }
  store.setMaximized(ref, false);
  store.close(ref);
  return true;
}

export function V1ThreadRightPanel(props: V1ThreadRightPanelProps) {
  const panel = useThreadRightPanel(props.threadId);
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
  const { ref, open, maximized, sheet } = panel;
  const state = useRightPanelStore((s) => selectThreadRightPanelState(s.byThreadKey, ref));
  const inlineSize = usePreviewPanelInlineSize({
    container: props.container,
    // One width for every thread (PRD part3/side-chat.md section 3: "스레드 상관없이 마지막 폭 기억"): v1's default key
    // goat:preview-panel-width, where v1 ChatView.tsx:4119 keeps one per thread.
  });
  const store = useRightPanelStore.getState;
  const hasWorkspace = props.cwd !== null && props.cwd !== "";
  const client = useOptionalHostClient();
  const { port: forgePort, enabled: forgeEnabled, version: forgeVersion } = useForgePort(client);
  const linkedPrScope = `${props.threadId ?? ""}\u0000${props.cwd ?? ""}`;
  const [linkedPrEntry, setLinkedPrEntry] = useState<{
    readonly scope: string;
    readonly pr: PullRequestSummary | null;
  }>({ scope: linkedPrScope, pr: null });
  const linkedPr = linkedPrEntry.scope === linkedPrScope ? linkedPrEntry.pr : null;
  // ratchet-allow react-effect-hooks -- resolves thread-linked PR for launcher availability only while right panel is open and forge capability is active
  useEffect(() => {
    if (!forgeEnabled || !open || props.threadId === null) {
      setLinkedPrEntry({ scope: linkedPrScope, pr: null });
      return;
    }
    setLinkedPrEntry((prev) =>
      prev.scope === linkedPrScope ? prev : { scope: linkedPrScope, pr: null },
    );
    let cancelled = false;
    void forgePort
      .getThreadPullRequest({ threadId: props.threadId })
      .then((res) => {
        if (!cancelled) setLinkedPrEntry({ scope: linkedPrScope, pr: res.pullRequest });
      })
      .catch(() => {
        if (!cancelled) setLinkedPrEntry({ scope: linkedPrScope, pr: null });
      });
    return () => {
      cancelled = true;
    };
  }, [forgeEnabled, open, props.threadId, props.cwd, linkedPrScope, forgeVersion, forgePort]);
  // The thread's terminal registry, for "+" -> Terminal: a new tab gets a host terminal, never a made-up id.
  // Its summaries also name the terminal tabs, as the drawer names its rows (v1 ChatView.tsx:902-910, 4138).
  const { registry: terminals, state: terminalState } = useThreadTerminals(client, hasWorkspace ? props.threadId : null);
  const terminalLabels = useMemo(() => terminalLabelsOf(terminalState.summaries), [terminalState.summaries]);
  const terminalDrawer = useThreadTerminalDrawer(props.threadId, props.cwd);
  const keybindings = useResolvedKeybindings();
  const terminalShortcutLabels = useMemo(() => ({
    split: shortcutLabelForCommand(keybindings, "terminal.split") ?? undefined,
    splitVertical: shortcutLabelForCommand(keybindings, "terminal.splitVertical") ?? undefined,
    create: shortcutLabelForCommand(keybindings, "terminal.new") ?? undefined,
    close: shortcutLabelForCommand(keybindings, "terminal.close") ?? undefined,
  }), [keybindings]);
  const handleAddTerminalContext = useTerminalContextInserter(props.threadId);
  const activeSurface = state.surfaces.find((surface) => surface.id === state.activeSurfaceId) ?? null;
  // v1 ChatView feeds the tab frame its preview sessions and desktop overlays; GOAT 2's come from the local registry.
  const browser = useGoat2ThreadBrowser(ref);
  const previewSessions = useMemo(() => {
    const sessions: Record<string, PreviewSessionSnapshot> = {};
    for (const tab of Object.values(browser.tabs)) {
      sessions[tab.tabId] = goat2PreviewSnapshot(
        ref.threadId,
        tab,
        browser.desktopByTabId[tab.tabId] ?? null,
        browser.viewportByTabId[tab.tabId],
      );
    }
    return sessions;
  }, [browser, ref.threadId]);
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
  const layoutControls = open ? (
    <div className="mr-px flex items-center">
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
        rightPanelMaximized={maximized}
        onToggleMaximized={panel.toggleMaximized}
        onToggleTerminal={terminalDrawer.toggle}
        onToggleThreadPanel={() => {}}
        onToggleRightPanel={panel.toggle}
      />
    </div>
  ) : null;
  const activeSideChat = activeSurface ? sideChatThreadId(activeSurface) : null;
  const sideChatTabs = useMemo(
    () => state.surfaces.flatMap((surface) => {
      const threadId = sideChatThreadId(surface);
      return threadId === null ? [] : [{ surfaceId: surface.id, threadId }];
    }),
    [state.surfaces],
  );
  const unreadSurfaceIds = useSideChatUnread(sideChatTabs, open ? activeSideChat : null, props.sideChatParent?.cards ?? NO_CARDS);
  // v1's singleton side-chat surface never shows here: useSideChats reconciles it away (P3-T).
  // The terminal tab runs the drawer's atom commands (write, resize) in the app registry, as V1ThreadTerminal does.
  const content = activeSurface === null ? null : activeSurface.kind === "agents" ? (
    open ? props.agentsSurface?.(activeSurface.selectedAgentKey, activeSurface.selectionRevision) ?? null : null
  ) : activeSurface.kind === "side-chat" ? (
    props.sideChat && activeSideChat !== null
      ? <div data-right-panel="side-chat" className="flex min-h-0 flex-1 flex-col">{props.sideChat(activeSideChat)}</div>
      : null
  ) : activeSurface.kind === "terminal" && hasWorkspace && props.threadId !== null && client !== null ? (
    <AppAtomRegistryProvider><PersistentThreadTerminalPanel
      key={activeSurface.id}
      threadRef={ref}
      threadId={ref.threadId}
      surface={activeSurface}
      cwd={props.cwd!}
      visible={open}
      keybindings={keybindings}
      splitShortcutLabel={terminalShortcutLabels.split}
      splitVerticalShortcutLabel={terminalShortcutLabels.splitVertical}
      newShortcutLabel={terminalShortcutLabels.create}
      closeShortcutLabel={terminalShortcutLabels.close}
      onAddTerminalContext={handleAddTerminalContext}
    /></AppAtomRegistryProvider>
  ) : activeSurface.kind === "preview" ? (
    <V1BrowserTab
      key={activeSurface.id}
      threadRef={ref}
      tabId={activeSurface.resourceId}
      visible={open}
      surfaces={state.surfaces}
      onAsk={props.onAsk}
    />
  ) : (activeSurface.kind === "files" || activeSurface.kind === "file") && hasWorkspace ? (
    // P3-F / Wave 2C: the Files tab (or a file tab opened via MarkdownFileLink) shows the file viewer on the left
    // and the tree on the right edge.
    <V1FilesSurface
      key={`${scopedThreadKey(ref)}:${activeSurface.id}:${props.cwd ?? ""}`}
      cwd={props.cwd ?? ""}
      surfaceId={`${scopedThreadKey(ref)}:${activeSurface.id}`}
      threadRef={ref}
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
    <div data-right-panel="diff" className="flex min-h-0 flex-1 flex-col">
      <V1ChangesSurface threadId={props.threadId} cwd={props.cwd} visible={open} />
    </div>
  ) : forgeEnabled && activeSurface.kind === "pull-requests" ? (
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
  ) : forgeEnabled && activeSurface.kind === "pull-request" ? (
    // P3-G / S12: the Pull Request detail tab (Summary / Guide / Timeline / Code, gated on host forge capability).
    <V1PullRequestDetailSurface
      key={`${scopedThreadKey(ref)}:${activeSurface.id}:${props.cwd ?? ""}`}
      threadId={props.threadId}
      cwd={props.cwd}
      reference={{
        host: activeSurface.host ?? "github.com",
        repository: activeSurface.repository,
        number: activeSurface.number,
      }}
      detailTab={activeSurface.detailTab ?? "summary"}
      visible={open}
      onChangeDetailTab={(tab) => {
        if (tab === "summary") store().setPullRequestDetailTab(ref, activeSurface.id, "summary");
        else if (tab === "guide") store().setPullRequestDetailTab(ref, activeSurface.id, "guide");
        else if (tab === "timeline") store().setPullRequestDetailTab(ref, activeSurface.id, "timeline");
        else if (tab === "code") store().setPullRequestDetailTab(ref, activeSurface.id, "code");
      }}
      onBackToList={() => store().open(ref, "pull-requests")}
      onOpenDiffTab={hasWorkspace ? () => store().open(ref, "diff") : undefined}
    />
  ) : (
    <PlannedSurface surface={activeSurface} />
  );
  // P3-T: side chat tabs among the closed ones are archived (onCloseSideChats removes each tab once its side chat is);
  // the others close through terminalSurfaceCloses (terminal tabs close their host terminals; other kinds use v1's own
  // store closes). Without a side chat among them, closeOthers is the whole close (a single terminal tab asks first).
  const closeSurfaces = (closed: readonly RightPanelSurface[], closeOthers: () => void) => {
    const sideChats = props.onCloseSideChats ? closed.flatMap((surface) => sideChatThreadId(surface) ?? []) : [];
    if (sideChats.length === 0) {
      closeOthers();
      return;
    }
    closes.closeListed(closed.filter((surface) => sideChatThreadId(surface) === null));
    props.onCloseSideChats?.(sideChats);
  };
  const indexOf = (surface: RightPanelSurface) => state.surfaces.findIndex((entry) => entry.id === surface.id);
  const addTerminal = () => {
    if (!terminals || !props.cwd) return;
    void terminals.launch(props.cwd, "panel", ({ terminalId }) => {
      store().openTerminal(ref, terminalId);
      focusTerminal(ref, terminalId);
    });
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
    openGoat2BrowserTab(ref, nextTabId, url);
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
          title: "Failed to copy path",
          description: "Clipboard API unavailable.",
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
          title: "Path copied",
          description: clipboardPath,
        });
      },
      (error) => {
        toastManager.add(
          stackedThreadToast({
            type: "error",
            title: "Failed to copy path",
            description: error instanceof Error ? error.message : "An error occurred.",
          }),
        );
      },
    );
  };
  const closes = terminalSurfaceCloses(ref, terminals);
  const closesRef = useRef(closes);
  closesRef.current = closes;
  useEffect(
    () => registerThreadSurfaceCloser(ref, (surface) => closesRef.current.closeSurface(surface)),
    [ref],
  );
  const tabs = (mode: "inline" | "sheet") => (
    <RightPanelTabs
      mode={mode}
      open={open}
      maximized={mode === "inline" ? maximized : false}
      inlineSize={inlineSize}
      layoutControls={layoutControls}
      keybindings={keybindings}
      getShortcutContext={getShortcutContext}
      surfaces={state.surfaces}
      environmentId={ref.environmentId}
      activeSurfaceId={activeSurface?.id ?? null}
      pendingSurfaceIds={NO_PENDING}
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
      onAddBrowserInProfile={() => store().openBrowser(ref, null)}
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
      onAddSideChat={props.onNewSideChat}
      addSideChatShortcut={props.newSideChatShortcut}
      onOpenSideChatThread={props.onOpenSideChatThread}
      sideChatParentTitle={sideChatParentLabel(props.sideChatParent)}
      browserAvailable
      terminalAvailable={hasWorkspace && terminals !== null}
      diffAvailable={hasWorkspace}
      filesAvailable={hasWorkspace}
      pullRequestAvailable={forgeEnabled && linkedPr !== null}
      pullRequestsAvailable={forgeEnabled}
      deviceAvailable={false}
      offeredSurfaces={offeredRightPanelSurfaces({
        forgeEnabled,
        hasLinkedPr: linkedPr !== null,
      })}
    >
      {content}
    </RightPanelTabs>
  );
  // v1 ChatRightPanel.tsx:19-50: inline beside the chat column, or a sheet below 980px.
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
