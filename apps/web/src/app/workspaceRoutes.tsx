// Route shells (P14-4a entry diet): the bots and threads screens, and a bot's worker and split thread panes, are their
// own chunks, so a page that starts in one mode does not parse the other before its first frame. main.tsx loads the
// chunks the start state draws before the first render (the first commit already has them, no placeholder) and the
// others right after the first frame; a switch before that shows the route's placeholder for the moment its chunk
// takes. A chunk that does not load throws to the workspace's LazyRouteBoundary, as the other lazy modes' chunks do; the
// boundary reloads the page once, and only the route rendering clears that guard (deferredSurface.ts reloadGuard).
import type { ReactNode } from "react";
import { BotPanelSkeleton, BotTranscriptSkeleton } from "../bot-home/BotTranscriptSkeleton.tsx";
import type { SplitThreadPane } from "../bot-home/SplitThreadPane.tsx";
import type { WorkerPanel } from "../bot-home/WorkerPanel.tsx";
import { RouteSuspenseFallback } from "../components/RouteSuspenseFallback.tsx";
import { DeferredLoadFailedNotice } from "../DeferredLoadFailed.tsx";
import { deferredSurface, type DeferredSurface } from "../deferredSurface.ts";
import * as P from "../paper/parts.tsx";
import type { TerminalsMode } from "../terminals/TerminalsMode.tsx";
import type { ThreadMode } from "../threads/ThreadMode.tsx";
import type { UiState } from "../ui-state/uiState.ts";
import type { BotChat } from "./BotChat.tsx";

export const BotChatRoute = deferredSurface<Parameters<typeof BotChat>[0]>(
  () => import("./BotChat.tsx").then((m) => m.BotChat),
  { pending: () => <BotTranscriptSkeleton />, reloadGuard: "bot-chat" },
);

/** A mode route's placeholder while its chunk loads: the rail with an empty well. */
const railFramePending = ({ rail }: { readonly rail: ReactNode }) => <P.Frame top={null} rail={rail} sidebar={null} main={<RouteSuspenseFallback />} />;

export const ThreadModeRoute = deferredSurface<Parameters<typeof ThreadMode>[0]>(
  () => import("../threads/ThreadMode.tsx").then((m) => m.ThreadMode),
  { pending: railFramePending, reloadGuard: "thread-mode" },
);

// Lane T2: the Terminals workspace, its own chunk; its rail frame holds the screen while the chunk loads.
export const TerminalsRoute = deferredSurface<Parameters<typeof TerminalsMode>[0]>(
  () => import("../terminals/TerminalsMode.tsx").then((m) => m.TerminalsMode),
  { pending: railFramePending, reloadGuard: "terminals-mode" },
);

// A bot's split thread pane and worker panel sit in the bot panel slot, so they hold it with the panel's skeleton, and a
// chunk that did not load says so in that slot with a retry instead of taking the bot screen down.
export const SplitThreadPaneRoute = deferredSurface<Parameters<typeof SplitThreadPane>[0]>(
  () => import("../bot-home/SplitThreadPane.tsx").then((m) => m.SplitThreadPane),
  { pending: () => <BotPanelSkeleton />, failed: ({ retry }) => <DeferredLoadFailedNotice retry={retry} /> },
);

export const WorkerPanelRoute = deferredSurface<Parameters<typeof WorkerPanel>[0]>(
  () => import("../bot-home/WorkerPanel.tsx").then((m) => m.WorkerPanel),
  { pending: () => <BotPanelSkeleton />, failed: ({ retry }) => <DeferredLoadFailedNotice retry={retry} /> },
);

const ROUTES: ReadonlyArray<DeferredSurface> = [BotChatRoute, ThreadModeRoute, SplitThreadPaneRoute, WorkerPanelRoute];

/** Fetches the route chunks the workspace draws for `state` (each fetched once), or null when it draws none of them. */
export function preloadWorkspaceRoute(state: Pick<UiState, "mode" | "splitThreadId" | "panelThreadId">): Promise<void> | null {
  const routes =
    state.mode === "threads" ? [ThreadModeRoute]
    : state.mode === "bots" ? [BotChatRoute, ...(state.splitThreadId ? [SplitThreadPaneRoute] : state.panelThreadId ? [WorkerPanelRoute] : [])]
    : [];
  return routes.length === 0 ? null : Promise.all(routes.map((route) => route.preload())).then(() => undefined);
}

/** Resolves once every route shell renders without a placeholder (after the first frame, and tests that assert at once). */
export async function preloadWorkspaceRoutes(): Promise<void> {
  await Promise.all(ROUTES.map((route) => route.preload()));
}

