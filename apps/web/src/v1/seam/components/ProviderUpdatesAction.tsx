// GOAT 2 seam for v1 apps/web/src/components/ProviderUpdatesAction.tsx:
// Triggers the GOAT 1 parity Fleet Update modal (`UpdateEverythingDialog`).
// Fail-closed hidden across all entry points until the connected host confirms `fleet_update_check` support.
import { useEffect, useMemo, useState, useSyncExternalStore } from "react";
import { useDesktopUpdates } from "../../../desktop/desktopUpdates.ts";
import { createNewerHostUpdateCheck } from "../../../desktop/newerHostUpdateCheck.ts";
import { fleetUpdateProbe, type FleetProbeSnapshot } from "../../../host/fleetUpdateProbe.ts";
import { useOptionalHostClient } from "../../../host/HostProvider.tsx";
import { useWebT } from "../../../i18n/index.ts";
import { SettingsRow } from "../../components/settings/settingsLayout";
import { CircleArrowUpIcon } from "../../components/solar";
import { Button } from "../../components/ui/button";
import { Tooltip, TooltipPopup, TooltipProvider, TooltipTrigger } from "../../components/ui/tooltip";
import { cn } from "../../lib/utils";
import { AutoUpdateDesktopSync } from "../goat2/updates/AutoUpdateParts.tsx";
import { UpdateEverythingDialog } from "../goat2/updates/UpdateEverythingDialog.tsx";
import { countFleetUpdateMachines, type FleetUpdateTab } from "../goat2/updates/updateEverything.logic.ts";

export interface ProviderUpdatesActionProps {
  /** Visual variant: compact button (default), sidebar pill, Machines settings button, or About settings row. */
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
  const snapshot = shared.latest ?? shared.settled;
  const appVersion = desktop.state?.currentVersion;
  const checkForAppUpdate = desktop.checkForUpdate;
  const checkNewer = useMemo(() => createNewerHostUpdateCheck(appVersion ?? "", () => { void checkForAppUpdate(); }), [appVersion, checkForAppUpdate]);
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

  const dialog = (
    <UpdateEverythingDialog
      open={open}
      onOpenChange={handleOpenChange}
      {...(initialTab !== undefined ? { initialTab } : {})}
      initialCheck={snapshot}
      onSnapshotChange={(_nextSnapshot, counts) => probe?.setDisplayedCount(counts.total)}
    />
  );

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
            className={cn("inline-flex items-center justify-center outline-hidden ring-ring transition-colors focus-visible:ring-2 focus-visible:ring-inset relative size-[var(--chrome-control-size)] shrink-0 rounded-lg cursor-pointer bg-sidebar-control-surface text-sidebar-foreground hover:bg-accent gap-1 text-xs font-medium tabular-nums", className)}
            onClick={() => restartReady ? void desktop.installUpdate() : handleOpenChange(true)}
            data-rail-hover-target=""
            data-fleet-update-trigger="sidebar"
          />}>
            <CircleArrowUpIcon className="size-4" aria-hidden />
            {totalCount ? <span aria-hidden="true" className="absolute -right-1 -top-0.5 min-w-[13px] rounded-full bg-foreground px-0.5 text-center text-[9px] leading-[13px] text-background">{totalCount > 99 ? "99+" : totalCount}</span> : null}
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
