// Account-grouped multi-machine quota distribution view (GOAT 1 UsageLimitsPooled parity + upgrade).
// Renders one card per deduplicated (provider, account) with unified freshest quota bars and a
// clickable distributed-machines strip so 4 accounts across 20 machines stay calm, scannable, and honest.
import { Fragment, useState } from "react";
import type { TimestampFormat } from "@goat2/contracts";
import { formatCount } from "./usageNumberFormat";
import { useWebT } from "../i18n/index.ts";
import { localizeHostError } from "../i18n/hostErrors";
import type {
  FleetAccountQuotaCard,
  FleetProviderQuotaGroup,
  FleetQuotaView,
} from "./fleetAccountQuota.ts";
import { ProviderInstanceIcon } from "../components/chat/ProviderInstanceIcon";
import { RedactedSensitiveText } from "../components/settings/RedactedSensitiveText";
import { Badge } from "../components/ui/badge";
import { Button, InlineButton } from "../components/ui/button";
import { cn } from "../lib/utils";
import { formatShortTimestamp } from "../timestampFormat";
import { QuotaWindowRow } from "./QuotaWindowRow";
import { staleReadingAge } from "./staleReading";
import { asV1DriverKind } from "./usageData";
import "../motion/microMotion.css";

const INITIAL_VISIBLE_MACHINES = 6;

export interface AccountQuotaDistributionProps {
  readonly fleetView: FleetQuotaView;
  readonly providersRefused: string | null;
  readonly hasActiveFilter: boolean;
  readonly now: number;
  readonly timestampFormat: TimestampFormat;
  readonly refreshing: boolean;
  readonly onRefresh: () => void;
  readonly onClearProviderFilters: () => void;
  readonly onSelectMachine: (nodeId: string) => void;
  readonly onOpenProviderSettings?: ((instanceId?: string, machineId?: string) => void) | undefined;
}

function FleetSkeleton() {
  const t = useWebT();
  return (
    <div role="status" data-usage-fleet-skeleton="" aria-busy="true" className="flex flex-col gap-4 py-2">
      <span className="sr-only">{t("usage.remaining.loading")}</span>
      <div data-goat-skeleton-delay="" aria-hidden="true" className="flex flex-col gap-4">
        {[0, 1].map((index) => (
          <div
            key={index}
            className="flex flex-col gap-3 rounded-xl border border-border/60 bg-card/40 p-4"
          >
            <div className="flex items-center justify-between gap-3">
              <div className="flex items-center gap-2.5">
                <span className="goat2-skeleton-bar size-6 rounded-md" />
                <span className="goat2-skeleton-bar h-4 w-36" />
              </div>
              <span className="goat2-skeleton-bar h-3.5 w-24" />
            </div>
            <div className="flex flex-col gap-2">
              <span className="goat2-skeleton-bar h-3.5 w-full rounded-full" />
              <span className="goat2-skeleton-bar h-3.5 w-4/5 rounded-full" />
            </div>
            <div className="flex flex-wrap gap-1.5 pt-1">
              <span className="goat2-skeleton-bar h-6 w-20 rounded-md" />
              <span className="goat2-skeleton-bar h-6 w-16 rounded-md" />
              <span className="goat2-skeleton-bar h-6 w-16 rounded-md" />
            </div>
          </div>
        ))}
      </div>
    </div>
  );
}

function FleetPartialNotice({ fleetView }: { readonly fleetView: FleetQuotaView }) {
  const t = useWebT();
  const { reporting } = fleetView;
  if (reporting.totalMachines <= 1) return null;
  const hasGap =
    reporting.offlineMachines > 0 ||
    reporting.loadingMachines > 0 ||
    reporting.refusedMachines > 0;
  if (!hasGap) return null;

  const details: string[] = [];
  if (reporting.loadingMachines > 0) {
    details.push(
      t("usage.fleet.partialLoading", { count: formatCount(reporting.loadingMachines) }),
    );
  }
  if (reporting.offlineMachines > 0) {
    details.push(
      t("usage.fleet.partialOffline", { count: formatCount(reporting.offlineMachines) }),
    );
  }
  if (reporting.refusedMachines > 0) {
    details.push(
      t("usage.fleet.partialUnavailable", { count: formatCount(reporting.refusedMachines) }),
    );
  }

  return (
    <div
      role="status"
      data-usage-fleet-partial=""
      className="flex flex-wrap items-center gap-x-2 gap-y-1 rounded-lg border border-border/70 bg-muted/35 px-3.5 py-2 text-xs text-muted-foreground tabular-nums"
    >
      <span className="font-medium text-foreground/85">
        {t("usage.fleet.reportedOf", {
          reported: formatCount(reporting.reportingMachines),
          total: formatCount(reporting.totalMachines),
        })}
      </span>
      {details.length > 0 ? (
        <>
          <span aria-hidden>·</span>
          <span>{details.join(" · ")}</span>
        </>
      ) : null}
    </div>
  );
}

