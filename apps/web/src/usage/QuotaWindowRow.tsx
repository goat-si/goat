import { useWebLocale, useWebT } from "../i18n/index.ts";
import type { TimestampFormat } from "@goat2/contracts";
import type { QuotaWindowItem } from "@goat2/usage-model";
import { Tooltip, TooltipPopup, TooltipTrigger } from "../components/ui/tooltip";
import { barColor, PaceIcon, usePaceMark } from "../components/usage/UsageLimits";
import { cn } from "../lib/utils";
import { formatUpcomingTimestamp } from "../timestampFormat";
import { asV1DriverKind, providerColorForDriver } from "./usageData";

export interface QuotaWindowRowProps {
  readonly driver: string;
  readonly item: QuotaWindowItem;
  readonly now: number;
  readonly timestampFormat: TimestampFormat;
}

export function QuotaWindowRow({
  driver,
  item,
  now,
  timestampFormat,
}: QuotaWindowRowProps) {
  const t = useWebT();
  const locale = useWebLocale();
  const resetTime = item.resetsAt === null ? NaN : Date.parse(item.resetsAt);
  const remainingMs = resetTime - now;
  const unit = (value: number, name: "day" | "hour" | "minute") =>
    new Intl.NumberFormat(locale, { style: "unit", unit: name, unitDisplay: "narrow" }).format(value);
  const minutes = Math.floor(remainingMs / 60000);
  const duration = minutes >= 1440
    ? `${unit(Math.floor(minutes / 1440), "day")} ${unit(Math.floor(minutes % 1440 / 60), "hour")}`
    : minutes >= 60
      ? `${unit(Math.floor(minutes / 60), "hour")} ${unit(minutes % 60, "minute")}`
      : unit(Math.max(0, minutes), "minute");
  const resetsIn = !Number.isFinite(resetTime) ? null
    : remainingMs <= 0 ? t("usage.quota.resetNow")
      : remainingMs < 60000 ? t("usage.quota.resetMomentarily")
        : t("usage.quota.resetIn", { duration });
  const v1Driver = asV1DriverKind(driver);
  const color = providerColorForDriver(driver) || barColor(v1Driver);
  const timeLeft = item.paceRemainingPercent;
  const [barRef, paceMark] = usePaceMark(timeLeft);
  const resetsAt = item.resetsAt
    ? formatUpcomingTimestamp(item.resetsAt, timestampFormat, now)
    : null;
  const summary = t(
    resetsIn
      ? (timeLeft === null ? "usage.quota.summaryWithReset" : "usage.quota.summaryPaceWithReset")
      : (timeLeft === null ? "usage.quota.summary" : "usage.quota.summaryPace"),
    { label: item.rawLabel, percent: item.remainingPercent, pace: timeLeft ?? 0, reset: resetsIn ?? "" },
  );

  return (
    <div
      data-usage-window-row={item.id}
      className="grid grid-cols-[minmax(5rem,max-content)_minmax(6rem,1fr)_auto] items-center gap-x-4 py-1"
    >
      <span className="whitespace-nowrap text-xs text-muted-foreground">
        {item.label}
      </span>

      <Tooltip>
        <TooltipTrigger
          delay={0}
          render={
            <div
              ref={barRef}
              role="img"
              aria-label={summary}
              tabIndex={0}
              className="relative h-5 cursor-default rounded-full outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring focus-visible:ring-offset-2 focus-visible:ring-offset-background"
            />
          }
        >
          <div className="absolute inset-0" style={paceMark?.gap}>
            <div className="absolute inset-x-0 inset-y-1.5 rounded-full bg-muted" />
            {item.remainingPercent > 0 ? (
              <div
                className="absolute inset-y-1.5 left-0 rounded-full"
                style={{ width: `${item.remainingPercent}%`, backgroundColor: color }}
              />
            ) : null}
          </div>
          {paceMark ? (
            <span
              aria-hidden
              className="absolute inset-y-0.5 w-0.5 -translate-x-1/2 rounded-full bg-foreground"
              style={paceMark.tick}
            />
          ) : null}
        </TooltipTrigger>
        <TooltipPopup side="top">
          <div className="flex flex-col gap-0.5">
            <span className="text-foreground">
              {t("providers.usage.left", { percent: item.remainingPercent })}
              {timeLeft !== null ? ` · ${t("usage.quota.pace", { percent: timeLeft })}` : ""}
            </span>
            {timeLeft !== null ? (
              <span className="text-muted-foreground">
                {t("usage.quota.paceExplanation")}
              </span>
            ) : null}
            {resetsAt ? (
              <span className="text-muted-foreground">
                {t("usage.quota.resets", { when: resetsAt })}
                {resetsIn ? ` · ${resetsIn}` : ""}
              </span>
            ) : null}
          </div>
        </TooltipPopup>
      </Tooltip>

      <span className="flex items-center justify-end gap-2 text-xs whitespace-nowrap tabular-nums">
        <span
          className={cn(
            "font-medium",
            item.exhausted ? "text-destructive-foreground" : "text-foreground",
          )}
        >
          {t("providers.usage.left", { percent: item.remainingPercent })}
        </span>
        {item.pace ? <PaceIcon pace={item.pace} /> : null}
        {resetsIn ? (
          <span className="min-w-[5.5rem] text-right text-muted-foreground">
            {resetsIn}
          </span>
        ) : null}
      </span>
    </div>
  );
}
