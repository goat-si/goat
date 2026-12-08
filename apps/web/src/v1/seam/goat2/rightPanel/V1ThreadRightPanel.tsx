import { webT } from "../../../../i18n/index";
import { ArtifactPanelSurface } from "./ArtifactPanelSurface.tsx";
import { findThreadCard } from "../../../../host/threadIdentity.ts";
// Right-panel mount for GOAT 2 threads: connects per-thread surfaces (Browser, Terminal, Files, Changes, Pull Requests, Side
// Chat, Agents, Artifact) to rightPanelStore, wires per-profile browser tabs, anchors the SpacesChip inside the surface area.
import { scopedThreadKey, scopeThreadRef } from "@goat/client-runtime/environment";
import { formatFilePathForClipboard } from "@goat/client-runtime/media-actions";
import { ThreadId, type ScopedThreadRef } from "@goat/contracts";
import { resolvePathLinkTarget } from "@goat/shared/fileLinks";
import { lazy, Suspense, useEffect, useMemo, useRef, useState, useSyncExternalStore, type ReactNode } from "react";
import type { PreviewSessionSnapshot } from "@goat/contracts";
import type { PullRequestSummary } from "@goat2/contracts-rs";
import { useOptionalHostClient } from "../../../../host/HostProvider.tsx";
import { worktreeNotReadyReason } from "../../../../host/threadCwd.ts";
import { useWebT } from "../../../../i18n/index.ts";
import { browserRecoveryRoute, LazyRouteBoundary, LazyRouteLoaded } from "../../../../components/LazyRouteBoundary.tsx";
import { RouteSuspenseFallback } from "../../../../components/RouteSuspenseFallback.tsx";
import { RightPanelTabs } from "../../../components/RightPanelTabs";
import { RightPanelSheet } from "../../../components/RightPanelSheet";
import {
  ArchiveIcon,
  ChevronDownIcon,
  ChevronRightIcon,
  EllipsisIcon,
  ExternalLinkIcon,
  MessagesSquareIcon,
  UndoIcon,
} from "../../../components/solar";
import { Button } from "../../../components/ui/button";
import { Popover, PopoverPopup, PopoverTrigger } from "../../../components/ui/popover";
import { Tooltip, TooltipPopup, TooltipTrigger } from "../../../components/ui/tooltip";
import { stackedThreadToast, toastManager } from "../../../components/ui/toast";
import { V1DialogPortalContainer, v1SheetPortalRoot } from "../../base-ui/portalRoot";
import {
  SURFACE_DISABLED_REASONS,
  type RightPanelLauncherSurface,
} from "../../../components/rightPanelSurfaceAvailability";
import { requestWorkspaceFocus } from "../../../lib/workspaceFocus";
import { PanelLayoutControls, RightPanelMaximizeControl } from "../../../components/chat/PanelLayoutControls";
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
  listArchivedSideChatThreads,
  sideChatAutoSummary,
} from "../sideChat/sideChatTabs";
import { readPermanentSideChatLabels, restoreSideChat } from "../sideChat/sideChatPort";
import {
  goat2PreviewSnapshot,
  openGoat2BrowserTab,
  resolveGoat2RuntimeTabId,
  setGoat2BrowserTabViewport,
  useGoat2ThreadBrowser,
} from "../../previewStateStore";
import { goat2RuntimeTabId } from "../browser/browserRuntimeTabId";
import { previewBridge } from "../../../components/preview/previewBridge";
import { PersistentThreadTerminalPanel } from "../../components/PersistentThreadTerminals";
import { terminalLabelsOf, useThreadTerminals } from "../../state/threadTerminals";
import { AppAtomRegistryProvider } from "../../../rpc/atomRegistry";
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

const V1BrowserTab = lazy(() => import("../browser/V1BrowserTab").then((module) => ({ default: module.V1BrowserTab })));
const V1DeviceTab = lazy(() => import("../device/V1DeviceTab").then((module) => ({ default: module.V1DeviceTab })));

/** The thread whose panel this is; the new-thread page keeps its own panel (v1 keeps one for its draft thread too). */
export function rightPanelThreadRef(threadId: string | null): ScopedThreadRef {
  return scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make(threadId ?? "goat2-new-thread"));
}

const NO_PENDING: ReadonlySet<string> = new Set();
/** Live v1 launcher surfaces (includes Stage 1 Device; pull requests appear when host forge capability is active). */
export const OFFERED_SURFACES: ReadonlySet<RightPanelLauncherSurface> = new Set([
  "browser",
  "terminal",
  "files",
  "diff",
  "device",
]);
export const OFFERED_SURFACES_WITH_FORGE: ReadonlySet<RightPanelLauncherSurface> = new Set([
  "browser",
  "terminal",
  "files",
  "diff",
  "pullRequests",
  "device",
]);
export const OFFERED_SURFACES_WITH_LINKED_PR: ReadonlySet<RightPanelLauncherSurface> = new Set([
  "browser",
  "terminal",
  "files",
  "diff",
  "pullRequest",
  "pullRequests",
  "device",
]);