function AccountCard({
  account,
  now,
  timestampFormat,
  onSelectMachine,
}: {
  readonly account: FleetAccountQuotaCard;
  readonly now: number;
  readonly timestampFormat: TimestampFormat;
  readonly onSelectMachine: (nodeId: string) => void;
}) {
  const t = useWebT();
  const [expanded, setExpanded] = useState(false);

  const checkedLabel = account.checkedAt
    ? formatShortTimestamp(account.checkedAt, timestampFormat)
    : null;
  const totalMachines = account.machines.length;
  const visibleMachines = expanded
    ? account.machines
    : account.machines.slice(0, INITIAL_VISIBLE_MACHINES);
  const hiddenCount = Math.max(0, totalMachines - INITIAL_VISIBLE_MACHINES);

  const fallbackIdentity =
    account.attribution === "local"
      ? t("usage.fleet.localAccount")
      : account.attribution === "inferred"
        ? t("usage.fleet.likelySameAccount")
        : t("usage.fleet.unattributedAccount");
  const staleAge = account.status === "stale" ? staleReadingAge(account.checkedAt, now) : null;

  const machineCountLabel = t(
    totalMachines === 1 ? "usage.fleet.machineOne" : "usage.fleet.machineOther",
    { count: formatCount(totalMachines) },
  );

  return (
    <article
      data-usage-account-card={account.id}
      className="flex flex-col gap-3 rounded-xl border border-border/70 bg-card/45 px-4 py-3.5"
    >
      <div className="flex flex-wrap items-start justify-between gap-3">
        <div className="flex min-w-0 items-center gap-2.5">
          <ProviderInstanceIcon
            driverKind={asV1DriverKind(account.driver)}
            displayName={account.displayName ?? account.driverLabel}
            indicatorBackground="var(--background)"
            className="size-6 shrink-0"
            iconClassName="size-4 text-foreground/85"
          />
          <div className="min-w-0">
            <div className="flex flex-wrap items-center gap-2">
              <h3 className="truncate text-sm font-medium text-foreground">
                {account.accountEmail ? (
                  <RedactedSensitiveText
                    value={account.accountEmail}
                    ariaLabel={t("usage.remaining.emailAria")}
                    revealTooltip={t("usage.remaining.emailReveal")}
                    hideTooltip={t("usage.remaining.emailHide")}
                  />
                ) : account.maskedAccountLabel ? (
                  <span>{account.maskedAccountLabel}</span>
                ) : (
                  <span>{fallbackIdentity}</span>
                )}
              </h3>
              {account.planLabel ? (
                <Badge variant="outline" className="text-[length:max(12px,0.75rem)] sm:text-[length:max(12px,0.75rem)]">
                  {account.planLabel}
                </Badge>
              ) : null}
              {account.status === "exhausted" ? (
                <Badge variant="error" className="text-[length:max(12px,0.75rem)] sm:text-[length:max(12px,0.75rem)]">
                  {t("usage.remaining.limitReached")}
                </Badge>
              ) : account.status === "stale" ? (
                <Badge variant="warning" className="text-[length:max(12px,0.75rem)] sm:text-[length:max(12px,0.75rem)]" data-usage-stale-reading="">
                  {staleAge !== null
                    ? t("usage.remaining.noCurrentReadingAge", { age: staleAge })
                    : t("usage.remaining.noCurrentReading")}
                </Badge>
              ) : null}
            </div>
            {account.attribution === "inferred" ? (
              <div data-usage-account-inferred="" className="mt-0.5 text-xs text-muted-foreground">
                {t("usage.fleet.likelySameAccountDetail")}
              </div>
            ) : null}
            {account.displayName &&
            account.displayName.toLowerCase() !== account.driverLabel.toLowerCase() ? (
              <div className="mt-0.5 text-xs text-muted-foreground">
                {account.displayName}
              </div>
            ) : null}
            {account.alsoVia.length > 0 ? (
              <div data-usage-also-via="" className="mt-0.5 text-xs text-muted-foreground">
                {t("usage.remaining.alsoVia", { names: account.alsoVia.join(", ") })}
              </div>
            ) : null}
          </div>
        </div>

        {checkedLabel ? (
          <span className="shrink-0 text-xs text-muted-foreground tabular-nums">
            {totalMachines > 1
              ? t("usage.fleet.updatedVia", {
                  time: checkedLabel,
                  machine: account.freshestMachineName,
                })
              : t("settings.memory.file.updated", { time: checkedLabel })}
          </span>
        ) : null}
      </div>

      <div className="flex flex-col gap-3">
        {account.groups.map((group, groupIndex) => (
          <div
            key={group.heading ?? `group-${groupIndex}`}
            className="flex flex-col gap-0.5"
          >
            {group.heading !== null ? (
              <h4 className="mb-1 text-xs font-medium tracking-wide text-muted-foreground/90">
                {group.heading}
              </h4>
            ) : null}
            {group.windows.map((item) => (
              <QuotaWindowRow
                key={item.id}
                driver={account.driver}
                item={item}
                now={now}
                timestampFormat={timestampFormat}
              />
            ))}
          </div>
        ))}
      </div>

      <div
        data-usage-account-machines={account.id}
        className="flex flex-wrap items-center gap-1.5 border-t border-border/50 pt-2.5"
      >
        <span className="mr-1 text-xs font-medium text-muted-foreground tabular-nums">
          {machineCountLabel}
        </span>
        {visibleMachines.map((member) => (
          <button
            key={member.nodeId}
            type="button"
            data-usage-machine-pill={member.nodeId}
            onClick={() => onSelectMachine(member.nodeId)}
            className={cn(
              // Borderless inside the bordered account card (FE-PILL-NEST-01): text at rest, a tonal fill on hover.
              "inline-flex items-center gap-1.5 rounded-md px-1.5 py-0.5 text-[length:max(12px,0.75rem)] text-foreground/90 transition-colors duration-[90ms] ease-out hover:duration-0 hover:bg-(--surface-row-hover) focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring",
              !member.online && "text-muted-foreground",
            )}
          >
            <span
              aria-hidden="true"
              className={cn(
                "size-1.5 shrink-0 rounded-full",
                !member.online && "bg-muted-foreground/50",
              )}
              style={member.online ? { backgroundColor: "var(--signal-success)" } : undefined}
            />
            <span className="max-w-[11rem] truncate">{member.name}</span>
          </button>
        ))}
        {hiddenCount > 0 ? (
          <button
            type="button"
            data-usage-machines-toggle={account.id}
            onClick={() => setExpanded((prev) => !prev)}
            className="inline-flex items-center rounded-md px-1.5 py-0.5 text-xs text-muted-foreground transition-colors duration-[90ms] ease-out hover:duration-0 hover:bg-(--surface-row-hover) hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring tabular-nums"
          >
            {expanded
              ? t("usage.tokens.showFewer")
              : t("usage.fleet.moreMachines", { count: formatCount(hiddenCount) })}
          </button>
        ) : null}
      </div>
    </article>
  );
}

