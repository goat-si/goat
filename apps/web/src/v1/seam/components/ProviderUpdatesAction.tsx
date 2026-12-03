// GOAT 2 seam for v1 apps/web/src/components/ProviderUpdatesAction.tsx:
// Triggers the GOAT 1 parity Fleet Update modal (`UpdateEverythingDialog`).
// Fail-closed hidden across all entry points until the connected host confirms `fleet_update_check` support.
import { useEffect, useState, useSyncExternalStore } from "react";
import type { FleetUpdateCheckResult } from "../../../host/fleetUpdateRpc.ts";
import { useOptionalHostClient } from "../../../host/HostProvider.tsx";
import type { ConnectionState } from "../../../host/transport.ts";
import { useWebT } from "../../../i18n/index.ts";
import { SettingsRow } from "../../components/settings/settingsLayout";
import { CircleArrowUpIcon } from "../../components/solar";
import { Button } from "../../components/ui/button";
import { Tooltip, TooltipPopup, TooltipProvider, TooltipTrigger } from "../../components/ui/tooltip";
import { cn } from "../../lib/utils";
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
const DISCONNECTED: ConnectionState = "closed";
const CHECKING_MORE_POLL_MS = 2_500;

export function ProviderUpdatesAction({
  variant = "button",
  autoCheck = true,
  initialTab,
  defaultOpen = false,
  onOpenChange,
  className,
}: ProviderUpdatesActionProps = {}) {
  const client = useOptionalHostClient();
  const t = useWebT();

  const connection = useSyncExternalStore(
    client ? client.subscribe : NOOP_SUBSCRIBE,
    client ? () => client.getSnapshot().connection : () => DISCONNECTED,
    () => DISCONNECTED,
  );

  const [open, setOpen] = useState<boolean>(defaultOpen);
  const [snapshot, setSnapshot] = useState<FleetUpdateCheckResult | null>(null);
  const [totalCount, setTotalCount] = useState<number | null>(null);
  const [capability, setCapability] = useState<"unknown" | "supported" | "unsupported">("unknown");

  // ratchet-allow react-effect-hooks -- Probe fleet_update_check when host connection opens to gate UI fail-closed and track live badge count
  useEffect(() => {
    if (!autoCheck || !client || connection !== "open" || open) return;
    let cancelled = false;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const probe = async () => {
      const answer = await client.fleetUpdateCheck();
      if (cancelled) return;
      if (!answer.ok) {
        if (answer.unsupported) {
          setCapability("unsupported");
          setSnapshot(null);
          setTotalCount(null);
        }
        return;
      }
      setCapability("supported");
      setSnapshot(answer.value);
      const count = countFleetUpdateMachines(answer.value, {});
      if (count !== null) setTotalCount(count);
      if (answer.value.checkingMore) timer = setTimeout(() => { void probe(); }, CHECKING_MORE_POLL_MS);
    };
    void probe();
    return () => {
      cancelled = true;
      clearTimeout(timer);
    };
  }, [autoCheck, client, connection, open]);

  if (!client) {
    return null;
  }

  // Fail-closed feature gate: hide all entry points until the host confirms fleet update support
  // (unless explicitly opened via defaultOpen in a controlled test/story).
  if (capability !== "supported" && !open) {
    return null;
  }

  if (variant === "sidebar" && (totalCount === null || totalCount === 0) && !open) {
    return null;
  }

  const handleOpenChange = (nextOpen: boolean) => {
    setOpen(nextOpen);
    onOpenChange?.(nextOpen);
  };

  const label =
    variant === "sidebar"
      ? t("fleetUpdates.trigger.availableCount", { count: totalCount ?? 0 })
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
      onSnapshotChange={(nextSnapshot, counts) => {
        setCapability("supported");
        setSnapshot(nextSnapshot);
        setTotalCount(counts.total);
      }}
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
        totalCount !== null && totalCount > 0 && <TooltipProvider delay={0}><Tooltip>
          <TooltipTrigger render={<button
            type="button"
            aria-label={label}
            className={cn("inline-flex items-center justify-center outline-hidden ring-ring transition-colors focus-visible:ring-2 focus-visible:ring-inset size-10 shrink-0 rounded-lg cursor-pointer bg-sidebar-control-surface text-sidebar-foreground hover:bg-accent gap-1 text-xs font-medium tabular-nums", className)}
            onClick={() => handleOpenChange(true)}
            data-fleet-update-trigger="sidebar"
          />}>
            <CircleArrowUpIcon className="size-4" aria-hidden />
            <span aria-hidden="true">{totalCount}</span>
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
