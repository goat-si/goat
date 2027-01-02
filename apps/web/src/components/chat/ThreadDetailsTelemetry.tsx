// Keep quota and host rings monochrome until a warning or critical threshold is crossed.
import { Link } from "~/npm-shims/tanstack-react-router.tsx";
import { useGT } from "gt-react";

import { useWebLocale, useWebT, type WebTranslationKey, type WebTranslationVars } from "../../i18n/index.ts";
import type { ServerProviderEntry } from "@goat2/contracts-rs";
import { ThreadDetailsSection } from "./ThreadDetailsSection";
import { Tooltip, TooltipPopup, TooltipProvider, TooltipTrigger } from "../ui/tooltip";
import { localizeUsageWindowLabel } from "../../usageWindowLabel.ts";
import { formatBytes } from "../../lib/formatBytes";
import { cn } from "../../lib/utils";
import { type LoadTone, kindTone, machineSample, useFleetLoad } from "../../hostLoad";
import { buildStatusBarUsageModel } from "../../usage/statusBarUsageModel.ts";
import { StatusBarUsageAccountsList } from "../../usage/StatusBarUsagePopover.tsx";

export interface QuotaWindowMetric {
  readonly id: string;
  readonly label: string;
  readonly shortLabel: string;
  readonly remaining: number;
  readonly resetsAt?: string | null;
  readonly resetsIn?: string | null;
}

export interface HostLoadMetric {
  readonly id: "cpu" | "memory" | "disk";
  readonly label: string;
  readonly value: string;
  readonly percent: number;
  readonly tone: LoadTone;
}

type Translate = (key: WebTranslationKey, vars?: WebTranslationVars) => string;

export function formatLocalizedResetIn(
  resetsAt: string | null | undefined,
  now: number,
  locale: string,
  t: Translate,
): string | null {
  if (!resetsAt) return null;
  const resetTime = Date.parse(resetsAt);
  if (!Number.isFinite(resetTime)) return null;
  const remainingMs = resetTime - now;
  if (remainingMs <= 0) return t("usage.quota.resetNow");
  if (remainingMs < 60_000) return t("usage.quota.resetMomentarily");
  const unit = (value: number, name: "day" | "hour" | "minute") =>
    new Intl.NumberFormat(locale, { style: "unit", unit: name, unitDisplay: "narrow" }).format(value);
  const minutes = Math.floor(remainingMs / 60_000);
  const duration =
    minutes >= 1440
      ? `${unit(Math.floor(minutes / 1440), "day")} ${unit(Math.floor((minutes % 1440) / 60), "hour")}`
      : minutes >= 60
        ? `${unit(Math.floor(minutes / 60), "hour")} ${unit(minutes % 60, "minute")}`
        : unit(Math.max(0, minutes), "minute");
  return t("usage.quota.resetIn", { duration });
}

export function shortQuotaWindowLabel(label: string): string {
  const parts = label.split("·");
  const raw = (parts[parts.length - 1] ?? label).trim();
  const mins = raw.match(/\b(\d+)\s*-?\s*(?:min(?:ute)?s?|m)\b/i);
  if (mins?.[1]) return `${mins[1]}m`;
  const hours = raw.match(/\b(\d+)\s*-?\s*h(?:our)?s?\b/i);
  if (hours?.[1]) return `${hours[1]}h`;
  const days = raw.match(/\b(\d+)\s*-?\s*d(?:ay)?s?\b/i);
  if (days?.[1]) return `${days[1]}d`;
  const weeks = raw.match(/\b(\d+)\s*-?\s*w(?:eek)?s?\b/i);
  if (weeks?.[1]) return `${weeks[1]}w`;
  const months = raw.match(/\b(\d+)\s*-?\s*mo(?:nth)?s?\b/i);
  if (months?.[1]) return `${months[1]}mo`;
  if (/\bweekly\b/i.test(raw)) return "7d";
  if (/\bdaily\b/i.test(raw)) return "1d";
  if (/\bmonthly\b/i.test(raw)) return "1mo";
  return raw.slice(0, 4);
}

