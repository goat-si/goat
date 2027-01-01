// Thin entry shell for desktop update banners and restart coordinators. Keeps showUpdateAppliedToast
// synchronous while deferring desktopUpdates.ts, UpdateReadyBanner, and restart UI out of the entry
// and first-frame bundles (and skipping the chunk fetch altogether in web browsers).
import type { DesktopUpdatesStore } from "../desktop/desktopUpdates.ts";
import { deferredSurface } from "../deferredSurface.ts";
import type { AppliedDesktopUpdateInfo } from "../env.d.ts";
import { webT } from "../i18n/index.ts";
import { toastManager } from "../components/ui/toast";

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

export function showUpdateAppliedToast(
  applied: AppliedDesktopUpdateInfo,
  onWhatsChanged?: () => void,
): void {
  toastManager.add({
    type: "success",
    title: webT("desktop.updates.updatedToastTitle", { version: applied.targetVersion }),
    description: webT("desktop.updates.updatedToastDescription"),
    timeout: 8_000,
    ...(onWhatsChanged
      ? {
          actionProps: {
            children: webT("desktop.updates.updatedToastAction"),
            onClick: onWhatsChanged,
          },
        }
      : {}),
  });
}

const DeferredUpdateReadyBanner = deferredSurface<RestartTimedProps>(
  () => import("./UpdateReadyBanner.tsx").then((m) => m.UpdateReadyBanner),
  { failed: () => null },
);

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

export const UpdateReadyBanner = Object.assign(
  function UpdateReadyBanner(props: RestartTimedProps = {}) {
    if (props.store === undefined && !hasDesktopUpdateBridge()) return null;
    return <DeferredUpdateReadyBanner {...props} />;
  },
  { preload: () => DeferredUpdateReadyBanner.preload() },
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
        DeferredUpdateReadyBanner.preload(),
        DeferredRestartActiveWorkDialog.preload(),
        DeferredRestartProgressOverlay.preload(),
        DeferredUpdateRecoveryBanner.preload(),
      ]);
    },
  },
);
