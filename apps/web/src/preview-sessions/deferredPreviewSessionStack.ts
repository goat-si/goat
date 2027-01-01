// Preload previews at idle or thread mount to keep them off the first frame.
// Show load failures only when an active run could have a preview session.
import { createElement, useSyncExternalStore, type ComponentProps } from "react";
import { DeferredLoadFailedNotice } from "../DeferredLoadFailed.tsx";
import { deferredSurface } from "../deferredSurface.ts";
import { useOptionalHostClient } from "../host/HostProvider.tsx";
import type { PreviewSessionStack as PreviewSessionStackComponent } from "./PreviewSessionStack.tsx";

function PreviewSessionStackLoadFailed({
  threadId,
  retry,
}: ComponentProps<typeof PreviewSessionStackComponent> & { readonly retry: () => void }) {
  const client = useOptionalHostClient();
  const subscribe = (notify: () => void) => (client ? client.subscribe(notify) : () => {});
  const hasActiveRun = useSyncExternalStore(
    subscribe,
    () => (client && threadId ? Boolean(client.getSnapshot().state.cards[threadId]?.activeRunId) : false),
    () => false,
  );
  if (!hasActiveRun) return null;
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
