import { Fragment } from "react";
import type { ServerProviderEntry } from "@goat2/contracts-rs";
import type { TimestampFormat } from "@goat/contracts";
import type { FleetLimitSection, QuotaSection, QuotaView, QuietProvider } from "@goat2/usage-model";
import { ProviderInstanceIcon } from "../../../components/chat/ProviderInstanceIcon";
import { RedactedSensitiveText } from "../../../components/settings/RedactedSensitiveText";
import { Badge } from "../../../components/ui/badge";
import { Button, InlineButton } from "../../../components/ui/button";
import { cn } from "../../../lib/utils";
import { formatShortTimestamp } from "../../../timestampFormat";
import { FleetLimitsView } from "./FleetLimitsView";
import { QuotaWindowRow } from "./QuotaWindowRow";
import { asV1DriverKind } from "./usageData";

export interface RemainingViewProps {
  readonly entries: ReadonlyArray<ServerProviderEntry> | null;
  readonly providersRefused: string | null;
  readonly quotaView: QuotaView;
  /** Every machine's limits, one row per account (lane goat2_p6_fleet_usage); null shows this machine's instances. */
  readonly fleet?: { readonly sections: ReadonlyArray<FleetLimitSection>; readonly localNodeId: string | null } | null;
  readonly hasActiveFilter: boolean;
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
  const checkedLabel = section.checkedAt
    ? formatShortTimestamp(section.checkedAt, timestampFormat)
    : null;

  return (
    <section
      data-usage-provider-section={section.instanceId}
      className="flex flex-col gap-3 py-5 first:pt-0"
    >
      <div className="flex flex-wrap items-start justify-between gap-3">
        <div className="flex min-w-0 items-center gap-2.5">
          <ProviderInstanceIcon
            driverKind={asV1DriverKind(section.driver)}
            displayName={section.displayName ?? section.driverLabel}
            indicatorBackground="var(--background)"
            className="size-6 shrink-0"
            iconClassName="size-4 text-foreground/85"
          />
          <div className="min-w-0">
            <div className="flex flex-wrap items-center gap-2">
              <h2 className="truncate text-sm font-medium text-foreground">{section.title}</h2>
              {section.status === "exhausted" ? (
                <Badge variant="error" size="sm">
                  Limit reached
                </Badge>
              ) : section.status === "stale" ? (
                <Badge variant="warning" size="sm">
                  Stale
                </Badge>
              ) : null}
            </div>
            {section.accountLabel || section.accountEmail ? (
              <div className="mt-0.5 flex flex-wrap items-center gap-x-2 gap-y-0.5 text-xs text-muted-foreground">
                {section.accountLabel ? <span>{section.accountLabel}</span> : null}
                {section.accountEmail ? (
                  <RedactedSensitiveText
                    value={section.accountEmail}
                    ariaLabel="Toggle account email visibility"
                    revealTooltip="Click to reveal email"
                    hideTooltip="Click to hide email"
                  />
                ) : null}
              </div>
            ) : null}
          </div>
        </div>

        {checkedLabel ? (
          <span className="shrink-0 text-xs text-muted-foreground tabular-nums">
            Updated {checkedLabel}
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
              <h3 className="mb-1 text-[11px] font-medium tracking-wide text-muted-foreground/90">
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
  return (
    <span
      data-usage-quiet-item={item.instanceId}
      title={item.message ?? undefined}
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
            ({item.detail})
          </span>
        </>
      ) : null}
    </span>
  );
}

export function RemainingView({
  entries,
  providersRefused,
  quotaView,
  fleet = null,
  hasActiveFilter,
  now,
  timestampFormat,
  refreshing,
  onRefresh,
  onClearProviderFilters,
  onOpenProviderSettings,
}: RemainingViewProps) {
  if (providersRefused) {
    return (
      <div role="status" className="py-6 text-sm text-muted-foreground">
        {providersRefused}
      </div>
    );
  }

  if (entries === null) {
    return (
      <div role="status" className="py-6 text-sm text-muted-foreground">
        Loading live provider rate limits…
      </div>
    );
  }

  const hasReadings = fleet === null ? quotaView.sections.length > 0 : fleet.sections.length > 0;
  if (!hasReadings && quotaView.quiet.length === 0) {
    return (
      <div
        role="status"
        className="flex flex-wrap items-center justify-between gap-3 py-6 text-sm text-muted-foreground"
      >
        <span>
          {hasActiveFilter
            ? "All providers are currently filtered out."
            : "No rate-limit reporting providers enabled yet. Connect a provider in Settings to track live quota headroom."}
        </span>
        {hasActiveFilter ? (
          <Button size="xs" variant="outline" onClick={onClearProviderFilters}>
            Reset filters
          </Button>
        ) : onOpenProviderSettings ? (
          <Button size="xs" variant="outline" onClick={() => onOpenProviderSettings()}>
            Open Providers
          </Button>
        ) : null}
      </div>
    );
  }

  const noReading = quotaView.quiet.filter((item) => item.reason === "no_reading");
  const signIn = quotaView.quiet.filter((item) => item.reason === "sign_in");
  const unavailable = quotaView.quiet.filter((item) => item.reason === "unavailable");

  return (
    <div className="flex flex-col">
      {fleet !== null && fleet.sections.length > 0 ? (
        <FleetLimitsView
          sections={fleet.sections}
          now={now}
          timestampFormat={timestampFormat}
          localNodeId={fleet.localNodeId}
        />
      ) : null}
      {fleet === null && quotaView.sections.length > 0 ? (
        <div className="flex flex-col divide-y divide-border/60">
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

      {quotaView.quiet.length > 0 ? (
        <footer
          data-usage-quiet-providers=""
          className={cn(
            "flex flex-col gap-2 text-xs text-muted-foreground",
            hasReadings && "border-t border-border/60 pt-4",
          )}
        >
          {noReading.length > 0 ? (
            <p className="flex flex-wrap items-center gap-x-1.5 gap-y-1">
              <span>No reading yet:</span>
              {noReading.map((item, index) => (
                <Fragment key={item.instanceId}>
                  {index > 0 ? <span aria-hidden>·</span> : null}
                  <QuietProviderItem item={item} />
                </Fragment>
              ))}
              <span aria-hidden>—</span>
              <InlineButton tone="muted" disabled={refreshing} onClick={onRefresh}>
                Refresh
              </InlineButton>
            </p>
          ) : null}

          {signIn.length > 0 ? (
            <p className="flex flex-wrap items-center gap-x-1.5 gap-y-1">
              <span>Sign in to see limits:</span>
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
              <Badge variant="outline" size="sm">
                Unavailable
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
