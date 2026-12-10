import { useEffect } from "react";
import { showUpdateAppliedToast } from "./RestartCoordinators.tsx";

// GOAT 1 #3992 (P1-04.3 item 3): after an update applies, the desktop keeps its install record in an
// awaiting-workspace phase until the workspace mounts, so a window that stays blank leaves the record for diagnosis.
// This tells the desktop the workspace mounted, once per page load; outside the desktop app it does nothing. App.tsx
// renders it inside the screen's error boundary, so a screen that fails to render never confirms.
// Slice U1: when ConfirmUpdateWorkspaceResult carries `appliedUpdate`, emits a one-time "Updated to vX.Y.Z" toast
// with a "What's changed" jump to Settings > About #app-updates.
let confirmed = false;

export function ConfirmUpdateWorkspace({
  onOpenAboutUpdates,
  notifyApplied = showUpdateAppliedToast,
}: {
  readonly onOpenAboutUpdates?: () => void;
  readonly notifyApplied?: typeof showUpdateAppliedToast;
} = {}) {
  // oxlint-disable-next-line goat/react-effect-budget -- tells the desktop once, after the workspace first mounts, that an applied update reached a working window (GOAT 1 #3992)
  useEffect(() => {
    if (confirmed) return;
    const confirm = window.goat2Desktop?.confirmUpdateWorkspace;
    if (typeof confirm !== "function") return;
    confirmed = true;
    void confirm()
      .then((result) => {
        if (result && typeof result === "object" && result.confirmed && result.appliedUpdate) {
          notifyApplied(result.appliedUpdate, onOpenAboutUpdates);
        }
      })
      .catch(() => undefined);
  }, [notifyApplied, onOpenAboutUpdates]);
  return null;
}

export function resetConfirmUpdateWorkspaceForTests(): void {
  confirmed = false;
}