function ProviderFleetSection({
  group,
  now,
  timestampFormat,
  onSelectMachine,
}: {
  readonly group: FleetProviderQuotaGroup;
  readonly now: number;
  readonly timestampFormat: TimestampFormat;
  readonly onSelectMachine: (nodeId: string) => void;
}) {
  const t = useWebT();
  const accountCount = group.accounts.length;
  const summaryKey =
    accountCount === 1
      ? group.machineCount === 1
        ? "usage.fleet.providerSummaryOneOne"
        : "usage.fleet.providerSummaryOneMany"
      : group.machineCount === 1
        ? "usage.fleet.providerSummaryManyOne"
        : "usage.fleet.providerSummaryManyMany";
  const summaryText = t(summaryKey, {
    accounts: formatCount(accountCount),
    machines: formatCount(group.machineCount),
  });

  return (
    <section
      data-usage-fleet-provider={group.driver}
      className="flex flex-col gap-3"
    >
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex min-w-0 items-center gap-2">
          <ProviderInstanceIcon
            driverKind={asV1DriverKind(group.driver)}
            displayName={group.driverLabel}
            indicatorBackground="var(--background)"
            className="size-5 shrink-0"
            iconClassName="size-4 text-foreground/85"
          />
          <h2 className="text-sm font-semibold text-foreground">{group.driverLabel}</h2>
          <span aria-hidden className="text-muted-foreground/60">
            ·
          </span>
          <span
            data-usage-fleet-provider-summary={group.driver}
            className="text-xs text-muted-foreground tabular-nums"
          >
            {summaryText}
          </span>
        </div>
        {group.exhaustedCount > 0 ? (
          <Badge variant="error" className="text-[length:max(12px,0.75rem)] sm:text-[length:max(12px,0.75rem)]">
            {t("usage.fleet.exhaustedCount", { count: formatCount(group.exhaustedCount) })}
          </Badge>
        ) : null}
      </div>

      <div className="flex flex-col gap-3">
        {group.accounts.map((account) => (
          <AccountCard
            key={account.id}
            account={account}
            now={now}
            timestampFormat={timestampFormat}
            onSelectMachine={onSelectMachine}
          />
        ))}
      </div>
    </section>
  );
}

