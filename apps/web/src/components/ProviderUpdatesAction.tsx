// GOAT 2 seam for v1 apps/web/src/components/ProviderUpdatesAction.tsx:
// Triggers the GOAT 1 parity Fleet Update modal (`UpdateEverythingDialog`).
// Fail-closed hidden across all entry points until the connected host confirms `fleet_update_check` support.
import { useEffect, useState, useSyncExternalStore } from "react";
import { useDesktopUpdates } from "../desktop/desktopUpdates.ts";
import { createNewerHostUpdateCheck } from "../desktop/newerHostUpdateCheck.ts";
import { cacheLast } from "../lib/cacheLast.ts";
import { fleetUpdateProbe, type FleetProbeSnapshot } from "../host/fleetUpdateProbe.ts";
import { useOptionalHostClient } from "../host/HostProvider.tsx";
import { useWebT } from "../i18n/index.ts";
import { SettingsRow } from "./settings/settingsLayout";
import { CircleArrowUpIcon } from "./solar";
import { Button } from "./ui/button";
import { Tooltip, TooltipPopup, TooltipProvider, TooltipTrigger } from "./ui/tooltip";
import { cn } from "../lib/utils";
import { railCountStyle, railFooterButton, railFooterIconSize, wideRailCountStyle } from "../shell/railFooter.ts";
import { AutoUpdateDesktopSync } from "../updates/AutoUpdateParts.tsx";
import type { UpdateEverythingDialogProps } from "../updates/UpdateEverythingDialog.tsx";
import { countFleetUpdateMachines, type FleetUpdateTab } from "../updates/updateEverything.logic.ts";
import { deferredSurface } from "../deferredSurface.ts";
import { DeferredLoadFailedToast } from "../DeferredLoadFailed.tsx";

// Perf-R6 entry split: the Fleet Update modal is its own chunk. It does nothing while closed (its probe runs only while
// open), so it mounts on the first open and stays mounted for its close animation; pointing at or focusing a trigger
// fetches it ahead of the click. A chunk that did not load says so in a toast with a retry, while the modal is open.
const UpdateEverythingDialog = deferredSurface<UpdateEverythingDialogProps>(
  () => import("../updates/UpdateEverythingDialog.tsx").then((m) => m.UpdateEverythingDialog),
  // Dismissing the failure closes the modal; the next open fetches the chunk again (handleOpenChange), which replaces
  // the failure with the modal (deferredSurface shows a later successful load).
  { failed: ({ open, retry, onOpenChange }) => (open ? <DeferredLoadFailedToast retry={retry} onCancel={() => onOpenChange(false)} /> : null) },
);
const prefetchDialog = () => {
  UpdateEverythingDialog.preload().catch(() => undefined);
};

export interface ProviderUpdatesActionProps {
  /** Visual variant: compact button (default), rail icon, Machines settings button, or About settings row. */
  readonly variant?: "button" | "sidebar" | "machines" | "settingsRow";
  /** When true (default), probes `fleet_update_check` whenever the host connection opens to confirm capability and populate counts. */
  readonly autoCheck?: boolean;
  /** Optional initial tab when opening the modal. */
  readonly initialTab?: FleetUpdateTab;
  /** Optional initial open state (primarily for tests/stories). */
  readonly defaultOpen?: boolean;
  readonly onOpenChange?: (open: boolean) => void;
  readonly className?: string;
}

const NOOP_SUBSCRIBE = () => () => {};
const EMPTY: FleetProbeSnapshot = { answer: null, latest: null, settled: null, checking: false, stopped: false, capability: "unknown", displayedCount: null };
const getEmpty = () => EMPTY;

export function ProviderUpdatesAction(props: ProviderUpdatesActionProps = {}) {
  // The rail's trigger is always mounted: it also keeps the desktop app's updater under the host's
  // automatic-update switch, also while there is nothing to update and the trigger is hidden.
  return (
    <>
      {props.variant === "sidebar" ? <AutoUpdateDesktopSync /> : null}
      <ProviderUpdatesTrigger {...props} />
    </>
  );
}

const newerHostCheck = (appVersion: string, checkForUpdate: () => unknown) => createNewerHostUpdateCheck(appVersion, () => { void checkForUpdate(); });

