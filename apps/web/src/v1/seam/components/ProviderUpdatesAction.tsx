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

  if (variant === "sidebar" && totalCount === 0 && !open) {
    return null;
  }

  const handleOpenChange = (nextOpen: boolean) => {
    setOpen(nextOpen);
    onOpenChange?.(nextOpen);
  };

  const label =
    variant === "sidebar"
      ? totalCount === null ? t("fleetUpdates.trigger.openModal") : t("fleetUpdates.trigger.updateCount", { count: totalCount })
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
        <div className={cn("px-2 pb-1.5", className)} data-fleet-update-sidebar-trigger="">
          <Button
            type="button"
            size="xs"
            variant="outline"
            className="w-full justify-between gap-2 text-xs font-medium"
            onClick={() => handleOpenChange(true)}
            data-fleet-update-trigger="sidebar"
          >
            <span className="inline-flex items-center gap-1.5">
              <CircleArrowUpIcon className="size-3.5 text-update-foreground" aria-hidden />
              <span>{label}</span>
            </span>
            {totalCount !== null && <span className="inline-flex min-w-5 items-center justify-center rounded-full bg-update-surface px-1.5 py-0.25 text-[11px] font-medium tabular-nums text-update-foreground">
              {totalCount}
            </span>}
          </Button>
        </div>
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