/** Truncate the model group independently so the quota cadence stays visible. */
export function splitQuotaWindowLabel(label: string): {
  readonly prefix: string;
  readonly suffix: string | null;
} {
  const separatorIndex = label.lastIndexOf("·");
  if (separatorIndex === -1) return { prefix: label, suffix: null };
  const prefix = label.slice(0, separatorIndex).trim();
  const suffix = label.slice(separatorIndex + 1).trim();
  if (!prefix || !suffix) return { prefix: label, suffix: null };
  return { prefix, suffix };
}

export function clampPercent(value: number): number {
  if (!Number.isFinite(value)) return 0;
  return Math.max(0, Math.min(100, Math.round(value)));
}

export function quotaTone(remainingPercent: number): LoadTone {
  const clamped = clampPercent(remainingPercent);
  if (clamped <= 10) return "critical";
  if (clamped <= 20) return "elevated";
  return null;
}

export function pickTightestQuotaWindow(windows: readonly QuotaWindowMetric[]): QuotaWindowMetric | null {
  let tightest: QuotaWindowMetric | null = null;
  let tightestValue = Infinity;
  for (const window of windows) {
    if (!Number.isFinite(window.remaining)) continue;
    const clamped = clampPercent(window.remaining);
    if (tightest === null || clamped < tightestValue) {
      tightest = window;
      tightestValue = clamped;
    }
  }
  return tightest ?? windows[0] ?? null;
}

function toneTextClass(tone: LoadTone): string {
  if (tone === "critical") return "text-destructive-foreground";
  if (tone === "elevated") return "text-warning-foreground";
  return "text-foreground";
}

function toneRingClass(tone: LoadTone): string {
  if (tone === "critical") return "text-destructive";
  if (tone === "elevated") return "text-warning";
  return "text-(--fg-muted)";
}

function toneBarClass(tone: LoadTone): string {
  if (tone === "critical") return "bg-destructive";
  if (tone === "elevated") return "bg-warning";
  return "bg-(--fg-muted)";
}

function worstStrainedMetric(metrics: readonly HostLoadMetric[]): HostLoadMetric | null {
  let worst: HostLoadMetric | null = null;
  const rank = (tone: LoadTone) => (tone === "critical" ? 2 : tone === "elevated" ? 1 : 0);
  for (const metric of metrics) {
    const r = rank(metric.tone);
    if (r === 0) continue;
    if (worst === null || r > rank(worst.tone) || (r === rank(worst.tone) && metric.percent > worst.percent)) {
      worst = metric;
    }
  }
  return worst;
}

function MicroRing({ percent, tone, size = 14 }: { readonly percent: number; readonly tone: LoadTone; readonly size?: number }) {
  const strokeWidth = 1.5;
  const radius = (size - strokeWidth) / 2;
  const circumference = 2 * Math.PI * radius;
  const clamped = clampPercent(percent);
  const dashOffset = circumference * (1 - clamped / 100);
  return (
    <svg
      aria-hidden="true"
      width={size}
      height={size}
      viewBox={`0 0 ${size} ${size}`}
      className={cn("shrink-0 -rotate-90", toneRingClass(tone))}
    >
      <circle
        cx={size / 2}
        cy={size / 2}
        r={radius}
        fill="none"
        stroke="currentColor"
        strokeOpacity={0.18}
        strokeWidth={strokeWidth}
      />
      <circle
        cx={size / 2}
        cy={size / 2}
        r={radius}
        fill="none"
        stroke="currentColor"
        strokeWidth={strokeWidth}
        strokeLinecap="round"
        strokeDasharray={circumference}
        strokeDashoffset={dashOffset}
      />
    </svg>
  );
}

