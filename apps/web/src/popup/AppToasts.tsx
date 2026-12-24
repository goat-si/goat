// Where toasts meet the app: the thread on screen, whose own toasts show, and the place that leaves the details card, the
// top bar and the composer free. components/ui/toast.tsx draws the toasts and knows neither.
import type { ScopedThreadRef } from "@goat2/contracts";
import type { ReactNode } from "react";
import { AnchoredToastProvider, ToastProvider } from "../components/ui/toast";
import { useComposerDraftStore } from "../composerDraftStore";
import { useThreadRouteTarget } from "../hooks/useThreadRouteTarget";
import { watchToastPlacement } from "./toastPlacement";

function useActiveThreadRefFromRoute(): ScopedThreadRef | null {
  const routeTarget = useThreadRouteTarget();
  const activeDraftSession = useComposerDraftStore((store) =>
    routeTarget?.kind === "draft" ? store.getDraftSession(routeTarget.draftId) : null,
  );

  if (routeTarget?.kind === "server") {
    return routeTarget.threadRef;
  }
  if (routeTarget?.kind === "draft" && activeDraftSession) {
    return {
      environmentId: activeDraftSession.environmentId,
      threadId: activeDraftSession.threadId,
    };
  }
  return null;
}

export function AppToastProvider({ children }: { readonly children?: ReactNode }) {
  return (
    <ToastProvider activeThreadRef={useActiveThreadRefFromRoute()} watchPlacement={watchToastPlacement}>
      {children}
    </ToastProvider>
  );
}

export function AppAnchoredToastProvider({ children }: { readonly children?: ReactNode }) {
  return (
    <AnchoredToastProvider activeThreadRef={useActiveThreadRefFromRoute()}>{children}</AnchoredToastProvider>
  );
}