function ProviderUpdatesTrigger({
  variant = "button",
  autoCheck = true,
  initialTab,
  defaultOpen = false,
  onOpenChange,
  className,
}: ProviderUpdatesActionProps = {}) {
  const client = useOptionalHostClient();
  const t = useWebT();
  const desktop = useDesktopUpdates();
  const bridge = typeof window !== "undefined" && !!window.goat2Desktop?.getUpdateState && !!window.goat2Desktop?.onUpdateState && !!window.goat2Desktop?.checkForUpdate;

  const probe = client ? fleetUpdateProbe(client) : null;
  const shared = useSyncExternalStore(
    probe ? (autoCheck ? (variant === "sidebar" ? probe.subscribeAuto : probe.subscribeView) : probe.subscribe) : NOOP_SUBSCRIBE,
    probe ? probe.getSnapshot : getEmpty,
    getEmpty,
  );

  const [open, setOpen] = useState<boolean>(defaultOpen);
  const [dialogMounted, setDialogMounted] = useState<boolean>(defaultOpen);
  if (open && !dialogMounted) setDialogMounted(true);
  const snapshot = shared.latest ?? shared.settled;
  const appVersion = desktop.state?.currentVersion;
  const checkForAppUpdate = desktop.checkForUpdate;
  // The checker remembers the versions it has checked, so one is kept per app version: a new one each render would ask
  // for the same update again from the effect below.
  const [newerCheckFor] = useState(() => cacheLast(newerHostCheck));
  const checkNewer = newerCheckFor(appVersion ?? "", checkForAppUpdate);
  useEffect(() => {
    if (variant !== "sidebar" || !bridge) return;
    for (const row of snapshot?.appAndServers ?? []) {
      if (row.kind !== "server") continue;
      checkNewer(row.currentVersion);
      if (row.isHome || row.hostId === "local" || row.transport === "local") checkNewer(row.targetVersion);
    }
  }, [variant, bridge, snapshot, checkNewer]);
  const fleetCount = shared.displayedCount ?? countFleetUpdateMachines(snapshot, {}) ?? countFleetUpdateMachines(shared.settled, {});
  const appUpdate =
    desktop.state !== null &&
    ["available", "downloading", "staging", "ready", "downloaded", "restarting_confirm_active", "restarting_stopping_work", "restarting_swapping", "relaunching"].includes(desktop.state.status);
  const totalCount = fleetCount === null && !appUpdate ? null : (fleetCount ?? 0) + (appUpdate ? 1 : 0);
  const capability = shared.capability;

  if (!client) {
    return null;
  }

  // Fail-closed feature gate: hide all entry points until the host confirms fleet update support
  // (unless explicitly opened via defaultOpen in a controlled test/story).
  if (capability !== "supported" && !open && !(variant === "sidebar" && bridge)) {
    return null;
  }

  if (variant === "sidebar" && (totalCount === null || totalCount === 0) && !open && !bridge) {
    return null;
  }

  const handleOpenChange = (nextOpen: boolean) => {
    // Fetch the modal now (again after a failed load): a later successful load replaces a failure.
    if (nextOpen) prefetchDialog();
    if (nextOpen && !open && variant === "sidebar" && bridge && !["available", "downloading", "staging", "ready", "downloaded", "checking", "restarting_confirm_active", "restarting_stopping_work", "restarting_swapping", "relaunching"].includes(desktop.state?.status ?? "")) {
      void desktop.checkForUpdate();
    }
    setOpen(nextOpen);
    onOpenChange?.(nextOpen);
  };

  const restartReady = variant === "sidebar" && desktop.state?.status === "ready" && desktop.state.preStaged === true &&
    !desktop.state.pendingRestartReason && !desktop.state.errorContext;
  const label = restartReady ? t("desktop.updates.installAction") :
    variant === "sidebar"
      ? totalCount ? t("fleetUpdates.trigger.availableCount", { count: totalCount }) : t("fleetUpdates.trigger.openModal")
      : variant === "machines"
        ? totalCount !== null && totalCount > 0
          ? t("fleetUpdates.trigger.machinesButtonCount", { count: totalCount })
          : t("fleetUpdates.trigger.machinesButton")
        : totalCount !== null && totalCount > 0
          ? t("fleetUpdates.trigger.updateCount", { count: totalCount })
          : t("fleetUpdates.trigger.openModal");

  const dialog = dialogMounted ? (
    <UpdateEverythingDialog
      open={open}
      onOpenChange={handleOpenChange}
      {...(initialTab !== undefined ? { initialTab } : {})}
      initialCheck={snapshot}
      onSnapshotChange={(_nextSnapshot, counts) => probe?.setDisplayedCount(counts.total)}
    />
  ) : null;

  if (variant === "settingsRow") {
    return (
      <>
        <SettingsRow
          id="fleet-updates"
          title={t("fleetUpdates.trigger.settingsRowTitle")}
          description={t("fleetUpdates.trigger.settingsRowDescription")}
          control={
            <Button
              type="button"
              size="sm"
              variant="outline"
              className={cn("gap-1.5", className)}
              onClick={() => handleOpenChange(true)}
              onPointerEnter={prefetchDialog}
              onFocus={prefetchDialog}
              data-fleet-update-trigger="settingsRow"
            >
              <CircleArrowUpIcon className="size-3.5" aria-hidden />
              <span>{label}</span>
            </Button>
          }
        />
        {dialog}
      </>
    );
  }

  return (
    <>
      {variant === "sidebar" ? (
        <TooltipProvider delay={0}><Tooltip>
          <TooltipTrigger render={<button
            type="button"
            aria-label={label}
            {...railFooterButton}
            className={cn("relative flex shrink-0 cursor-pointer items-center justify-center rounded-lg text-[var(--goat2-muted)]", className)}
            onClick={() => restartReady ? void desktop.installUpdate() : handleOpenChange(true)}
            onPointerEnter={prefetchDialog}
            onFocus={prefetchDialog}
            data-fleet-update-trigger="sidebar"
          />}>
            <CircleArrowUpIcon size={railFooterIconSize} aria-hidden />
            {totalCount ? (
              <span
                aria-hidden
                className="absolute flex items-center justify-center rounded-full bg-[var(--goat2-status-info)] px-0.5 leading-none font-medium text-[var(--goat2-primary-ink)] tabular-nums"
                style={totalCount > 9 ? wideRailCountStyle : railCountStyle}
              >
                {totalCount > 99 ? "99+" : totalCount}
              </span>
            ) : null}
          </TooltipTrigger>
          <TooltipPopup side="right">{label}</TooltipPopup>
        </Tooltip></TooltipProvider>
      ) : (
        <Button
          type="button"
          size={variant === "machines" ? "xs" : "sm"}
          variant="outline"
          className={cn("gap-1.5", className)}
          onClick={() => handleOpenChange(true)}
          onPointerEnter={prefetchDialog}
          onFocus={prefetchDialog}
          data-fleet-update-trigger={variant}
        >
          <CircleArrowUpIcon className="size-3.5" aria-hidden />
          <span>{label}</span>
        </Button>
      )}
      {dialog}
    </>
  );
}