/** Reads live CPU, Memory, and Disk metrics for a thread's host (`nodeId === null` for local). */
export function useMachineLoadMetrics(nodeId: string | null, enabled = true): readonly HostLoadMetric[] | null {
  const gt = useGT();
  const t = useWebT();
  const { snapshot, connected } = useFleetLoad(enabled);
  if (!enabled) return null;
  const sample = machineSample(snapshot, connected, nodeId);
  if (sample === null) return null;
  const memoryTotal = sample.memoryTotalBytes;
  const memoryUsed = sample.memoryUsedBytes;
  const diskTotal = sample.disk.totalBytes;
  const diskAvailable = sample.disk.availableBytes;
  const cpuPct = clampPercent(sample.cpuPercent);
  const hasMemory = Number.isFinite(memoryTotal) && memoryTotal > 0 && Number.isFinite(memoryUsed) && memoryUsed >= 0;
  const hasDisk = Number.isFinite(diskTotal) && diskTotal > 0 && Number.isFinite(diskAvailable) && diskAvailable >= 0;
  return [
    {
      id: "cpu",
      label: t("thread.machineLoad.cpu"),
      value: `${cpuPct}%`,
      percent: cpuPct,
      tone: kindTone(sample, "cpu"),
    },
    ...(hasMemory
      ? [
          {
            id: "memory" as const,
            label: gt("Memory", { $context: "machine load row label" }),
            value: `${formatBytes(memoryUsed)} / ${formatBytes(memoryTotal)}`,
            percent: clampPercent((memoryUsed / memoryTotal) * 100),
            tone: kindTone(sample, "memory"),
          },
        ]
      : []),
    ...(hasDisk
      ? [
          {
            id: "disk" as const,
            label: t("thread.machineLoad.disk"),
            value: t("thread.machineLoad.diskFree", { free: formatBytes(diskAvailable) }),
            percent: clampPercent(((diskTotal - diskAvailable) / diskTotal) * 100),
            tone: kindTone(sample, "disk"),
          },
        ]
      : []),
  ];
}

function BreakdownBar({ percent, tone }: { readonly percent: number; readonly tone: LoadTone }) {
  return (
    <div className="mt-1 h-1 w-full overflow-hidden rounded-full bg-foreground/10">
      <div className={cn("h-full rounded-full", toneBarClass(tone))} style={{ width: `${clampPercent(percent)}%` }} />
    </div>
  );
}

const POPOVER_CLASS =
  "block w-[320px] max-w-[calc(100vw-24px)] [&>[data-slot=tooltip-viewport]]:w-full [&>[data-slot=tooltip-viewport]]:min-w-0";

