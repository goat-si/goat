// Entry diet: restart dialogs, progress overlays and recovery banners never appear on a normal first frame.
// They load during idle preload (surfaces.shell.ts) or immediately if an active restart or recovery state arrives first.
import { useDesktopUpdates, type DesktopUpdatesStore } from "../desktop/desktopUpdates.ts";
import type { DesktopUpdateState } from "../env.d.ts";
import { DeferredLoadFailedNotice, DeferredLoadFailedToast } from "../DeferredLoadFailed.tsx";
import { deferredSurface } from "../deferredSurface.ts";

type DesktopRestartCoordinatorProps = { readonly store?: DesktopUpdatesStore };
type UpdateRecoveryBannerProps = { readonly store?: DesktopUpdatesStore; readonly nowMs?: () => number };

const LazyDesktopRestartCoordinator = deferredSurface<DesktopRestartCoordinatorProps>(
  () => import("./RestartCoordinators.tsx").then((m) => m.DesktopRestartCoordinator),
  { failed: DeferredLoadFailedToast },
);

const LazyUpdateRecoveryBanner = deferredSurface<UpdateRecoveryBannerProps>(
  () => import("./RestartCoordinators.tsx").then((m) => m.UpdateRecoveryBanner),
  { failed: ({ retry }) => <DeferredLoadFailedNotice retry={retry} /> },
);

function hasActiveRestart(state: DesktopUpdateState | null): boolean {
  return (
    state?.status === "restarting_confirm_active" ||
    state?.status === "restarting_stopping_work" ||
    state?.status === "restarting_swapping" ||
    state?.status === "relaunching"
  );
}

function hasUpdateRecovery(state: DesktopUpdateState | null): boolean {
  return (
    state !== null &&
    (state.status === "unlinked_bundle_restart_required" ||
      state.status === "error_translocated_or_readonly" ||
      Boolean(state.notAppliedVersion || state.lastInstallFailure))
  );
}

export const DeferredDesktopRestartCoordinator = Object.assign(
  function DeferredDesktopRestartCoordinator(props: DesktopRestartCoordinatorProps) {
    const desktop = useDesktopUpdates(props.store);
    return hasActiveRestart(desktop.state) ? <LazyDesktopRestartCoordinator {...props} /> : null;
  },
  { preload: LazyDesktopRestartCoordinator.preload },
);

export const DeferredUpdateRecoveryBanner = Object.assign(
  function DeferredUpdateRecoveryBanner(props: UpdateRecoveryBannerProps) {
    const desktop = useDesktopUpdates(props.store);
    return hasUpdateRecovery(desktop.state) ? <LazyUpdateRecoveryBanner {...props} /> : null;
  },
  { preload: LazyUpdateRecoveryBanner.preload },
);
