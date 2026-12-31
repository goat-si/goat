// Route shells (P14-4a entry diet): the bots and threads screens, and a bot's worker and split thread panes, are their
// own chunks, so a page that starts in one mode does not parse the other before its first frame. main.tsx loads the
// chunks the start state draws before the first render (the first commit already has them, no placeholder) and the
// others right after the first frame; a switch before that shows the route's placeholder for the moment its chunk
// takes. A chunk that does not load throws to the workspace's LazyRouteBoundary, as the other lazy modes' chunks do; the
// boundary reloads the page once, and only the route rendering clears that guard (deferredSurface.ts reloadGuard).
import type { ReactNode } from "react";
import { BotChatSkeleton, BotThreadPanelSkeleton } from "../bot-home/BotTranscriptSkeleton.tsx";
import { BotChatTabsRoute } from "../bot-home/useBotChatSelection.tsx";
import type { SplitThreadPane } from "../bot-home/SplitThreadPane.tsx";
import type { WorkerPanel } from "../bot-home/WorkerPanel.tsx";
import { RouteSidebarPlaceholder, RouteSuspenseFallback } from "../components/RouteSuspenseFallback.tsx";
import { DeferredLoadFailedNotice } from "../DeferredLoadFailed.tsx";
import { deferredSurface, type DeferredSurface } from "../deferredSurface.ts";
import * as P from "../paper/parts.tsx";
import type { TerminalsMode } from "../terminals/TerminalsMode.tsx";
import type { GoatAppsMode } from "../goat-apps/GoatAppsMode.tsx";
import type { ThreadMode } from "../threads/ThreadMode.tsx";
import type { UiState } from "../ui-state/uiState.ts";
import type { BotChat } from "./BotChat.tsx";

export const BotChatRoute = deferredSurface<Parameters<typeof BotChat>[0]>(
  () => import("./BotChat.tsx").then((m) => m.BotChat),
  { pending: () => <BotChatSkeleton />, reloadGuard: "bot-chat" },
);

/** A mode route's placeholder while its chunk loads: the rail, the top bar's row and the sidebar's column stand where the
 * loaded route draws them, around an empty well. */
const framePending = (rail: ReactNode, top: ReactNode, sidebar: ReactNode) => <P.Frame top={top} rail={rail} sidebar={sidebar} main={<RouteSuspenseFallback />} />;

export const ThreadModeRoute = deferredSurface<Parameters<typeof ThreadMode>[0]>(
  () => import("../threads/ThreadMode.tsx").then((m) => m.ThreadMode),
  {
    // The sidebar column is 1px narrower than the thread frame's, which draws its rim inside the column.
    pending: ({ rail, sidebarOpen, sidebarOverlay, sidebarWidth }) => framePending(rail, <P.TopBar>{null}</P.TopBar>,
      sidebarOpen && !sidebarOverlay && sidebarWidth ? <RouteSidebarPlaceholder width={sidebarWidth.width - 1 + "px"} /> : null),
    reloadGuard: "thread-mode",
  },
);

// Lane T2: the Terminals workspace, its own chunk; its rail frame holds the screen while the chunk loads.
export const TerminalsRoute = deferredSurface<Parameters<typeof TerminalsMode>[0]>(
  () => import("../terminals/TerminalsMode.tsx").then((m) => m.TerminalsMode),
  {
    pending: ({ rail, top, wrapSidebar }) => framePending(rail, top, wrapSidebar ? wrapSidebar(<RouteSidebarPlaceholder />) : null),
    reloadGuard: "terminals-mode",
  },
);

// Track A-Web: the GOAT Apps Hub & Full-Tab App Surface, loaded as its own chunk.
export const GoatAppsRoute = deferredSurface<Parameters<typeof GoatAppsMode>[0]>(
  () => import("../goat-apps/GoatAppsMode.tsx").then((m) => m.GoatAppsMode),
  {
    pending: ({ rail, top, wrapSidebar }) => framePending(rail, top, wrapSidebar ? wrapSidebar(<RouteSidebarPlaceholder />) : null),
    reloadGuard: "goat-apps-mode",
  },
);

/** The modes that are one deferred surface in the plain frame, with their top bar titles. */
export const FRAME_MODE_TITLES = { terminals: "nav.terminals", apps: "nav.apps" } as const;
export const isFrameMode = (mode: UiState["mode"]): mode is keyof typeof FRAME_MODE_TITLES => mode in FRAME_MODE_TITLES;

export function FrameModeRoute({ mode, activeThreadId, ...frame }: Parameters<typeof GoatAppsMode>[0] & { readonly mode: keyof typeof FRAME_MODE_TITLES }) {
  return mode === "apps" ? <GoatAppsRoute {...frame} activeThreadId={activeThreadId} /> : <TerminalsRoute {...frame} />;
}

// A bot's split thread pane and worker panel sit in the bot panel slot, so they hold it with the panel's skeleton, and a
// chunk that did not load says so in that slot with a retry instead of taking the bot screen down.
export const SplitThreadPaneRoute = deferredSurface<Parameters<typeof SplitThreadPane>[0]>(
  () => import("../bot-home/SplitThreadPane.tsx").then((m) => m.SplitThreadPane),
  { pending: () => <BotThreadPanelSkeleton />, failed: ({ retry }) => <DeferredLoadFailedNotice retry={retry} /> },
);

export const WorkerPanelRoute = deferredSurface<Parameters<typeof WorkerPanel>[0]>(
  () => import("../bot-home/WorkerPanel.tsx").then((m) => m.WorkerPanel),
  { pending: () => <BotThreadPanelSkeleton />, failed: ({ retry }) => <DeferredLoadFailedNotice retry={retry} /> },
);

const ROUTES: ReadonlyArray<DeferredSurface> = [BotChatRoute, BotChatTabsRoute, ThreadModeRoute, SplitThreadPaneRoute, WorkerPanelRoute];

/** Fetches the route chunks the workspace draws for `state` (each fetched once), or null when it draws none of them. */
export function preloadWorkspaceRoute(state: Pick<UiState, "mode" | "splitThreadId" | "panelThreadId">): Promise<void> | null {
  const routes =
    state.mode === "threads" ? [ThreadModeRoute]
    : state.mode === "bots" ? [BotChatRoute, BotChatTabsRoute, ...(state.splitThreadId ? [SplitThreadPaneRoute] : state.panelThreadId ? [WorkerPanelRoute] : [])]
    : [];
  return routes.length === 0 ? null : Promise.all(routes.map((route) => route.preload())).then(() => undefined);
}

/** Resolves once every route shell renders without a placeholder (after the first frame, and tests that assert at once). */
export async function preloadWorkspaceRoutes(): Promise<void> {
  await Promise.all(ROUTES.map((route) => route.preload()));
}

