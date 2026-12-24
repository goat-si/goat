// Floating agent-screen preview cards (PreviewSessionStack.tsx: desktop/browser/device live frames, cursor overlays,
// remote browser input) mount only as a secondary overlay on active agent-screen sessions, so they load as their own
// chunk (deferredSurface.ts), fetched with the idle preload after the first frame (surfaces.shell.ts
// preloadDeferredSurfaces) or when a thread mounts. A chunk failure shows a retry notice only while the thread has an
// active preview session, so normal threads never show a phantom error.
import { createElement, type ComponentProps } from "react";
import { DeferredLoadFailedNotice } from "../DeferredLoadFailed.tsx";
import { deferredSurface } from "../deferredSurface.ts";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";
import { useDeviceState } from "../state/device.ts";
import type { PreviewSessionStack as PreviewSessionStackComponent } from "./PreviewSessionStack.tsx";
import { useComputerUseSessions } from "./useComputerUseSessions.ts";

function PreviewSessionStackLoadFailed({
  threadId,
  retry,
}: ComponentProps<typeof PreviewSessionStackComponent> & { readonly retry: () => void }) {
  const { cards } = useComputerUseSessions();
  const { state: devices } = useDeviceState(GOAT2_ENVIRONMENT_ID);
  const hasSession =
    cards.some((card) => !threadId || card.threadId === threadId) ||
    (devices.hostStatus !== "disabled" && devices.sessions.some((session) => !threadId || session.threadId === threadId));
  if (!hasSession) return null;
  return createElement(
    "div",
    {
      className: "pointer-events-auto fixed right-3 z-40",
      style: { top: "3.5rem" },
      "data-preview-session-stack-load-failed": "",
    },
    createElement(DeferredLoadFailedNotice, { retry }),
  );
}

export const DeferredPreviewSessionStack = deferredSurface<ComponentProps<typeof PreviewSessionStackComponent>>(
  () => import("./PreviewSessionStack.tsx").then((m) => m.PreviewSessionStack),
  { failed: PreviewSessionStackLoadFailed },
);

/** Fetches the preview-session stack chunk ahead of intent; a failed fetch is retried on mount. */
export function preloadPreviewSessionStack(): void {
  DeferredPreviewSessionStack.preload().catch(() => undefined);
}
