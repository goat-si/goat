import { useWebT } from "../i18n/index.ts";
import { localizeHostError } from "../i18n/hostErrors.ts";
import "../motion/microMotion.css";
import { Fragment } from "react";
import type { ServerProviderEntry } from "@goat2/contracts-rs";
import type { TimestampFormat } from "@goat2/contracts";
import type { QuotaSection, QuotaView, QuietProvider } from "@goat2/usage-model";
import { ProviderInstanceIcon } from "../components/chat/ProviderInstanceIcon";
import { RedactedSensitiveText } from "../components/settings/RedactedSensitiveText";
import { Badge } from "../components/ui/badge";
import { Button, InlineButton } from "../components/ui/button";
import { cn } from "../lib/utils";
import { formatShortTimestamp } from "../timestampFormat";
import { QuotaWindowRow } from "./QuotaWindowRow";
import { staleReadingAge } from "./staleReading";
import { asV1DriverKind } from "./usageData";
import { HintTooltip } from "../HintTooltip.tsx";
import { isProbeChecking, titleParts } from "../providers/view.ts";
import "./statusBarUsagePopover.css";

export interface RemainingViewProps {
  readonly entries: ReadonlyArray<ServerProviderEntry> | null;
  readonly providersRefused: string | null;
  readonly quotaView: QuotaView;
  readonly hasActiveFilter: boolean;
  readonly hiddenProviders?: ReadonlySet<string> | undefined;
  readonly now: number;
  readonly timestampFormat: TimestampFormat;
  readonly refreshing: boolean;
  readonly onRefresh: () => void;
  readonly onClearProviderFilters: () => void;
  readonly onOpenProviderSettings?: ((instanceId?: string) => void) | undefined;
}

function QuotaProviderSection({
  section,
  now,
  timestampFormat,
}: {
  readonly section: QuotaSection;
  readonly now: number;
  readonly timestampFormat: TimestampFormat;
}) {
  const t = useWebT();
  const checkedLabel = section.checkedAt
    ? formatShortTimestamp(section.checkedAt, timestampFormat)
    : null;
  const staleAge = section.status === "stale" ? staleReadingAge(section.checkedAt, now) : null;

  return (
    <section
      data-usage-provider-section={section.instanceId}
      className="flex flex-col gap-3 rounded-(--radius-card) bg-(--surface-card) px-4 py-3.5"
    >
      <div className="flex flex-wrap items-start justify-between gap-3">
        <div className="flex min-w-0 items-center gap-2.5">
          <ProviderInstanceIcon
            driverKind={asV1DriverKind(section.driver)}
            displayName={section.displayName ?? section.driverLabel}
            indicatorBackground="var(--surface-card)"
            className="size-6 shrink-0"
            iconClassName="size-4 text-foreground/85"
          />
          <div className="min-w-0">
            <div className="flex flex-wrap items-center gap-2">
              <h2 className="truncate text-sm font-semibold text-foreground">{section.title}</h2>
              {section.status === "exhausted" ? (
                <Badge variant="error" className="text-[length:max(12px,0.75rem)] sm:text-[length:max(12px,0.75rem)]">
                  {t("usage.remaining.limitReached")}
                </Badge>
              ) : section.status === "stale" ? (
                <Badge variant="warning" className="text-[length:max(12px,0.75rem)] sm:text-[length:max(12px,0.75rem)]" data-usage-stale-reading="">
                  {staleAge !== null
                    ? t("usage.remaining.noCurrentReadingAge", { age: staleAge })
                    : t("usage.remaining.noCurrentReading")}
                </Badge>
              ) : null}
            </div>
            {section.accountLabel || section.accountEmail ? (
              <div className="mt-0.5 flex flex-wrap items-center gap-x-2 gap-y-0.5 text-xs text-muted-foreground">
                {section.accountLabel ? <span>{section.accountLabel}</span> : null}
                {section.accountEmail ? (
                  <RedactedSensitiveText
                    value={section.accountEmail}
                    ariaLabel={t("usage.remaining.emailAria")}
                    revealTooltip={t("usage.remaining.emailReveal")}
                    hideTooltip={t("usage.remaining.emailHide")}
                  />
                ) : null}
              </div>
            ) : null}
            {section.alsoVia.length > 0 ? (
              <div data-usage-also-via="" className="mt-0.5 text-xs text-muted-foreground">
                {t("usage.remaining.alsoVia", { names: section.alsoVia.join(", ") })}
              </div>
            ) : null}
          </div>
        </div>

        {checkedLabel ? (
          <span className="shrink-0 text-xs text-muted-foreground tabular-nums">
            {t("common.memoryFileUpdated", { time: checkedLabel })}
          </span>
        ) : null}
      </div>

      <div className="flex flex-col gap-3.5">
        {section.groups.map((group, groupIndex) => (
          <div
            key={group.heading ?? `group-${groupIndex}`}
            className="flex flex-col gap-0.5"
          >
            {group.heading !== null ? (
              <h3 className="mb-1 text-xs font-medium tracking-wide text-muted-foreground/90">
                {group.heading}
              </h3>
            ) : null}
            {group.windows.map((item) => (
              <QuotaWindowRow
                key={item.id}
                driver={section.driver}
                item={item}
                now={now}
                timestampFormat={timestampFormat}
              />
            ))}
          </div>
        ))}
      </div>
    </section>
  );
}

