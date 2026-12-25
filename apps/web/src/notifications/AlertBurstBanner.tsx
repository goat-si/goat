// The offer to mute a bot or thread that alerted ten times within a minute, then the way back (alertBurst.ts). Its own chunk,
// loaded with the first offer.
import "../i18n/groups/alertBurst.ts";
import { Button } from "../components/ui/button";
import { useWebT } from "../i18n/index.ts";
import { uiDateTimeFormat } from "../uiDateTime.ts";
import { V1Boundary } from "../V1Boundary.tsx";
import { ALERT_BURST_COUNT, alertBursts, type AlertBurst } from "./alertBurst.ts";

export interface AlertBurstBannerProps {
  readonly burst: AlertBurst | null;
  readonly now: () => number;
}

export function AlertBurstBanner({ burst, now }: AlertBurstBannerProps) {
  const t = useWebT();
  if (burst === null) return null;
  const { source, mutedUntil } = burst;
  return (
    <V1Boundary style={{ display: "contents" }}>
      <div className="pointer-events-none fixed inset-x-0 top-22 z-45 flex justify-center px-4">
        <div role="status" data-alert-burst={mutedUntil === null ? "offer" : "muted"} className="pointer-events-auto flex max-w-xl items-center gap-3 rounded-xl border border-border bg-popover py-2 ps-4 pe-2 text-xs text-popover-foreground">
          <span className="min-w-0 break-words">
            {mutedUntil === null
              ? t("alertBurst.offer", { name: source.name, count: ALERT_BURST_COUNT })
              : t("alertBurst.muted", { name: source.name, time: uiDateTimeFormat({ timeStyle: "short" }).format(mutedUntil) })}
          </span>
          <span className="flex shrink-0 items-center gap-1">
            {mutedUntil === null
              ? <Button size="xs" variant="outline" data-alert-mute="" onClick={() => alertBursts.mute(source, now())}>{t("alertBurst.mute")}</Button>
              : <Button size="xs" variant="outline" data-alert-unmute="" onClick={() => alertBursts.unmute(source.key)}>{t("alertBurst.unmute")}</Button>}
            <Button size="xs" variant="ghost-muted" data-alert-dismiss="" onClick={() => alertBursts.dismiss(now())}>{t("alertBurst.dismiss")}</Button>
          </span>
        </div>
      </div>
    </V1Boundary>
  );
}
