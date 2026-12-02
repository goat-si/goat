// GOAT 2 seam for v1 apps/web/src/components/ProviderUpdatesAction.tsx:
// Triggers the GOAT 1 parity Fleet Update modal (`UpdateEverythingDialog`).
import { useEffect, useState } from "react";
import type { FleetUpdateCheckResult } from "../../../host/fleetUpdateRpc.ts";
import { useOptionalHostClient } from "../../../host/HostProvider.tsx";
import { useWebT } from "../../../i18n/index.ts";
import { CircleArrowUpIcon } from "../../components/solar";
import { Button } from "../../components/ui/button";
import { cn } from "../../lib/utils";
import { UpdateEverythingDialog } from "../goat2/updates/UpdateEverythingDialog.tsx";
import { countFleetUpdateTabs, type FleetUpdateTab } from "../goat2/updates/updateEverything.logic.ts";

export interface ProviderUpdatesActionProps {
  /** Visual variant: compact button (default), sidebar pill, or Machines settings action. */
  readonly variant?: "button" | "sidebar" | "machines";
  /** When true, runs a quiet `fleet_update_check` on mount to populate the live update count. */
  readonly autoCheck?: boolean;
  /** Optional initial tab when opening the modal. */
  readonly initialTab?: FleetUpdateTab;
  /** Optional initial open state (primarily for tests/stories). */
  readonly defaultOpen?: boolean;
  readonly onOpenChange?: (open: boolean) => void;
  readonly className?: string;
}

export function ProviderUpdatesAction({
  variant = "button",
  autoCheck = false,
  initialTab,
  defaultOpen = false,
  onOpenChange,
  className,
}: ProviderUpdatesActionProps = {}) {
  const client = useOptionalHostClient();
  const t = useWebT();

  const [open, setOpen] = useState<boolean>(defaultOpen);
  const [snapshot, setSnapshot] = useState<FleetUpdateCheckResult | null>(null);
  const [totalCount, setTotalCount] = useState<number>(0);
  const [unsupported, setUnsupported] = useState<boolean>(false);

  // ratchet-allow react-effect-hooks -- Run a quiet initial fleet_update_check when autoCheck is enabled
  useEffect(() => {
    if (!autoCheck || !client) return;
    if (client.getSnapshot().connection !== "open") return;
    let cancelled = false;
    void client.fleetUpdateCheck().then((answer) => {
      if (cancelled) return;
      if (!answer.ok) {
        if (answer.unsupported) {
          setUnsupported(true);
        }
        return;
      }
      setUnsupported(false);
      setSnapshot(answer.value);
      setTotalCount(countFleetUpdateTabs(answer.value, {}).total);
    });
    return () => {
      cancelled = true;
    };
  }, [autoCheck, client]);

  if (!client) {
    return null;
  }

  if (variant === "sidebar" && (unsupported || (totalCount === 0 && !open))) {
    return null;
  }

  const handleOpenChange = (nextOpen: boolean) => {
    setOpen(nextOpen);
    onOpenChange?.(nextOpen);
  };

  const label =
    variant === "sidebar"
      ? t("fleetUpdates.trigger.updateCount", { count: totalCount })
      : variant === "machines"
        ? totalCount > 0
          ? t("fleetUpdates.trigger.machinesButtonCount", { count: totalCount })
          : t("fleetUpdates.trigger.machinesButton")
        : totalCount > 0
          ? t("fleetUpdates.trigger.updateCount", { count: totalCount })
          : t("fleetUpdates.trigger.openModal");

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
            <span className="inline-flex min-w-5 items-center justify-center rounded-full bg-update-surface px-1.5 py-0.25 text-[11px] font-medium tabular-nums text-update-foreground">
              {totalCount}
            </span>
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

      <UpdateEverythingDialog
        open={open}
        onOpenChange={handleOpenChange}
        {...(initialTab !== undefined ? { initialTab } : {})}
        initialCheck={snapshot}
        onSnapshotChange={(nextSnapshot, counts) => {
          setSnapshot(nextSnapshot);
          setTotalCount(counts.total);
        }}
      />
    </>
  );
}
