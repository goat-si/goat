import { useEffect } from "react";
import { showUpdateAppliedToast } from "./RestartCoordinators.tsx";

// Confirm once inside the screen error boundary. A blank or failed workspace must leave the desktop install
// record pending for diagnosis. An applied update also triggers a one-time toast.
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
