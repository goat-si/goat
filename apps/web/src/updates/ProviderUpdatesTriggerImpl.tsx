// Shell-safe core of ProviderUpdatesAction (triggers the GOAT 1 parity Fleet Update modal).
// Loaded lazily via ProviderUpdatesTrigger.tsx so desktopUpdates.ts, UpdateButton.tsx,
// fleetUpdateCount.ts, and fleetUpdateProbe.ts stay out of the entry and first-frame bundles.
import { useEffect, useState, useSyncExternalStore, type ReactNode } from "react";
import { useDesktopUpdates } from "../desktop/desktopUpdates.ts";
import { createNewerHostUpdateCheck } from "../desktop/newerHostUpdateCheck.ts";
import { cacheLast } from "../lib/cacheLast.ts";
import { fleetUpdateProbe, type FleetProbeSnapshot } from "../host/fleetUpdateProbe.ts";
import { useOptionalHostClient } from "../host/HostProvider.tsx";
import { useWebT } from "../i18n/index.ts";
import { CircleArrowUpIcon } from "../components/solar";
import { Button } from "../components/ui/button";
import { cn } from "../lib/utils";
import { AutoUpdateDesktopSync } from "./AutoUpdateDesktopSync.tsx";
import { UpdateButton } from "./UpdateButton.tsx";
import type { UpdateEverythingDialogProps } from "./UpdateEverythingDialog.tsx";
import { countFleetUpdateMachines } from "./fleetUpdateCount.ts";
import { deferredSurface } from "../deferredSurface.ts";
import { DeferredLoadFailedToast } from "../DeferredLoadFailed.tsx";
import type { ProviderUpdatesActionProps, SettingsRowRenderProps } from "./ProviderUpdatesTrigger.tsx";

// Perf-R6 entry split: the Fleet Update modal is its own chunk. It does nothing while closed (its probe runs only while
// open), so it mounts on the first open and stays mounted for its close animation; pointing at or focusing a trigger
// fetches it ahead of the click. A chunk that did not load says so in a toast with a retry, while the modal is open.
const UpdateEverythingDialog = deferredSurface<UpdateEverythingDialogProps>(
  () => import("./UpdateEverythingDialog.tsx").then((m) => m.UpdateEverythingDialog),
  // Dismissing the failure closes the modal; the next open fetches the chunk again (handleOpenChange), which replaces
  // the failure with the modal (deferredSurface shows a later successful load).
  { failed: ({ open, retry, onOpenChange }) => (open ? <DeferredLoadFailedToast retry={retry} onCancel={() => onOpenChange(false)} /> : null) },
);
const prefetchDialog = () => {
  UpdateEverythingDialog.preload().catch(() => undefined);
};

const NOOP_SUBSCRIBE = () => () => {};
const EMPTY: FleetProbeSnapshot = { answer: null, latest: null, settled: null, checking: false, stopped: false, capability: "unknown", displayedCount: null };
const getEmpty = () => EMPTY;

const newerHostCheck = (appVersion: string, checkForUpdate: () => unknown) => createNewerHostUpdateCheck(appVersion, () => { void checkForUpdate(); });

export type ProviderUpdatesTriggerCoreProps = ProviderUpdatesActionProps & {
  readonly renderSettingsRow?: (props: SettingsRowRenderProps) => ReactNode;
};

export function ProviderUpdatesTriggerImpl({
  variant = "button",
  autoCheck = true,
  initialTab,
  defaultOpen = false,
  onOpenChange,
  className,
  renderSettingsRow,
}: ProviderUpdatesTriggerCoreProps = {}) {
  // The rail's trigger is always mounted: it also keeps the desktop app's updater under the host's
  // automatic-update switch, also while there is nothing to update and the trigger is hidden.
  return (
    <>
      {variant === "sidebar" ? <AutoUpdateDesktopSync /> : null}
      <ProviderUpdatesTriggerInner
        variant={variant}
        autoCheck={autoCheck}
        {...(initialTab !== undefined ? { initialTab } : {})}
        defaultOpen={defaultOpen}
        {...(onOpenChange !== undefined ? { onOpenChange } : {})}
        {...(className !== undefined ? { className } : {})}
        {...(renderSettingsRow !== undefined ? { renderSettingsRow } : {})}
      />
    </>
  );
}

