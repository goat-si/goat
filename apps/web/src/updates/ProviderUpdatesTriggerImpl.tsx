// Shell-safe core of ProviderUpdatesAction (triggers the GOAT 1 parity Fleet Update modal).
// Loaded lazily via ProviderUpdatesTrigger.tsx so desktopUpdates.ts, updateEverything.logic.ts,
// and fleetUpdateProbe.ts stay out of the entry and first-frame bundles.
import { useEffect, useState, useSyncExternalStore, type ReactNode } from "react";
import { useDesktopUpdates } from "../desktop/desktopUpdates.ts";
import { createNewerHostUpdateCheck } from "../desktop/newerHostUpdateCheck.ts";
import { cacheLast } from "../lib/cacheLast.ts";
import { fleetUpdateProbe, type FleetProbeSnapshot } from "../host/fleetUpdateProbe.ts";
import { useOptionalHostClient } from "../host/HostProvider.tsx";
import { useWebT } from "../i18n/index.ts";
import { CircleArrowUpIcon } from "../components/solar";
import { Button } from "../components/ui/button";
import { Tooltip, TooltipPopup, TooltipProvider, TooltipTrigger } from "../components/ui/tooltip";
import { cn } from "../lib/utils";
import { railFooterButton, railFooterIconSize } from "../shell/railFooter.ts";
import { AutoUpdateDesktopSync } from "./AutoUpdateDesktopSync.tsx";
import type { UpdateEverythingDialogProps } from "./UpdateEverythingDialog.tsx";
import { countFleetUpdateMachines } from "./updateEverything.logic.ts";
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
  restartReady: boolean,
  hostCoreStale: boolean,
): string {
  if (restartReady) return t("desktop.updates.installAction");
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

function SidebarUpdateTriggerButton({
  label,
  className,
  totalCount,
  onClick,
}: {
  readonly label: string;
  readonly className?: string | undefined;
  readonly totalCount: number | null;
  readonly onClick: () => void;
}) {
  return (
    <TooltipProvider delay={0}><Tooltip>
      <TooltipTrigger render={<button
        type="button"
        aria-label={label}
        {...railFooterButton}
        className={cn("relative flex shrink-0 cursor-pointer items-center justify-center rounded-lg", className)}
        style={{ ...railFooterButton.style, color: "var(--goat2-muted)" }}
        onClick={onClick}
        onPointerEnter={prefetchDialog}
        onFocus={prefetchDialog}
        data-fleet-update-trigger="sidebar"
      />}>
        <CircleArrowUpIcon size={railFooterIconSize} aria-hidden />
        {totalCount ? (
          <span
            aria-hidden
            data-rail-count={totalCount > 9 ? "wide" : ""}
            style={{ backgroundColor: "var(--goat2-status-info)", color: "var(--goat2-primary-ink)" }}
          >
            {totalCount > 99 ? "99+" : totalCount}
          </span>
        ) : null}
      </TooltipTrigger>
      <TooltipPopup side="right">{label}</TooltipPopup>
    </Tooltip></TooltipProvider>
  );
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
  variant: NonNullable<ProviderUpdatesActionProps["variant"]>,
) {
  const snapshot = shared.latest ?? shared.settled;
  const fleetCount = shared.displayedCount ?? countFleetUpdateMachines(snapshot, {}) ?? countFleetUpdateMachines(shared.settled, {});
  const appUpdate = desktopState !== null && ACTIVE_APP_UPDATE_STATUSES.has(desktopState.status);
  const hostCoreStale = !!desktopState?.hostCore;
  const totalCount = fleetCount === null && !appUpdate && !hostCoreStale ? null : (fleetCount ?? 0) + Number(appUpdate) + Number(hostCoreStale);
  const restartReady =
    variant === "sidebar" &&
    desktopState?.status === "ready" &&
    desktopState.preStaged === true &&
    !desktopState.pendingRestartReason &&
    !desktopState.errorContext &&
    !hostCoreStale;
  return { snapshot, hostCoreStale, totalCount, restartReady };
}

function isTriggerHidden(
  hasClient: boolean,
  capability: FleetProbeSnapshot["capability"],
  variant: NonNullable<ProviderUpdatesActionProps["variant"]>,
  totalCount: number | null,
  open: boolean,
  bridge: boolean,
): boolean {
  if (!hasClient) return true;
  // Fail-closed feature gate: hide all entry points until the host confirms fleet update support
  // (unless explicitly opened via defaultOpen in a controlled test/story).
  if (capability !== "supported" && !open && !(variant === "sidebar" && bridge)) return true;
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
  restartReady,
  renderSettingsRow,
  onOpen,
  onInstall,
}: {
  readonly variant: NonNullable<ProviderUpdatesActionProps["variant"]>;
  readonly label: string;
  readonly className?: string | undefined;
  readonly totalCount: number | null;
  readonly restartReady: boolean;
  readonly renderSettingsRow?: ((props: SettingsRowRenderProps) => ReactNode) | undefined;
  readonly onOpen: () => void;
  readonly onInstall: () => void;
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
      <SidebarUpdateTriggerButton
        label={label}
        className={className}
        totalCount={totalCount}
        onClick={() => (restartReady ? onInstall() : onOpen())}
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
  const { snapshot, hostCoreStale, totalCount, restartReady } = summarizeTriggerCounts(shared, desktop.state, variant);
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

  if (isTriggerHidden(Boolean(client), shared.capability, variant, totalCount, open, bridge)) return null;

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
        label={resolveTriggerLabel(t, variant, totalCount, restartReady, hostCoreStale)}
        className={className}
        totalCount={totalCount}
        restartReady={restartReady}
        renderSettingsRow={renderSettingsRow}
        onOpen={() => handleOpenChange(true)}
        onInstall={() => { void desktop.installUpdate(); }}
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
