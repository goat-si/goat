import { useWebT } from "../i18n/index.ts";
import type { UsageProviderKind } from "@goat2/contracts";
import { formatCount, formatTokens } from "./usageNumberFormat";
import { ChevronDownIcon } from "~/components/solar";
import { Button } from "../components/ui/button";
import {
  Menu,
  MenuCheckboxItem,
  MenuItem,
  MenuPopup,
  MenuSeparator,
  MenuTrigger,
} from "../components/ui/menu";
import { RefreshIcon } from "../components/ui/refresh-icon";
import { toggleVariants } from "../components/ui/toggle";
import { Toggle, ToggleGroup } from "../components/ui/toggle-group";
import { cn } from "../lib/utils";
import { PROVIDER_PRESENTATION } from "../components/usage/usageProviders";

export type UsageTab = "remaining" | "tokens";

export interface UsageHeaderProps {
  readonly loading: boolean;
  readonly reportingCount: number;
  readonly eligibleCount: number;
  readonly totalTokens: number;
  readonly threadCount: number;
  readonly countUnit?: "thread" | "session";
  readonly countTruncated?: boolean;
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
  /** Hide view toggle and provider dropdown when UsageSidebar already hosts them. */
  readonly hideNavigationControls?: boolean;
  /** Optional subtitle override (e.g. multi-machine account summary). */
  readonly fleetSummary?: string | null;
  /** Optional active machine scope label shown beside the heading. */
  readonly scopeLabel?: string | null;
}

export function UsageHeader({
  loading,
  reportingCount,
  eligibleCount,
  totalTokens,
  threadCount,
  countUnit = "thread",
  countTruncated = false,
  tokenStatus = "ready",
  tab,
  onTabChange,
  presentProviders,
  hiddenProviders,
  onToggleProvider,
  onClearProviderFilters,
  refreshing,
  onRefresh,
  hideNavigationControls = false,
  fleetSummary = null,
  scopeLabel = null,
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
        ? (threadCount === 1 && !countTruncated ? "usage.header.sessionOne" : "usage.header.sessionOther")
        : (threadCount === 1 && !countTruncated ? "usage.header.threadOne" : "usage.header.threadOther"),
      { tokens: formatTokens(totalTokens), count: countTruncated ? `${formatCount(threadCount)}+` : formatCount(threadCount) })
    : t(countUnit === "session" ? "usage.header.noRangeUsage" : "usage.header.noThreadTokens");
  const visibleProviderCount = presentProviders.filter((kind) => !hiddenProviders.has(kind)).length;
  const hasActiveFilter = visibleProviderCount < presentProviders.length;
  // The filter keeps its place with one provider or none (disabled), so the header controls never shift.
  const canFilterProviders = presentProviders.length >= 2 || hasActiveFilter;
  const filterLabel = !hasActiveFilter
    ? t("usage.header.allProviders")
    : t("usage.header.filteredProviders", { visible: formatCount(visibleProviderCount), total: formatCount(presentProviders.length) });

  return (
    <header className="flex shrink-0 flex-wrap items-center justify-between gap-3 border-b border-border/70 px-5 py-3.5 sm:px-6">
      <div className="min-w-0 space-y-0.5">
        <div className="flex items-center gap-2">
          <h1 className="text-base font-semibold tracking-tight text-foreground">{t("nav.usage")}</h1>
          {scopeLabel ? (
            <>
              <span aria-hidden className="text-muted-foreground/60">·</span>
              <span className="truncate text-sm font-medium text-muted-foreground">{scopeLabel}</span>
            </>
          ) : null}
        </div>
        <p className="truncate text-xs text-muted-foreground tabular-nums">
          {fleetSummary ? (
            fleetSummary
          ) : (
            <>
              {providerSummary}
              {" · "}
              {tokenSummary}
            </>
          )}
        </p>
      </div>

      {/* One control grammar: the view switch and the provider filter share the recessed segmented tray (28px), the
          refresh action is a 28px ghost icon. */}
      <div className="flex flex-wrap items-center gap-2" data-usage-header-controls="">
        {!hideNavigationControls ? (
          <>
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

            <div className="flex w-fit rounded-lg bg-input/40 p-0.5" data-usage-provider-filter-tray="">
              <Menu>
                <MenuTrigger
                  disabled={!canFilterProviders}
                  data-usage-provider-filter=""
                  aria-label={t("usage.header.filterProviders")}
                  className={cn(
                    toggleVariants({ variant: "segmented", size: "segmented" }),
                    "gap-1.5 data-popup-open:bg-background data-popup-open:text-foreground dark:data-popup-open:bg-input/72",
                  )}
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
            </div>
          </>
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