const ACTIVE_APP_UPDATE_STATUSES = new Set([
  "available",
  "downloading",
  "staging",
  "ready",
  "downloaded",
  "restarting_confirm_active",
  "restarting_stopping_work",
  "restarting_swapping",
  "relaunching",
]);

function resolveTriggerLabel(
  t: ReturnType<typeof useWebT>,
  variant: NonNullable<ProviderUpdatesActionProps["variant"]>,
  totalCount: number | null,
  hostCoreStale: boolean,
): string {
  // An old host core outranks the count, and its click opens the dialog that explains and restarts it.
  if (variant === "sidebar" && hostCoreStale) return t("desktop.updates.hostCoreTitle");
  if (variant === "sidebar") {
    return totalCount ? t("fleetUpdates.trigger.availableCount", { count: totalCount }) : t("fleetUpdates.trigger.openModal");
  }
  if (variant === "machines") {
    return totalCount !== null && totalCount > 0
      ? t("fleetUpdates.trigger.machinesButtonCount", { count: totalCount })
      : t("fleetUpdates.trigger.machinesButton");
  }
  return totalCount !== null && totalCount > 0
    ? t("fleetUpdates.trigger.updateCount", { count: totalCount })
    : t("fleetUpdates.trigger.openModal");
}

function hasDesktopBridge(): boolean {
  return (
    typeof window !== "undefined" &&
    !!window.goat2Desktop?.getUpdateState &&
    !!window.goat2Desktop?.onUpdateState &&
    !!window.goat2Desktop?.checkForUpdate
  );
}

function summarizeTriggerCounts(
  shared: FleetProbeSnapshot,
  desktopState: ReturnType<typeof useDesktopUpdates>["state"],
) {
  const snapshot = shared.latest ?? shared.settled;
  const fleetCount = shared.displayedCount ?? countFleetUpdateMachines(snapshot, {}) ?? countFleetUpdateMachines(shared.settled, {});
  const appUpdate = desktopState !== null && ACTIVE_APP_UPDATE_STATUSES.has(desktopState.status);
  const hostCoreStale = !!desktopState?.hostCore;
  const totalCount = fleetCount === null && !appUpdate && !hostCoreStale ? null : (fleetCount ?? 0) + Number(appUpdate) + Number(hostCoreStale);
  return { snapshot, appUpdate, hostCoreStale, totalCount };
}

function isTriggerHidden(
  capability: FleetProbeSnapshot["capability"],
  variant: NonNullable<ProviderUpdatesActionProps["variant"]>,
  totalCount: number | null,
  open: boolean,
  bridge: boolean,
  appUpdate: boolean,
): boolean {
  // Fail-closed feature gate: hide all entry points until the host confirms fleet update support
  // (unless explicitly opened via defaultOpen in a controlled test/story).
  if (capability !== "supported" && !open && !(variant === "sidebar" && (bridge || appUpdate))) return true;
  return variant === "sidebar" && (totalCount === null || totalCount === 0) && !open && !bridge;
}

function subscribeForProbe(
  probe: ReturnType<typeof fleetUpdateProbe> | null,
  autoCheck: boolean,
  variant: NonNullable<ProviderUpdatesActionProps["variant"]>,
) {
  if (!probe) return NOOP_SUBSCRIBE;
  if (!autoCheck) return probe.subscribe;
  return variant === "sidebar" ? probe.subscribeAuto : probe.subscribeView;
}

