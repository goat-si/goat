// Thin entry shell for ProviderUpdatesTriggerCore. Defers desktopUpdates.ts,
// UpdateButton.tsx, fleetUpdateCount.ts, fleetUpdateProbe.ts, and AutoUpdateDesktopSync.tsx out
// of the entry and first-frame bundles while keeping the desktop rail button footprint stable.
import type { ReactNode } from "react";
import { CircleArrowUpIcon } from "../components/solar";
import { deferredSurface } from "../deferredSurface.ts";
import { useOptionalHostClient } from "../host/HostProvider.tsx";
import { useWebT } from "../i18n/index.ts";
import { cn } from "../lib/utils";
import { railFooterButton, railFooterIconSize } from "../shell/railFooter.ts";
import type { FleetUpdateTab } from "./fleetUpdateCount.ts";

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

export interface SettingsRowRenderProps {
  readonly id: string;
  readonly title: string;
  readonly description: string;
  readonly control: ReactNode;
}

type ProviderUpdatesTriggerCoreProps = ProviderUpdatesActionProps & {
  readonly renderSettingsRow?: (props: SettingsRowRenderProps) => ReactNode;
};

function hasDesktopUpdateBridge(): boolean {
  return (
    typeof window !== "undefined" &&
    !!window.goat2Desktop?.getUpdateState &&
    !!window.goat2Desktop?.onUpdateState &&
    !!window.goat2Desktop?.checkForUpdate
  );
}

function SidebarDesktopPendingTrigger({ variant = "button", className }: ProviderUpdatesTriggerCoreProps) {
  const client = useOptionalHostClient();
  const t = useWebT();
  if (!client || variant !== "sidebar" || !hasDesktopUpdateBridge()) return null;
  return (
    <button
      type="button"
      aria-label={t("fleetUpdates.trigger.openModal")}
      {...railFooterButton}
      className={cn("relative flex shrink-0 cursor-pointer items-center justify-center rounded-lg", className)}
      style={{ ...railFooterButton.style, color: "var(--goat2-muted)" }}
      data-fleet-update-trigger="sidebar"
    >
      <CircleArrowUpIcon size={railFooterIconSize} aria-hidden />
    </button>
  );
}

const DeferredProviderUpdatesTrigger = deferredSurface<ProviderUpdatesTriggerCoreProps>(
  () => import("./ProviderUpdatesTriggerImpl.tsx").then((m) => m.ProviderUpdatesTriggerImpl),
  { pending: SidebarDesktopPendingTrigger, failed: () => null },
);

export const ProviderUpdatesTriggerCore = Object.assign(
  function ProviderUpdatesTriggerCore(props: ProviderUpdatesTriggerCoreProps = {}) {
    return <DeferredProviderUpdatesTrigger {...props} />;
  },
  { preload: () => DeferredProviderUpdatesTrigger.preload() },
);
