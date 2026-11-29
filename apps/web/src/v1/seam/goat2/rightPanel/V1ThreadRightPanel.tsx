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
//   onOpenSideChatThread opens a side chat as a full thread (for P3-W's tab menu item "Open as a full thread").
import { scopedThreadKey, scopeThreadRef } from "@goat/client-runtime/environment";
import { DEFAULT_RESOLVED_KEYBINDINGS } from "@goat/shared/keybindings";
import { nextTerminalId } from "@goat/shared/terminalLabels";
import { ThreadId, type ScopedThreadRef } from "@goat/contracts";
import { useMemo, type ReactNode } from "react";
import type { PreviewSessionSnapshot } from "@goat/contracts";
import { RightPanelTabs } from "../../../components/RightPanelTabs";
import { RightPanelSheet } from "../../../components/RightPanelSheet";
import type { RightPanelLauncherSurface } from "../../../components/rightPanelSurfaceAvailability";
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
import { isElectron } from "../../../env";
import { Planned } from "../../../../planned/Planned.tsx";
import { PLANNED, type PlannedId } from "../../../../planned/registry.ts";
import { GOAT2_ENVIRONMENT_ID } from "../environment";
import { goat2PreviewSnapshot, useGoat2ThreadBrowser } from "../../previewStateStore";
import { V1BrowserTab, type Goat2BrowserAskPage } from "../browser/V1BrowserTab";
import { goat2RuntimeTabId } from "../browser/Goat2BrowserHost";

/** The thread whose panel this is; the new-thread page keeps its own panel (v1 keeps one for its draft thread too). */
export function rightPanelThreadRef(threadId: string | null): ScopedThreadRef {
  return scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make(threadId ?? "goat2-new-thread"));
}

const NO_PENDING: ReadonlySet<string> = new Set();
/** Every v1 launcher surface except the pull request pair (see the header). */
const OFFERED_SURFACES: ReadonlySet<RightPanelLauncherSurface> = new Set(["browser", "terminal", "files", "diff", "device"]);
const NO_TERMINAL_LABELS: ReadonlyMap<string, string> = new Map();

type PlannedKind = Exclude<RightPanelSurface["kind"], "side-chat" | "preview">;
const PLANNED_BY_KIND: Record<PlannedKind, PlannedId> = {
  terminal: "panel-terminal",
  files: "panel-files",
  file: "panel-files",
  diff: "panel-diff",
  "pull-request": "panel-pull-requests",
  "pull-requests": "panel-pull-requests",
  device: "panel-device",
};

function PlannedSurface({ surface }: { surface: Extract<RightPanelSurface, { kind: PlannedKind }> }) {
  const id = PLANNED_BY_KIND[surface.kind];
  return (
    <div data-planned-surface={surface.kind} className="flex min-h-0 flex-1 flex-col items-center justify-center gap-2 px-6 text-center">
      <Planned id={id} />
      <p className="max-w-xs text-muted-foreground text-sm">{PLANNED[id].what}</p>
    </div>
  );
}

/** v1 terminal ids (terminalLabels.ts nextTerminalId: "term-<n>", labelled "Terminal <n>"), unique within the panel. */
const newTerminalId = (surfaces: readonly RightPanelSurface[]) =>
  nextTerminalId(surfaces.flatMap((surface) => (surface.kind === "terminal" ? surface.terminalIds : [])));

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
  /** P3-T: opens a side chat as a full thread (the tab menu's "Open as a full thread", P3-W). */
  readonly onOpenSideChatThread?: (threadId: string) => void;
  /** Ask in a Browser tab: puts the page into this thread's composer. Absent when there is no composer (Ask hidden). */
  readonly onAsk?: ((page: Goat2BrowserAskPage) => void) | undefined;
}

const sideChatThreadId = (surface: RightPanelSurface): string | null =>
  surface.kind === "side-chat" && "threadId" in surface ? surface.threadId : null;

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
    else useRightPanelStore.getState().toggleVisibility(ref);
  });
  const toggleMaximized = useStableCallback(() => {
    if (!open) return;
    useRightPanelStore.getState().setMaximized(ref, !maximized);
  });
  return { ref, open, maximized, sheet, close, toggle, toggleMaximized };
}