export function offeredRightPanelSurfaces(options: {
  readonly forgeEnabled: boolean;
  readonly hasLinkedPr: boolean;
}): ReadonlySet<RightPanelLauncherSurface> {
  if (!options.forgeEnabled) return OFFERED_SURFACES;
  return options.hasLinkedPr ? OFFERED_SURFACES_WITH_LINKED_PR : OFFERED_SURFACES_WITH_FORGE;
}

type PlannedKind = Exclude<RightPanelSurface["kind"], "side-chat" | "preview" | "terminal" | "agents" | "files" | "file" | "diff" | "device" | "artifact">;
const PLANNED_BY_KIND: Record<PlannedKind, PlannedId> = {
  "pull-request": "panel-pull-requests",
  "pull-requests": "panel-pull-requests",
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
const NOOP_SUBSCRIBE = () => () => {};
const EMPTY_SUMMARIES: Readonly<Record<string, string>> = {};

function shallowEqualSummaries(
  a: Readonly<Record<string, string>>,
  b: Readonly<Record<string, string>>,
): boolean {
  if (a === b) return true;
  const keysA = Object.keys(a);
  const keysB = Object.keys(b);
  if (keysA.length !== keysB.length) return false;
  for (const key of keysA) {
    if (a[key] !== b[key]) return false;
  }
  return true;
}

/** Subscribes only to this parent's side-chat 40-char summaries with shallow equality so streaming ticks never re-render the right panel. */
function useOptionalSideChatSummaries(
  client: ReturnType<typeof useOptionalHostClient>,
  parentCardId: string | null,
  parentCards: Readonly<Record<string, ThreadCard>>,
): Readonly<Record<string, string>> {
  const lastRef = useRef<Readonly<Record<string, string>>>(EMPTY_SUMMARIES);
  const read = () => {
    if (parentCardId === null) return EMPTY_SUMMARIES;
    const threads = client?.getSnapshot().state.threads;
    const next: Record<string, string> = {};
    let hasAny = false;
    for (const card of Object.values(parentCards)) {
      if (card.sideChatOf !== parentCardId) continue;
      const summary = sideChatAutoSummary(card, threads?.[card.id]?.lines);
      if (summary !== null) {
        next[card.id] = summary;
        hasAny = true;
      }
    }
    const candidate = hasAny ? next : EMPTY_SUMMARIES;
    if (shallowEqualSummaries(lastRef.current, candidate)) return lastRef.current;
    lastRef.current = candidate;
    return candidate;
  };
  return useSyncExternalStore(client ? client.subscribe : NOOP_SUBSCRIBE, read);
}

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
    toggleThreadRightPanelMaximized(threadId);
  });
  const openAgents = useStableCallback((selectedAgentKey?: string) => {
    if (threadId !== null) useRightPanelStore.getState().openAgents(ref, selectedAgentKey);
  });
  return { ref, open, maximized, sheet, close, toggle, toggleMaximized, openAgents };
}

/** ART-UX: opens an artifact's tab (that version, else the latest) in this thread's right panel, or in the Artifacts
 * page's own panel (its page key), and shows the panel. */
export function openArtifactInThreadPanel(
  threadId: string,
  tab: { readonly artifactId: string; readonly machine: { readonly nodeId: string; readonly name: string } | null; readonly title: string; readonly version?: number | null },
): void {
  useRightPanelStore.getState().openArtifact(rightPanelThreadRef(threadId), tab);
}