function QuietProviderItem({
  item,
  onOpenProviderSettings,
}: {
  readonly item: QuietProvider;
  readonly onOpenProviderSettings?: ((instanceId?: string) => void) | undefined;
}) {
  const t = useWebT();
  const translated = (value: string | null): string | null => {
    if (value === null) return null;
    switch (value) {
      case "Usage limits unavailable from this provider.": return t("usage.remaining.unavailableDetail");
      case "Sign in to view live rate limits.": return t("usage.remaining.signInDetail");
      case "CLI not installed": return t("usage.remaining.cliMissing");
      case "Provider CLI is not installed.": return t("usage.remaining.cliMissingMessage");
      case "sign-in not confirmed": return t("usage.remaining.notConfirmed");
      case "Sign in or check provider status to see limits.": return t("usage.remaining.checkStatus");
      case "No rate-limit reading reported yet.": return t("usage.remaining.noReadingMessage");
      default: {
        const custom = /^custom endpoint (.+)$/.exec(value);
        if (custom?.[1]) return t("usage.remaining.customEndpoint", { endpoint: custom[1] });
        const skipped = /^Native quota skipped for custom endpoint \((.+)\)\.$/.exec(value);
        if (skipped?.[1]) return t("usage.remaining.skippedEndpoint", { endpoint: skipped[1] });
        return value;
      }
    }
  };
  return (
    <HintTooltip label={translated(item.message) ?? undefined} describe>
      <span
        data-usage-quiet-item={item.instanceId}
        className="inline-flex min-w-0 max-w-full flex-wrap items-baseline gap-x-1"
      >
        {onOpenProviderSettings ? (
          <InlineButton tone="default" onClick={() => onOpenProviderSettings(item.instanceId)}>
            {item.title}
          </InlineButton>
        ) : (
          <span className="text-foreground/80">{item.title}</span>
        )}
        {item.detail ? (
          <>
            {" "}
            <span className="min-w-0 max-w-full break-words text-muted-foreground/80">
              ({translated(item.detail)})
            </span>
          </>
        ) : null}
      </span>
    </HintTooltip>
  );
}