function TriggerActionControl({
  variant,
  label,
  className,
  totalCount,
  renderSettingsRow,
  onOpen,
}: {
  readonly variant: NonNullable<ProviderUpdatesActionProps["variant"]>;
  readonly label: string;
  readonly className?: string | undefined;
  readonly totalCount: number | null;
  readonly renderSettingsRow?: ((props: SettingsRowRenderProps) => ReactNode) | undefined;
  readonly onOpen: () => void;
}) {
  const t = useWebT();
  if (variant === "settingsRow" && renderSettingsRow) {
    return renderSettingsRow({
      id: "fleet-updates",
      title: t("fleetUpdates.trigger.settingsRowTitle"),
      description: t("fleetUpdates.trigger.settingsRowDescription"),
      control: (
        <Button type="button" size="sm" variant="outline" className={cn("gap-1.5", className)}
          onClick={onOpen} onPointerEnter={prefetchDialog} onFocus={prefetchDialog} data-fleet-update-trigger="settingsRow">
          <CircleArrowUpIcon className="size-3.5" aria-hidden />
          <span>{label}</span>
        </Button>
      ),
    });
  }
  if (variant === "sidebar") {
    return (
      <UpdateButton
        fleet={{ label, count: totalCount, open: onOpen, prefetch: prefetchDialog, className }}
      />
    );
  }
  return (
    <Button type="button" size={variant === "machines" ? "xs" : "sm"} variant="outline" className={cn("gap-1.5", className)}
      onClick={onOpen} onPointerEnter={prefetchDialog} onFocus={prefetchDialog} data-fleet-update-trigger={variant}>
      <CircleArrowUpIcon className="size-3.5" aria-hidden />
      <span>{label}</span>
    </Button>
  );
}

function ProviderUpdatesTriggerInner({
  variant = "button",
  autoCheck = true,
  initialTab,
  defaultOpen = false,
  onOpenChange,
  className,
  renderSettingsRow,
}: ProviderUpdatesTriggerCoreProps = {}) {
  const client = useOptionalHostClient();
  const t = useWebT();
  const desktop = useDesktopUpdates();
  const bridge = hasDesktopBridge();

  const probe = client ? fleetUpdateProbe(client) : null;
  const shared = useSyncExternalStore(
    subscribeForProbe(probe, autoCheck, variant),
    probe ? probe.getSnapshot : getEmpty,
    getEmpty,
  );

  const [open, setOpen] = useState<boolean>(defaultOpen);
  const [dialogMounted, setDialogMounted] = useState<boolean>(defaultOpen);
  if (open && !dialogMounted) setDialogMounted(true);
  const { snapshot, appUpdate, hostCoreStale, totalCount } = summarizeTriggerCounts(shared, desktop.state);
  // The checker remembers the versions it has checked, so one is kept per app version: a new one each render would ask
  // for the same update again from the effect below.
  const [newerCheckFor] = useState(() => cacheLast(newerHostCheck));
  const checkNewer = newerCheckFor(desktop.state?.currentVersion ?? "", desktop.checkForUpdate);
  useEffect(() => {
    if (variant !== "sidebar" || !bridge) return;
    for (const row of snapshot?.appAndServers ?? []) {
      if (row.kind !== "server") continue;
      checkNewer(row.currentVersion);
      if (row.isHome || row.hostId === "local" || row.transport === "local") checkNewer(row.targetVersion);
    }
  }, [variant, bridge, snapshot, checkNewer]);

  if (!client) {
    return variant === "sidebar" ? <UpdateButton /> : null;
  }

  if (isTriggerHidden(shared.capability, variant, totalCount, open, bridge, appUpdate)) return null;

  const handleOpenChange = (nextOpen: boolean) => {
    // Fetch the modal now (again after a failed load): a later successful load replaces a failure.
    if (nextOpen) prefetchDialog();
    const status = desktop.state?.status ?? "";
    if (nextOpen && !open && variant === "sidebar" && bridge && status !== "checking" && !ACTIVE_APP_UPDATE_STATUSES.has(status)) {
      void desktop.checkForUpdate();
    }
    setOpen(nextOpen);
    onOpenChange?.(nextOpen);
  };

  return (
    <>
      <TriggerActionControl
        variant={variant}
        label={resolveTriggerLabel(t, variant, totalCount, hostCoreStale)}
        className={className}
        totalCount={totalCount}
        renderSettingsRow={renderSettingsRow}
        onOpen={() => handleOpenChange(true)}
      />
      {dialogMounted ? (
        <UpdateEverythingDialog
          open={open}
          onOpenChange={handleOpenChange}
          {...(initialTab !== undefined ? { initialTab } : {})}
          initialCheck={snapshot}
          onSnapshotChange={(_nextSnapshot, counts) => probe?.setDisplayedCount(counts.total)}
        />
      ) : null}
    </>
  );
}
