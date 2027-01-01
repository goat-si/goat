import { useEffect } from "react";
import { create } from "zustand";
import type { AppliedDesktopUpdateInfo } from "../env.d.ts";

export const useAppliedUpdate = create<{
  info: AppliedDesktopUpdateInfo | null;
  open: (() => void) | null;
}>(() => ({ info: null, open: null }));

// Confirm once inside the screen error boundary. A blank or failed workspace must leave the desktop install
// record pending for diagnosis.
let confirmed = false;

export function ConfirmUpdateWorkspace({
  onOpenAboutUpdates,
}: {
  readonly onOpenAboutUpdates?: () => void;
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
          useAppliedUpdate.setState({ info: result.appliedUpdate, open: onOpenAboutUpdates ?? null });
        }
      })
      .catch(() => undefined);
  }, [onOpenAboutUpdates]);
  return null;
}

export function resetConfirmUpdateWorkspaceForTests(): void {
  confirmed = false;
  useAppliedUpdate.setState({ info: null, open: null });
}