export function RemainingView({
  entries,
  providersRefused,
  quotaView,
  hasActiveFilter,
  hiddenProviders,
  now,
  timestampFormat,
  refreshing,
  onRefresh,
  onClearProviderFilters,
  onOpenProviderSettings,
}: RemainingViewProps) {
  const t = useWebT();
  if (providersRefused) {
    return (
      <div
        role="alert"
        data-usage-providers-refused=""
        className="flex flex-wrap items-center justify-between gap-3 rounded-xl border border-destructive/30 bg-destructive/8 px-4 py-3.5 text-sm text-foreground"
      >
        <span>{localizeHostError(providersRefused)}</span>
        <div className="flex items-center gap-2">
          <Button size="xs" variant="outline" disabled={refreshing} onClick={onRefresh}>
            {t("usage.fleet.retry")}
          </Button>
          {onOpenProviderSettings ? (
            <Button size="xs" variant="outline" onClick={() => onOpenProviderSettings()}>
              {t("providers.modelChip.openProviders")}
            </Button>
          ) : null}
        </div>
      </div>
    );
  }

  if (entries === null) {
    return (
      <div
        role="status"
        aria-busy="true"
        data-usage-remaining-skeleton=""
        className="flex flex-col gap-3"
      >
        <span className="sr-only">{t("usage.remaining.loading")}</span>
        <div data-goat-skeleton-delay="" aria-hidden="true" className="flex flex-col gap-3">
          {[0, 1].map((index) => (
            <div key={index} className="flex flex-col gap-3 rounded-(--radius-card) bg-(--surface-card) px-4 py-3.5">
              <div className="flex items-center justify-between gap-3">
                <div className="flex items-center gap-2.5">
                  <span className="goat2-skeleton-bar size-6 rounded-md" />
                  <span className="goat2-skeleton-bar h-4 w-36" />
                </div>
                <span className="goat2-skeleton-bar h-3.5 w-20" />
              </div>
              <span className="goat2-skeleton-bar h-3.5 w-full rounded-full" />
              <span className="goat2-skeleton-bar h-3.5 w-4/5 rounded-full" />
            </div>
          ))}
        </div>
      </div>
    );
  }

  const probingEntries = (entries ?? []).filter(
    (entry) =>
      entry.enabled &&
      isProbeChecking(entry.probe) &&
      !hiddenProviders?.has(asV1DriverKind(entry.driver)),
  );
  const probingIds = new Set(probingEntries.map((entry) => entry.instanceId));

  if (quotaView.sections.length === 0 && quotaView.quiet.length === 0 && probingEntries.length === 0) {
    return (
      <div
        role="status"
        className="flex flex-wrap items-center justify-between gap-3 py-6 text-sm text-muted-foreground"
      >
        <span>
          {hasActiveFilter
            ? t("usage.remaining.filtered")
            : t("usage.remaining.empty")}
        </span>
        {hasActiveFilter ? (
          <Button size="xs" variant="outline" onClick={onClearProviderFilters}>
            {t("pulls.resetFilters")}
          </Button>
        ) : onOpenProviderSettings ? (
          <Button size="xs" variant="outline" onClick={() => onOpenProviderSettings()}>
            {t("providers.modelChip.openProviders")}
          </Button>
        ) : null}
      </div>
    );
  }

  const noReading = quotaView.quiet.filter(
    (item) => item.reason === "no_reading" && !probingIds.has(item.instanceId),
  );
  const signIn = quotaView.quiet.filter((item) => item.reason === "sign_in");
  const unavailable = quotaView.quiet.filter((item) => item.reason === "unavailable");

  return (
    <div className="flex flex-col">
      {quotaView.sections.length > 0 ? (
        <div className="flex flex-col gap-3">
          {quotaView.sections.map((section) => (
            <QuotaProviderSection
              key={section.instanceId}
              section={section}
              now={now}
              timestampFormat={timestampFormat}
            />
          ))}
        </div>
      ) : null}

      {probingEntries.length > 0 ? (
        <div
          role="status"
          aria-live="polite"
          data-usage-probing-list=""
          className={cn("flex flex-col gap-2", quotaView.sections.length > 0 && "pt-3")}
        >
          {probingEntries.map((entry) => {
            const parts = titleParts(entry);
            const title = parts.account ? `${parts.name} · ${parts.account}` : parts.name;
            return (
              <div key={entry.instanceId} data-usage-provider-probing={entry.instanceId}>
                <div className="flex min-w-0 items-center gap-2.5">
                  <ProviderInstanceIcon
                    driverKind={asV1DriverKind(entry.driver)}
                    displayName={title}
                    indicatorBackground="var(--surface-card)"
                    className="size-6 shrink-0"
                    iconClassName="size-4 text-foreground/85"
                  />
                  <span className="truncate text-sm font-semibold text-foreground">{title}</span>
                </div>
                <span className="shrink-0 text-xs text-muted-foreground">
                  {t("usage.remaining.checkingQuota")}
                </span>
              </div>
            );
          })}
        </div>
      ) : null}

      {quotaView.quiet.length > 0 ? (
        <footer
          data-usage-quiet-providers=""
          className={cn(
            "flex flex-col gap-2 text-xs text-muted-foreground",
            quotaView.sections.length > 0 && "px-1 pt-4",
          )}
        >
          {noReading.length > 0 ? (
            <p className="flex flex-wrap items-center gap-x-1.5 gap-y-1">
              <span>{t("usage.remaining.noReading")}</span>
              {noReading.map((item, index) => (
                <Fragment key={item.instanceId}>
                  {index > 0 ? <span aria-hidden>·</span> : null}
                  <QuietProviderItem item={item} />
                </Fragment>
              ))}
              <span aria-hidden>—</span>
              <InlineButton tone="muted" disabled={refreshing} onClick={onRefresh}>
                {t("settings.deviceSettings.refresh")}
              </InlineButton>
            </p>
          ) : null}

          {signIn.length > 0 ? (
            <p className="flex flex-wrap items-center gap-x-1.5 gap-y-1">
              <span>{t("usage.remaining.signIn")}</span>
              {signIn.map((item, index) => (
                <Fragment key={item.instanceId}>
                  {index > 0 ? <span aria-hidden>·</span> : null}
                  <QuietProviderItem
                    item={item}
                    onOpenProviderSettings={onOpenProviderSettings}
                  />
                </Fragment>
              ))}
            </p>
          ) : null}

          {unavailable.length > 0 ? (
            <p className="flex flex-wrap items-center gap-x-1.5 gap-y-1">
              <Badge variant="outline" className="text-[length:max(12px,0.75rem)] sm:text-[length:max(12px,0.75rem)]">
                {t("providers.state.unavailable")}
              </Badge>
              {unavailable.map((item, index) => (
                <Fragment key={item.instanceId}>
                  {index > 0 ? <span aria-hidden>·</span> : null}
                  <QuietProviderItem item={item} />
                </Fragment>
              ))}
            </p>
          ) : null}
        </footer>
      ) : null}
    </div>
  );
}
