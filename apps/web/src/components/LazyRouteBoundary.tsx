import { type ReactNode } from "react";
import { RootErrorBoundary } from "./RootErrorBoundary.tsx";
export { hasChunkReloadGuard, isChunkLoadError, LazyRouteLoaded } from "./RootErrorBoundary.tsx";

export function workspaceRecoveryRoute(ui: { mode: string; threadId: string | null; botId: string; panelThreadId: string | null }, settingsPath: string | null): string {
  if (ui.mode === "settings") return JSON.stringify(["workspace", ui.mode, settingsPath]);
  if (ui.mode === "threads") return JSON.stringify(["workspace", ui.mode, ui.threadId]);
  if (ui.mode === "bots") return JSON.stringify(["workspace", ui.mode, ui.botId, ui.panelThreadId]);
  return JSON.stringify(["workspace", ui.mode]);
}

export function browserRecoveryRoute(thread: string, tab: string | null): string {
  return JSON.stringify(["browser", thread, tab]);
}

type Props = { route: string; children: ReactNode; reload?: () => void };
export function LazyRouteBoundary({ route, children, reload }: Props) {
  return <RootErrorBoundary route={route} {...(reload ? { onReload: reload } : {})}>{children}</RootErrorBoundary>;
}