export function AccountQuotaDistribution({
  fleetView,
  providersRefused,
  hasActiveFilter,
  now,
  timestampFormat,
  refreshing,
  onRefresh,
  onClearProviderFilters,
  onSelectMachine,
  onOpenProviderSettings,
}: AccountQuotaDistributionProps) {
  const t = useWebT();

  if (providersRefused && fleetView.accounts.length === 0 && fleetView.reporting.reportingMachines === 0) {
    return (
      <div
        role="alert"
        data-usage-fleet-error=""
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

  const initialLoading =
    fleetView.reporting.totalMachines > 0 &&
    fleetView.reporting.reportingMachines === 0 &&
    fleetView.reporting.loadingMachines > 0 &&
    fleetView.accounts.length === 0;

  if (initialLoading) {
    return <FleetSkeleton />;
  }

  if (fleetView.providers.length === 0 && fleetView.quiet.length === 0) {
    return (
      <div className="flex flex-col gap-4">
        <FleetPartialNotice fleetView={fleetView} />
        <div
          role="status"
          className="flex flex-wrap items-center justify-between gap-3 rounded-xl border border-border/60 bg-card/30 px-4 py-5 text-sm text-muted-foreground"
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
              {t("usage.sidebar.configureProviders")}
            </Button>
          ) : null}
        </div>
      </div>
    );
  }

  const noReading = fleetView.quiet.filter((item) => item.reason === "no_reading");
  const signIn = fleetView.quiet.filter((item) => item.reason === "sign_in");
  const unavailable = fleetView.quiet.filter((item) => item.reason === "unavailable");

  return (
    <div data-usage-fleet-distribution="" className="flex flex-col gap-6">
      <FleetPartialNotice fleetView={fleetView} />

      {fleetView.providers.map((group) => (
        <ProviderFleetSection
          key={group.driver}
          group={group}
          now={now}
          timestampFormat={timestampFormat}
          onSelectMachine={onSelectMachine}
        />
      ))}

      {fleetView.quiet.length > 0 ? (
        <footer
          data-usage-quiet-providers=""
          className={cn(
            "flex flex-col gap-2 text-xs text-muted-foreground",
            fleetView.providers.length > 0 && "border-t border-border/60 pt-4",
          )}
        >
          {noReading.length > 0 ? (
            <p className="flex flex-wrap items-center gap-x-1.5 gap-y-1">
              <span>{t("usage.remaining.noReading")}</span>
              {noReading.map((item, index) => (
                <Fragment key={`${item.machineId}:${item.instanceId}`}>
                  {index > 0 ? <span aria-hidden>·</span> : null}
                  <span className="text-foreground/80">
                    {fleetView.reporting.totalMachines > 1
                      ? `${item.title} (${item.machineName})`
                      : item.title}
                  </span>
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
                <Fragment key={`${item.machineId}:${item.instanceId}`}>
                  {index > 0 ? <span aria-hidden>·</span> : null}
                  {onOpenProviderSettings ? (
                    <InlineButton tone="default" onClick={() => onOpenProviderSettings(item.instanceId, item.machineId)}>
                      {fleetView.reporting.totalMachines > 1
                        ? `${item.title} (${item.machineName})`
                        : item.title}
                    </InlineButton>
                  ) : (
                    <span className="text-foreground/80">{item.title}</span>
                  )}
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
                <Fragment key={`${item.machineId}:${item.instanceId}`}>
                  {index > 0 ? <span aria-hidden>·</span> : null}
                  <span className="text-foreground/80">
                    {fleetView.reporting.totalMachines > 1
                      ? `${item.title} (${item.machineName})`
                      : item.title}
                  </span>
                </Fragment>
              ))}
            </p>
          ) : null}
        </footer>
      ) : null}
    </div>
  );
}
