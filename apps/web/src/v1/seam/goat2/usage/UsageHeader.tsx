import { useWebT } from "../../../../i18n/index.ts";
import type { UsageProviderKind } from "@goat/contracts";
import { formatCount, formatTokens } from "@goat/shared/usageFormat";
import { ChevronDownIcon } from "~/components/solar";
import { Button } from "../../../components/ui/button";
import {
  Menu,
  MenuCheckboxItem,
  MenuItem,
  MenuPopup,
  MenuSeparator,
  MenuTrigger,
} from "../../../components/ui/menu";
import { RefreshIcon } from "../../../components/ui/refresh-icon";
import { Toggle, ToggleGroup } from "../../../components/ui/toggle-group";
import { PROVIDER_PRESENTATION } from "../../../components/usage/usageProviders";

export type UsageTab = "remaining" | "tokens";

export interface UsageHeaderProps {
  readonly loading: boolean;
  readonly reportingCount: number;
  readonly eligibleCount: number;
  readonly totalTokens: number;
  readonly threadCount: number;
  readonly countUnit?: "thread" | "session";
  /** Whether the CLI history totals have arrived ("loading") or the host could not report them. */
  readonly tokenStatus?: "ready" | "loading" | "unavailable";
  readonly tab: UsageTab;
  readonly onTabChange: (tab: UsageTab) => void;
  readonly presentProviders: ReadonlyArray<UsageProviderKind>;
  readonly hiddenProviders: ReadonlySet<UsageProviderKind>;
  readonly onToggleProvider: (kind: UsageProviderKind) => void;
  readonly onClearProviderFilters: () => void;
  readonly refreshing: boolean;
  readonly onRefresh: () => void;
}

export function UsageHeader({
  loading,
  reportingCount,
  eligibleCount,
  totalTokens,
  threadCount,
  countUnit = "thread",
  tokenStatus = "ready",
  tab,
  onTabChange,
  presentProviders,
  hiddenProviders,
  onToggleProvider,
  onClearProviderFilters,
  refreshing,
  onRefresh,
}: UsageHeaderProps) {
  const t = useWebT();
  const providerSummary = loading
    ? t("usage.header.loading")
    : eligibleCount > 0
      ? t("usage.header.reportingOf", { reporting: formatCount(reportingCount), eligible: formatCount(eligibleCount) })
      : reportingCount > 0
        ? t(reportingCount === 1 ? "usage.header.reportingOne" : "usage.header.reportingOther", { count: formatCount(reportingCount) })
        : t("usage.header.noProviders");
  const tokenSummary = tokenStatus === "loading"
    ? t("usage.tokens.reading")
    : tokenStatus === "unavailable"
      ? t("usage.tokens.unavailable")
      : totalTokens > 0
    ? t(countUnit === "session"
        ? (threadCount === 1 ? "usage.header.sessionOne" : "usage.header.sessionOther")
        : (threadCount === 1 ? "usage.header.threadOne" : "usage.header.threadOther"),
      { tokens: formatTokens(totalTokens), count: formatCount(threadCount) })
    : t(countUnit === "session" ? "usage.header.noRangeUsage" : "usage.header.noThreadTokens");
  const visibleProviderCount = presentProviders.filter((kind) => !hiddenProviders.has(kind)).length;
  const hasActiveFilter = visibleProviderCount < presentProviders.length;
  const filterLabel = !hasActiveFilter
    ? t("usage.header.allProviders")
    : t("usage.header.filteredProviders", { visible: formatCount(visibleProviderCount), total: formatCount(presentProviders.length) });

  return (
    <header className="flex shrink-0 flex-wrap items-center justify-between gap-3 border-b border-border/70 px-5 py-3.5 sm:px-6">
      <div className="min-w-0 space-y-0.5">
        <h1 className="text-base font-semibold tracking-tight text-foreground">{t("nav.usage")}</h1>
        <p className="truncate text-xs text-muted-foreground tabular-nums">
          {providerSummary}
          {" · "}
          {tokenSummary}
        </p>
      </div>

      <div className="flex flex-wrap items-center gap-2">
        <ToggleGroup
          aria-label={t("usage.header.view")}
          variant="segmented"
          value={[tab]}
          onValueChange={(next) => {
            const picked = next[0];
            if (picked === "remaining" || picked === "tokens") {
              onTabChange(picked);
            }
          }}
        >
          <Toggle value="remaining">{t("usage.header.remaining")}</Toggle>
          <Toggle value="tokens">{t("usage.header.tokensCost")}</Toggle>
        </ToggleGroup>

        {presentProviders.length >= 2 || hasActiveFilter ? (
          <Menu>
            <MenuTrigger
              render={
                <Button
                  size="sm"
                  variant="outline"
                  data-usage-provider-filter=""
                  aria-label={t("usage.header.filterProviders")}
                  className="text-xs font-normal"
                />
              }
            >
              <span>{filterLabel}</span>
              <ChevronDownIcon className="size-3.5 opacity-70" aria-hidden />
            </MenuTrigger>
            <MenuPopup align="end">
              {presentProviders.map((kind) => {
                const meta = PROVIDER_PRESENTATION[kind];
                return (
                  <MenuCheckboxItem
                    key={kind}
                    checked={!hiddenProviders.has(kind)}
                    onCheckedChange={() => onToggleProvider(kind)}
                  >
                    <span className="inline-flex items-center gap-2">
                      <span
                        aria-hidden
                        className="size-2 shrink-0 rounded-full"
                        style={{ backgroundColor: meta.color }}
                      />
                      <span>{meta.label}</span>
                    </span>
                  </MenuCheckboxItem>
                );
              })}
              {hasActiveFilter ? (
                <>
                  <MenuSeparator />
                  <MenuItem onClick={onClearProviderFilters}>{t("usage.header.showProviders")}</MenuItem>
                </>
              ) : null}
            </MenuPopup>
          </Menu>
        ) : null}

        <Button
          size="icon-sm"
          variant="ghost"
          aria-label={t("usage.header.refresh")}
          aria-busy={refreshing}
          disabled={refreshing}
          onClick={onRefresh}
        >
          <RefreshIcon size="sm" refreshing={refreshing} />
        </Button>
      </div>
    </header>
  );
}