export function V1ThreadRightPanel(props: V1ThreadRightPanelProps) {
  const panel = useThreadRightPanel(props.threadId);
  const { active: animationsActive, durationMs } = usePanelAnimationSettings();
  // v1 ChatView.tsx:996-1003,4115: the panel stays mounted only while open and for its close animation, so a closed
  // panel keeps no tab row, resize observers or surface mounted.
  const presence = usePanelPresence(panel.open, true, animationsActive, scopedThreadKey(panel.ref), durationMs);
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
    widthStorageKey: `goat:preview-panel-width:${scopedThreadKey(ref)}`,
  });
  const store = useRightPanelStore.getState;
  const hasWorkspace = props.cwd !== null && props.cwd !== "";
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
  const previewRuntimeTabId = useStableCallback((tabId: string) => goat2RuntimeTabId(ref, tabId));
  const getShortcutContext = useStableCallback(
    (): ShortcutMatchContext => ({
      terminalFocus: false,
      terminalOpen: false,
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
        terminalAvailable={false}
        terminalOpen={false}
        terminalShortcutLabel={null}
        threadPanelOpen={false}
        threadPanelPresentation="popover"
        threadPanelShortcutLabel={null}
        rightPanelAvailable
        rightPanelOpen={open}
        rightPanelShortcutLabel={null}
        rightPanelMaximized={maximized}
        onToggleMaximized={panel.toggleMaximized}
        onToggleTerminal={() => {}}
        onToggleThreadPanel={() => {}}
        onToggleRightPanel={panel.toggle}
      />
    </div>
  ) : null;
  const activeSideChat = activeSurface ? sideChatThreadId(activeSurface) : null;
  // v1's singleton side-chat surface never shows here: useSideChats reconciles it away (P3-T).
  const content = activeSurface === null ? null : activeSurface.kind === "side-chat" ? (
    props.sideChat && activeSideChat !== null
      ? <div data-right-panel="side-chat" className="flex min-h-0 flex-1 flex-col">{props.sideChat(activeSideChat)}</div>
      : null
  ) : activeSurface.kind === "preview" ? (
    <V1BrowserTab
      key={activeSurface.id}
      threadRef={ref}
      tabId={activeSurface.resourceId}
      visible={open}
      surfaces={state.surfaces}
      onAsk={props.onAsk}
    />
  ) : (
    <PlannedSurface surface={activeSurface} />
  );
  // P3-T: side chat tabs among the closed ones are archived (onCloseSideChats removes each tab once its side chat is);
  // the others close with v1's own actions.
  const closeSurfaces = (closed: readonly RightPanelSurface[], closeOthers: () => void) => {
    const sideChats = props.onCloseSideChats ? closed.flatMap((surface) => sideChatThreadId(surface) ?? []) : [];
    if (sideChats.length === 0) {
      closeOthers();
      return;
    }
    for (const surface of closed) if (sideChatThreadId(surface) === null) store().closeSurface(ref, surface.id);
    props.onCloseSideChats?.(sideChats);
  };
  const indexOf = (surface: RightPanelSurface) => state.surfaces.findIndex((entry) => entry.id === surface.id);
  const tabs = (mode: "inline" | "sheet") => (
    <RightPanelTabs
      mode={mode}
      open={open}
      maximized={mode === "inline" ? maximized : false}
      inlineSize={inlineSize}
      layoutControls={layoutControls}
      keybindings={DEFAULT_RESOLVED_KEYBINDINGS}
      getShortcutContext={getShortcutContext}
      surfaces={state.surfaces}
      environmentId={ref.environmentId}
      activeSurfaceId={activeSurface?.id ?? null}
      pendingSurfaceIds={NO_PENDING}
      previewSessions={previewSessions}
      desktopByTabId={browser.desktopByTabId}
      previewRuntimeTabId={previewRuntimeTabId}
      terminalLabelsById={NO_TERMINAL_LABELS}
      onActivate={(surface) => store().activateSurface(ref, surface.id)}
      onRenameDevice={(surfaceId, title) => store().renameDevice(ref, surfaceId, title)}
      onCloseSurface={(surface) => closeSurfaces([surface], () => store().closeSurface(ref, surface.id))}
      onCloseOtherSurfaces={(surface) =>
        closeSurfaces(state.surfaces.filter((entry) => entry.id !== surface.id), () => store().closeOtherSurfaces(ref, surface.id))}
      onCloseSurfacesToRight={(surface) =>
        closeSurfaces(state.surfaces.slice(indexOf(surface) + 1), () => store().closeSurfacesToRight(ref, surface.id))}
      onCloseAllSurfaces={() => closeSurfaces(state.surfaces, () => store().closeAllSurfaces(ref))}
      onMoveSurface={(surfaceId, toIndex) => store().moveSurface(ref, surfaceId, toIndex)}
      onCopyFilePath={(relativePath) => void navigator.clipboard?.writeText(relativePath)}
      onAddBrowser={() => store().openBrowser(ref, null)}
      onAddBrowserInProfile={() => store().openBrowser(ref, null)}
      onAddTerminal={() => store().openTerminal(ref, newTerminalId(state.surfaces))}
      onAddDiff={() => store().open(ref, "diff")}
      onAddFiles={() => store().open(ref, "files")}
      onAddPullRequest={() => {}}
      onAddPullRequests={() => store().open(ref, "pull-requests")}
      onAddDevice={() => store().open(ref, "device")}
      browserAvailable
      terminalAvailable={hasWorkspace}
      diffAvailable={hasWorkspace}
      filesAvailable={hasWorkspace}
      pullRequestAvailable={false}
      pullRequestsAvailable={false}
      deviceAvailable
      offeredSurfaces={OFFERED_SURFACES}
    >
      {content}
    </RightPanelTabs>
  );
  // v1 ChatRightPanel.tsx:19-50: inline beside the chat column, or a sheet below 980px.
  if (!sheet) return tabs("inline");
  return (
    <RightPanelSheet animationDurationMs={animationsActive ? durationMs : 0} open={open} onClose={panel.close}>
      {tabs("sheet")}
    </RightPanelSheet>
  );
}