/** ART-UX: the artifact the thread's right panel has selected ("<nodeId or local>\u0000<artifactId>"), else null. */
export function useThreadPanelArtifact(threadId: string): string | null {
  const ref = rightPanelThreadRef(threadId);
  return useRightPanelStore((s) => {
    const state = selectThreadRightPanelState(s.byThreadKey, ref);
    const surface = state.surfaces.find((entry) => entry.id === state.activeSurfaceId);
    return surface?.kind === "artifact" ? (surface.machine?.nodeId ?? "local") + "\u0000" + surface.artifactId : null;
  });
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

/**
 * Cmd+Shift+J (`preview.toggle`), GOAT 1 useRightPanelActions.ts:186-199 togglePreviewPanel @ 916b5ccc1b2: a panel showing
 * a Browser tab closes (not maximized); otherwise the panel opens on the Browser tab it last showed, else the first
 * Browser tab, else a new one. GOAT 1 floats the closed tab into its mini player; GOAT 2 has no floating browser, so the
 * tab stays in the strip. False when this window has no built-in browser (GOAT 1 then says "Preview is desktop-only").
 */
export function toggleThreadBrowser(threadId: string | null): boolean {
  if (!previewBridge) return false;
  const ref = rightPanelThreadRef(threadId);
  const store = useRightPanelStore.getState();
  const state = selectThreadRightPanelState(store.byThreadKey, ref);
  const active = state.surfaces.find((surface) => surface.id === state.activeSurfaceId);
  if (state.isOpen && active?.kind === "preview") {
    store.setMaximized(ref, false);
    store.close(ref);
  } else if (!state.isOpen && active?.kind === "preview") {
    store.toggleVisibility(ref);
  } else {
    store.toggle(ref, "preview");
  }
  return true;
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
  const webT = useWebT();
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
  const worktreeNotice =
    !hasWorkspace && client && props.threadId
      ? worktreeNotReadyReason(findThreadCard(client.getSnapshot().state.cards, props.threadId))
      : null;
  const { port: forgePort, enabled: forgeEnabled, version: forgeVersion } = useForgePort(client);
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
    return () => {
      cancelled = true;
    };
  }, [forgeEnabled, open, props.threadId, props.cwd, linkedPrScope, currentBranch, forgeVersion, forgePort]);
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
  const parentCards = props.sideChatParent?.cards ?? NO_CARDS;
  const parentCardId = props.sideChatParent?.card.id ?? null;
  const sideChatSummariesByThreadId = useOptionalSideChatSummaries(client, parentCardId, parentCards);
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
      <RightPanelMaximizeControl maximized={maximized} onToggle={panel.toggleMaximized} />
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
  const sideChatTabs = useMemo(
    () => state.surfaces.flatMap((surface) => {
      const threadId = sideChatThreadId(surface);
      return threadId === null ? [] : [{ surfaceId: surface.id, threadId }];
    }),
    [state.surfaces],
  );
  const unreadSurfaceIds = useSideChatUnread(sideChatTabs, open ? activeSideChat : null, props.sideChatParent?.cards ?? NO_CARDS);
  // The terminal tab runs the drawer's atom commands (write, resize) in the app registry.
  const content = activeSurface === null ? null : activeSurface.kind === "agents" ? (
    open ? props.agentsSurface?.(activeSurface.selectedAgentKey, activeSurface.selectionRevision) ?? null : null
  ) : activeSurface.kind === "side-chat" ? (
    props.sideChat && activeSideChat !== null
      ? (
        <div data-right-panel="side-chat" className="relative flex min-h-0 min-w-0 flex-1 flex-col">
          {sideChatOverflowMenu}
          {props.sideChat(activeSideChat)}
        </div>
      )
      : null
  ) : activeSurface.kind === "artifact" ? <ArtifactPanelSurface key={activeSurface.id} artifactId={activeSurface.artifactId} machine={activeSurface.machine} version={activeSurface.version} />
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
      surfaceId={activeSurface.id}
      threadId={props.threadId}
      cwd={props.cwd}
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
      onAddSideChat={props.onNewSideChat}
      addSideChatShortcut={props.newSideChatShortcut}
      onOpenSideChatThread={props.onOpenSideChatThread}
      sideChatParentTitle={sideChatParentLabel(props.sideChatParent)}
      sideChatSummariesByThreadId={sideChatSummariesByThreadId}
      browserAvailable
      terminalAvailable={hasWorkspace && terminals !== null}
      diffAvailable={hasWorkspace}
      filesAvailable={hasWorkspace}
      pullRequestAvailable={forgeEnabled && hasWorkspace && linkedPr !== null}
      pullRequestsAvailable={forgeEnabled && hasWorkspace}
      deviceAvailable={props.threadId !== null}
      offeredSurfaces={offeredRightPanelSurfaces({
        forgeEnabled,
        hasLinkedPr: linkedPr !== null,
      })}
      bottomOverlay={
        <SpacesChip
          currentThreadId={props.threadId}
          activeSurfaceKind={activeSurface?.kind ?? null}
          mode={mode}
          cards={props.sideChatParent?.cards}
          onOpenThread={props.onOpenThread}
        />
      }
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

export function toggleThreadRightPanelMaximized(threadId: string | null): boolean {
  const ref = rightPanelThreadRef(threadId);
  const store = useRightPanelStore.getState();
  const state = selectThreadRightPanelState(store.byThreadKey, ref);
  if (!state.isOpen) return false;
  if (!state.maximized) requestWorkspaceFocus({ area: "panel" });
  store.setMaximized(ref, !state.maximized);
  return true;
}