export function QuotaTelemetryCapsule({
  windows,
  shown = null,
  accountLabel = null,
  savedAccountEntries = null,
  now = Date.now(),
}: {
  readonly windows: readonly QuotaWindowMetric[];
  /** The window the capsule names; the tightest one when not given. */
  readonly shown?: QuotaWindowMetric | null;
  readonly accountLabel?: string | null;
  /** All saved local provider entries; when present with multiple accounts or extra windows,
   *  the status-bar usage popover renders every limit window of every saved account (Spec L4-P2-04). */
  readonly savedAccountEntries?: ReadonlyArray<ServerProviderEntry> | null;
  readonly now?: number;
}) {
  const gt = useGT();
  const t = useWebT();
  const locale = useWebLocale();
  const tightest = shown ?? pickTightestQuotaWindow(windows);
  if (tightest === null) return null;
  const tightestPct = clampPercent(tightest.remaining);
  const tone = quotaTone(tightestPct);
  const summary = windows
    .map((w) => `${localizeUsageWindowLabel(w.label, locale)}: ${t("providers.usage.left", { percent: clampPercent(w.remaining) })}`)
    .join(", ");
  const trimmedAccount = typeof accountLabel === "string" && accountLabel.trim().length > 0 ? accountLabel.trim() : null;
  const allAccountsModel = savedAccountEntries ? buildStatusBarUsageModel(savedAccountEntries, now) : null;
  const showAllSavedAccounts =
    allAccountsModel !== null &&
    (allAccountsModel.totalAccounts > 1 || allAccountsModel.totalWindows > windows.length || allAccountsModel.probingCount > 0);
  return (
    <Tooltip>
      <TooltipTrigger
        delay={0}
        render={
          <Link
            to="/usage"
            data-telemetry-quota=""
            aria-label={`${gt("Usage limits")}${trimmedAccount ? ` (${trimmedAccount})` : ""}: ${summary}`}
            className="inline-flex min-w-0 items-center gap-1.5 rounded-lg bg-(--surface-code-well) px-2 py-1 text-xs transition-[background-color,color] duration-90 ease-out hover:duration-0 hover:bg-(--surface-row-hover) focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
          />
        }
      >
        <MicroRing percent={tightestPct} tone={tone} />
        <span className={cn("shrink-0 whitespace-nowrap font-mono font-medium tabular-nums", toneTextClass(tone))}>
          {tightestPct}%
        </span>
        <span className="truncate text-muted-foreground">{tightest.shortLabel}</span>
      </TooltipTrigger>
      <TooltipPopup side="bottom" align="start" className={POPOVER_CLASS}>
        <div className="w-full space-y-2 px-1 py-1 text-left" data-telemetry-quota-popover="">
          <div className="flex items-baseline justify-between gap-2">
            <div className="shrink-0 font-medium text-muted-foreground text-xs">{gt("Usage limits")}</div>
            {trimmedAccount ? (
              <div
                className="min-w-0 truncate text-right text-xs text-muted-foreground"
                data-telemetry-quota-account=""
              >
                {trimmedAccount}
              </div>
            ) : null}
          </div>
          {windows.map((window) => {
            const pct = clampPercent(window.remaining);
            const windowTone = quotaTone(pct);
            const resetLabel = window.resetsIn ?? formatLocalizedResetIn(window.resetsAt, now, locale, t);
            const { prefix, suffix } = splitQuotaWindowLabel(localizeUsageWindowLabel(window.label, locale));
            return (
              <div key={window.id} className="w-full">
                <div className="flex items-center justify-between gap-2 text-xs">
                  {suffix ? (
                    <span className="flex min-w-0 flex-1 items-baseline text-popover-foreground">
                      <span className="min-w-0 truncate">{prefix}</span>
                      <span className="shrink-0 whitespace-pre text-muted-foreground">{" · "}</span>
                      <span
                        className="shrink-0 whitespace-nowrap font-medium text-popover-foreground"
                        data-telemetry-quota-window-suffix=""
                      >
                        {suffix}
                      </span>
                    </span>
                  ) : (
                    <span className="min-w-0 truncate text-popover-foreground">
                      {prefix}
                    </span>
                  )}
                  <span className={cn("shrink-0 whitespace-nowrap font-mono font-medium tabular-nums", toneTextClass(windowTone))}>
                    {t("providers.usage.left", { percent: pct })}
                  </span>
                </div>
                <BreakdownBar percent={pct} tone={windowTone} />
                {resetLabel ? (
                  <div className="mt-0.5 text-xs text-muted-foreground">{resetLabel}</div>
                ) : null}
              </div>
            );
          })}
          {showAllSavedAccounts && allAccountsModel ? (
            <div
              data-telemetry-all-accounts=""
              className="mt-2 space-y-2 border-t border-border/60 pt-2"
            >
              <div className="text-xs font-medium text-muted-foreground">
                {t("usage.statusPopover.allAccountsHeading")}
              </div>
              <StatusBarUsageAccountsList model={allAccountsModel} now={now} />
            </div>
          ) : null}
        </div>
      </TooltipPopup>
    </Tooltip>
  );
}

