// Thin entry shell for desktop restart coordinators and recovery banner. Defers desktopUpdates.ts
// and restart UI out of the entry and first-frame bundles (and skips the chunk fetch altogether in
// web browsers).
import type { DesktopUpdatesStore } from "../desktop/desktopUpdates.ts";
import { deferredSurface } from "../deferredSurface.ts";

interface RestartStoreProps {
  readonly store?: DesktopUpdatesStore | undefined;
}

interface RestartTimedProps {
  readonly store?: DesktopUpdatesStore | undefined;
  readonly nowMs?: () => number;
}

function hasDesktopUpdateBridge(): boolean {
  return typeof window !== "undefined" && Boolean(window.goat2Desktop?.getUpdateState);
}

const DeferredRestartActiveWorkDialog = deferredSurface<RestartStoreProps>(
  () => import("./RestartCoordinatorsImpl.tsx").then((m) => m.RestartActiveWorkDialog),
  { failed: () => null },
);

const DeferredRestartProgressOverlay = deferredSurface<RestartTimedProps>(
  () => import("./RestartCoordinatorsImpl.tsx").then((m) => m.RestartProgressOverlay),
  { failed: () => null },
);

const DeferredUpdateRecoveryBanner = deferredSurface<RestartTimedProps>(
  () => import("./RestartCoordinatorsImpl.tsx").then((m) => m.UpdateRecoveryBanner),
  { failed: () => null },
);

export const RestartActiveWorkDialog = Object.assign(
  function RestartActiveWorkDialog(props: RestartStoreProps = {}) {
    if (props.store === undefined && !hasDesktopUpdateBridge()) return null;
    return <DeferredRestartActiveWorkDialog {...props} />;
  },
  { preload: () => DeferredRestartActiveWorkDialog.preload() },
);

export const RestartProgressOverlay = Object.assign(
  function RestartProgressOverlay(props: RestartTimedProps = {}) {
    if (props.store === undefined && !hasDesktopUpdateBridge()) return null;
    return <DeferredRestartProgressOverlay {...props} />;
  },
  { preload: () => DeferredRestartProgressOverlay.preload() },
);

export const UpdateRecoveryBanner = Object.assign(
  function UpdateRecoveryBanner(props: RestartTimedProps = {}) {
    if (props.store === undefined && !hasDesktopUpdateBridge()) return null;
    return <DeferredUpdateRecoveryBanner {...props} />;
  },
  { preload: () => DeferredUpdateRecoveryBanner.preload() },
);

export const DesktopRestartCoordinator = Object.assign(
  function DesktopRestartCoordinator({ store }: RestartStoreProps = {}) {
    if (store === undefined && !hasDesktopUpdateBridge()) return null;
    return (
      <>
        <RestartActiveWorkDialog {...(store !== undefined ? { store } : {})} />
        <RestartProgressOverlay {...(store !== undefined ? { store } : {})} />
      </>
    );
  },
  {
    preload: async (): Promise<void> => {
      await Promise.all([
        DeferredRestartActiveWorkDialog.preload(),
        DeferredRestartProgressOverlay.preload(),
        DeferredUpdateRecoveryBanner.preload(),
      ]);
    },
  },
);