export function MachineLoadCapsule({
  nodeId,
  metrics,
}: {
  readonly nodeId: string | null;
  readonly metrics: readonly HostLoadMetric[];
}) {
  const t = useWebT();
  const worst = worstStrainedMetric(metrics);
  const summary = metrics.map((m) => `${m.label} ${m.value}`).join(", ");
  return (
    <Tooltip>
      <TooltipTrigger
        delay={0}
        render={
          <button
            type="button"
            data-machine-load={nodeId ?? "local"}
            aria-label={`${t("thread.machineLoad.title")}: ${summary}`}
            className="inline-flex min-w-0 max-w-full cursor-default items-center gap-1.5 rounded-lg bg-(--surface-code-well) px-2 py-1 text-xs transition-[background-color,color] duration-90 ease-out hover:duration-0 hover:bg-(--surface-row-hover) focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
          />
        }
      >
        <span className="inline-flex shrink-0 items-center gap-1">
          {metrics.map((metric) => (
            <MicroRing key={metric.id} percent={metric.percent} tone={metric.tone} />
          ))}
        </span>
        {worst ? (
          <span className={cn("inline-flex min-w-0 items-center gap-1 font-mono font-medium tabular-nums", toneTextClass(worst.tone))}>
            <span className="truncate">{worst.label}</span>
            <span className="shrink-0 whitespace-nowrap">{worst.percent}%</span>
          </span>
        ) : null}
      </TooltipTrigger>
      <TooltipPopup side="bottom" align="end" className={POPOVER_CLASS}>
        <div className="w-full space-y-2 px-1 py-1 text-left" data-machine-load-popover="">
          <div className="font-medium text-muted-foreground text-xs">{t("thread.machineLoad.title")}</div>
          {metrics.map((metric) => (
            <div key={metric.id} className="w-full">
              <div className="flex items-center justify-between gap-2 text-xs">
                <span className="min-w-0 truncate text-popover-foreground">{metric.label}</span>
                <span className={cn("shrink-0 whitespace-nowrap font-mono font-medium tabular-nums", toneTextClass(metric.tone))}>
                  {metric.value}
                </span>
              </div>
              <BreakdownBar percent={metric.percent} tone={metric.tone} />
            </div>
          ))}
        </div>
      </TooltipPopup>
    </Tooltip>
  );
}

export function ThreadDetailsTelemetryStrip({
  quotaWindows,
  quotaSummary = null,
  quotaAccountLabel = null,
  savedAccountEntries = null,
  machineNodeId,
  showMachineLoad,
  now,
}: {
  readonly quotaWindows: readonly QuotaWindowMetric[];
  readonly quotaSummary?: QuotaWindowMetric | null;
  readonly quotaAccountLabel?: string | null;
  readonly savedAccountEntries?: ReadonlyArray<ServerProviderEntry> | null;
  readonly machineNodeId: string | null;
  readonly showMachineLoad: boolean;
  readonly now?: number;
}) {
  const gt = useGT();
  const t = useWebT();
  const metrics = useMachineLoadMetrics(machineNodeId, showMachineLoad);
  const hasQuota = quotaWindows.length > 0;
  const hasHost = metrics !== null && metrics.length > 0;
  if (!hasQuota && !hasHost) return null;
  const title =
    hasQuota && hasHost
      ? `${gt("Usage limits")} · ${t("thread.machineLoad.title")}`
      : hasQuota
        ? gt("Usage limits")
        : t("thread.machineLoad.title");
  return (
    <ThreadDetailsSection headingId="thread-details-telemetry-heading" title={title} showHeading={false}>
      <TooltipProvider delay={0} closeDelay={0} timeout={300}>
        <div className="flex min-w-0 items-center justify-between gap-2 px-2.5 py-1 text-xs" data-thread-details-telemetry="">
          {hasQuota ? <QuotaTelemetryCapsule windows={quotaWindows} shown={quotaSummary} accountLabel={quotaAccountLabel} savedAccountEntries={savedAccountEntries} {...(now !== undefined ? { now } : {})} /> : <span />}
          {hasHost ? <MachineLoadCapsule nodeId={machineNodeId} metrics={metrics} /> : null}
        </div>
      </TooltipProvider>
    </ThreadDetailsSection>
  );
}
