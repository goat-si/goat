// GOAT 2 seam (P6-U #6E): Live Usage Dashboard mounting verbatim-lifted GOAT 1 usage components
// (LimitWindows, UsageShareBar, PROVIDER_PRESENTATION, tokenTypeSegments, usagePagePreferences,
// usagePriceForm, usageFormat) over GOAT 2's live W4-1 ProviderUsage + hostState.cards[*].contextUsage.
import { useCallback, useMemo, useState } from "react";
import type { ServerProviderEntry, ThreadCard } from "@goat2/contracts-rs";
import type { TimestampFormat, UsageModelPriceOverride, UsageProviderKind } from "@goat/contracts";
import {
  formatCount,
  formatPercent,
  formatTokens,
  formatUsd,
} from "@goat/shared/usageFormat";
import {
  ChevronRightIcon,
  InfoIcon,
  PlusIcon,
  RotateCcwIcon,
  XIcon,
} from "~/components/solar";
import { ProviderInstanceIcon } from "../../../components/chat/ProviderInstanceIcon";
import { RedactedSensitiveText } from "../../../components/settings/RedactedSensitiveText";
import { Badge } from "../../../components/ui/badge";
import { Button } from "../../../components/ui/button";
import { Input } from "../../../components/ui/input";
import { Label } from "../../../components/ui/label";
import { RefreshIcon } from "../../../components/ui/refresh-icon";
import { LimitWindows } from "../../../components/usage/UsageLimits";
import { UsageShareBar } from "../../../components/usage/UsageShareBar";
import { PROVIDER_PRESENTATION } from "../../../components/usage/usageProviders";
import {
  readUsagePagePreferences,
  saveUsagePagePreferences,
} from "../../../components/usage/usagePagePreferences";
import {
  isUsagePriceEdit,
  parseUsagePriceForm,
  USAGE_PRICE_FIELDS,
  usagePriceForm,
  type UsagePriceForm,
} from "../../../components/usage/usagePriceForm";
import { WorkspacePageContainer } from "../../../components/WorkspacePageContainer";
import { usePrimarySettings } from "../../../hooks/useSettings";
import { formatShortTimestamp } from "../../../timestampFormat";
import { cn } from "../../../lib/utils";
import {
  aggregateThreadTokenUsage,
  asV1DriverKind,
  availableUsageProviders,
  buildProviderUsageCards,
  isSafeOverrideKey,
  readLocalPriceOverrides,
  writeLocalPriceOverrides,
  type ProviderUsageCardModel,
  type ProviderUsageCardStatus,
  type TopThreadUsageRow,
} from "./usageData";
import "./usage.css";

export interface V1UsageScreenProps {
  readonly entries: ReadonlyArray<ServerProviderEntry> | null;
  readonly providersRefused: string | null;
  readonly cards: Readonly<Record<string, ThreadCard>>;
  readonly onRefreshProviders: () => Promise<void>;
  readonly onOpenThread: (threadId: string) => void;
  readonly onOpenProviderSettings?: (instanceId?: string) => void;
  /** Optional deterministic clock (tests & screenshot specs). */
  readonly now?: number;
}

const STATUS_BADGE: Record<
  ProviderUsageCardStatus,
  { readonly label: string; readonly variant: "success" | "error" | "warning" | "outline" | "secondary" }
> = {
  ready: { label: "Live", variant: "success" },
  exhausted: { label: "Limit reached", variant: "error" },
  stale: { label: "Stale", variant: "warning" },
  unavailable: { label: "Unavailable", variant: "outline" },
  unauthenticated: { label: "Sign in needed", variant: "warning" },
  no_reading: { label: "No reading", variant: "outline" },
  disabled: { label: "Disabled", variant: "secondary" },
};

function ProviderUsageCard({
  card,
  now,
  timestampFormat,
  onOpenSettings,
}: {
  readonly card: ProviderUsageCardModel;
  readonly now: number;
  readonly timestampFormat: TimestampFormat;
  readonly onOpenSettings?: ((instanceId: string) => void) | undefined;
}) {
  const badge = STATUS_BADGE[card.status];
  const title = card.displayName
    ? `${card.driverLabel} · ${card.displayName}`
    : card.driverLabel;
  const checkedLabel = card.checkedAt
    ? formatShortTimestamp(card.checkedAt, timestampFormat)
    : null;

  return (
    <article
      data-usage-provider-card={card.instanceId}
      className="flex flex-col gap-3 rounded-xl border border-border bg-card p-4"
    >
      <div className="flex flex-wrap items-start justify-between gap-3">
        <div className="flex min-w-0 items-center gap-2.5">
          <ProviderInstanceIcon
            driverKind={card.v1Driver}
            displayName={card.displayName ?? card.driverLabel}
            indicatorBackground="var(--card)"
            className="size-6 shrink-0"
            iconClassName="size-4 text-foreground/85"
          />
          <div className="min-w-0">
            <div className="flex flex-wrap items-center gap-2">
              <h3 className="truncate text-sm font-medium text-foreground">{title}</h3>
              <Badge variant={badge.variant}>{badge.label}</Badge>
            </div>
            {(card.accountLabel || card.accountEmail) ? (
              <div className="mt-0.5 flex flex-wrap items-center gap-x-2 gap-y-0.5 text-xs text-muted-foreground">
                {card.accountLabel ? <span>{card.accountLabel}</span> : null}
                {card.accountEmail ? (
                  <RedactedSensitiveText
                    value={card.accountEmail}
                    ariaLabel="Toggle account email visibility"
                    revealTooltip="Click to reveal email"
                    hideTooltip="Click to hide email"
                  />
                ) : null}
              </div>
            ) : null}
          </div>
        </div>
        <div className="flex items-center gap-2 text-xs text-muted-foreground">
          {checkedLabel ? (
            <span className="tabular-nums">Updated {checkedLabel}</span>
          ) : null}
          {onOpenSettings && (card.status === "unauthenticated" || card.status === "disabled") ? (
            <Button
              size="xs"
              variant="outline"
              onClick={() => onOpenSettings(card.instanceId)}
            >
              Configure
            </Button>
          ) : null}
        </div>
      </div>

      {card.windows.length > 0 ? (
        <div className="flex flex-col gap-1.5">
          <LimitWindows driver={card.v1Driver} windows={card.windows} now={now} />
          {card.statusMessage ? (
            <p className="text-xs text-muted-foreground">{card.statusMessage}</p>
          ) : null}
        </div>
      ) : (
        <p className="text-xs text-muted-foreground">
          {card.statusMessage ?? "No rate-limit reading reported yet."}
        </p>
      )}
    </article>
  );
}

function CompactProviderStatusRow({
  card,
  onOpenSettings,
}: {
  readonly card: ProviderUsageCardModel;
  readonly onOpenSettings?: ((instanceId: string) => void) | undefined;
}) {
  const badge = STATUS_BADGE[card.status];
  const title = card.displayName
    ? `${card.driverLabel} · ${card.displayName}`
    : card.driverLabel;
  return (
    <div
      data-usage-provider-card={card.instanceId}
      className="flex items-center justify-between gap-2.5 rounded-lg border border-border/70 bg-card/60 px-3 py-2"
    >
      <div className="flex min-w-0 items-center gap-2">
        <ProviderInstanceIcon
          driverKind={card.v1Driver}
          displayName={card.displayName ?? card.driverLabel}
          indicatorBackground="var(--card)"
          className="size-5 shrink-0"
          iconClassName="size-3.5 text-foreground/80"
        />
        <div className="min-w-0">
          <div className="flex items-center gap-1.5">
            <span className="truncate text-xs font-medium text-foreground">{title}</span>
            <Badge variant={badge.variant} size="sm">{badge.label}</Badge>
          </div>
          {card.accountLabel ? (
            <span className="block truncate text-[11px] text-muted-foreground">
              {card.accountLabel}
            </span>
          ) : null}
        </div>
      </div>
      {onOpenSettings && (card.status === "unauthenticated" || card.status === "disabled") ? (
        <Button size="xs" variant="outline" onClick={() => onOpenSettings(card.instanceId)}>
          Configure
        </Button>
      ) : null}
    </div>
  );
}

function SummaryMetric({
  label,
  value,
  hint,
}: {
  readonly label: string;
  readonly value: string;
  readonly hint?: string | undefined;
}) {
  return (
    <div className="flex flex-col gap-1 rounded-xl border border-border bg-card px-4 py-3">
      <span className="text-xs text-muted-foreground">{label}</span>
      <span className="text-lg font-semibold tracking-tight text-foreground tabular-nums">
        {value}
      </span>
      {hint ? <span className="text-xs text-muted-foreground">{hint}</span> : null}
    </div>
  );
}

function TopThreadRow({
  row,
  onOpen,
}: {
  readonly row: TopThreadUsageRow;
  readonly onOpen: (threadId: string) => void;
}) {
  return (
    <li className="list-none">
      <button
        type="button"
        data-usage-thread-row={row.threadId}
        onClick={() => onOpen(row.threadId)}
        className="flex w-full items-center gap-3 rounded-lg px-3 py-2 text-left transition-colors hover:bg-accent/60 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
      >
        <ProviderInstanceIcon
          driverKind={asV1DriverKind(row.driver)}
          displayName={row.providerLabel}
          indicatorBackground="var(--card)"
          className="size-5 shrink-0"
          iconClassName="size-3.5 text-foreground/80"
        />
        <div className="min-w-0 flex-1">
          <div className="flex items-center gap-2">
            <span className="truncate text-sm font-medium text-foreground">{row.title}</span>
            {row.archived ? <Badge variant="outline" size="sm">Archived</Badge> : null}
          </div>
          <div className="flex flex-wrap items-center gap-x-2 text-xs text-muted-foreground">
            <span>{row.providerLabel}</span>
            <span aria-hidden>·</span>
            <span className="truncate font-mono text-[11px]">{row.model}</span>
            {row.contextPercent !== null ? (
              <>
                <span aria-hidden>·</span>
                <span className="tabular-nums">
                  {Math.round(row.contextPercent)}% context
                </span>
              </>
            ) : null}
          </div>
        </div>
        <div className="flex shrink-0 items-center gap-3 text-right">
          <div className="flex flex-col items-end">
            <span className="text-sm font-medium text-foreground tabular-nums">
              {formatTokens(row.totalTokens)}
            </span>
            {row.costUsd !== null ? (
              <span className="text-xs text-muted-foreground tabular-nums">
                {row.costEstimated ? "~" : ""}
                {formatUsd(row.costUsd)}
              </span>
            ) : null}
          </div>
          <ChevronRightIcon className="size-4 text-muted-foreground" aria-hidden />
        </div>
      </button>
    </li>
  );
}

function LocalPriceOverridesSection({
  overrides,
  suggestedModels,
  onSave,
  onDelete,
  onResetAll,
}: {
  readonly overrides: Readonly<Record<string, UsageModelPriceOverride>>;
  readonly suggestedModels: ReadonlyArray<string>;
  readonly onSave: (model: string, price: UsageModelPriceOverride) => void;
  readonly onDelete: (model: string) => void;
  readonly onResetAll: () => void;
}) {
  const [form, setForm] = useState<UsagePriceForm>(() => usagePriceForm());
  const [formError, setFormError] = useState<string | null>(null);
  const [expanded, setExpanded] = useState(() => Object.keys(overrides).length > 0);
  const entries = useMemo(
    () => Object.entries(overrides).sort(([a], [b]) => a.localeCompare(b)),
    [overrides],
  );

  const handleFieldChange = (
    key: (typeof USAGE_PRICE_FIELDS)[number]["key"],
    next: string,
  ) => {
    setForm((prev) => {
      if (!isUsagePriceEdit(prev[key], next)) return prev;
      return { ...prev, [key]: next };
    });
    setFormError(null);
  };

  const handleSubmit = (event: React.FormEvent) => {
    event.preventDefault();
    const parsed = parseUsagePriceForm(form);
    if (!parsed || !isSafeOverrideKey(parsed.model)) {
      setFormError("Enter a valid model ID and non-negative Input and Output USD / 1M token rates.");
      return;
    }
    onSave(parsed.model, parsed.price);
    setForm(usagePriceForm());
    setFormError(null);
  };

  const editExisting = (model: string, price: UsageModelPriceOverride) => {
    setExpanded(true);
    setForm(usagePriceForm(model, price));
    setFormError(null);
  };

  const quickFillModel = (model: string) => {
    setExpanded(true);
    const existing =
      isSafeOverrideKey(model) && Object.hasOwn(overrides, model) ? overrides[model] : undefined;
    setForm(usagePriceForm(model, existing));
    setFormError(null);
  };

  return (
    <section
      aria-label="Custom price overrides"
      data-usage-price-overrides=""
      className="flex flex-col gap-3 rounded-xl border border-border bg-card p-4"
    >
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="space-y-0.5">
          <div className="flex items-center gap-2">
            <h2 className="text-sm font-medium text-foreground">Custom price overrides</h2>
            <Badge variant="outline" size="sm">
              {entries.length === 0 ? "Local" : `${entries.length} saved`}
            </Badge>
          </div>
          <p className="text-xs text-muted-foreground">
            Override USD per 1M tokens locally on this device to estimate active thread spend.
          </p>
        </div>
        <div className="flex items-center gap-2">
          {entries.length > 0 ? (
            <Button size="xs" variant="ghost-muted" onClick={onResetAll}>
              <RotateCcwIcon className="size-3.5" aria-hidden />
              Clear all
            </Button>
          ) : null}
          <Button
            size="xs"
            variant="outline"
            onClick={() => setExpanded((open) => !open)}
          >
            <PlusIcon className="size-3.5" aria-hidden />
            {expanded ? "Hide editor" : "Add override"}
          </Button>
        </div>
      </div>

      {entries.length > 0 ? (
        <div className="overflow-x-auto rounded-lg border border-border/70">
          <table className="w-full border-collapse text-xs">
            <thead>
              <tr className="border-b border-border/70 bg-muted/35 text-left text-muted-foreground">
                <th scope="col" className="px-3 py-2 font-medium">Model</th>
                <th scope="col" className="px-3 py-2 text-right font-medium">Input / 1M</th>
                <th scope="col" className="px-3 py-2 text-right font-medium">Output / 1M</th>
                <th scope="col" className="px-3 py-2 text-right font-medium">Cache read / 1M</th>
                <th scope="col" className="px-3 py-2 text-right font-medium">Actions</th>
              </tr>
            </thead>
            <tbody>
              {entries.map(([model, price]) => (
                <tr key={model} className="border-t border-border/50">
                  <td className="px-3 py-2 font-mono text-[11px] text-foreground">{model}</td>
                  <td className="px-3 py-2 text-right tabular-nums text-foreground">
                    {formatUsd(price.inputCostPerMillionTokens)}
                  </td>
                  <td className="px-3 py-2 text-right tabular-nums text-foreground">
                    {formatUsd(price.outputCostPerMillionTokens)}
                  </td>
                  <td className="px-3 py-2 text-right tabular-nums text-muted-foreground">
                    {price.cacheReadCostPerMillionTokens !== undefined
                      ? formatUsd(price.cacheReadCostPerMillionTokens)
                      : "Same as input"}
                  </td>
                  <td className="px-3 py-2 text-right">
                    <div className="inline-flex items-center gap-1">
                      <Button
                        size="xs"
                        variant="ghost-muted"
                        onClick={() => editExisting(model, price)}
                      >
                        Edit
                      </Button>
                      <Button
                        size="icon-xs"
                        variant="ghost-destructive"
                        aria-label={`Remove price override for ${model}`}
                        onClick={() => onDelete(model)}
                      >
                        <XIcon className="size-3.5" aria-hidden />
                      </Button>
                    </div>
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      ) : null}

      {expanded ? (
        <form onSubmit={handleSubmit} className="flex flex-col gap-3 border-t border-border/60 pt-3">
          {suggestedModels.length > 0 ? (
            <div className="flex flex-wrap items-center gap-1.5 text-xs text-muted-foreground">
              <span>Active models:</span>
              {suggestedModels.slice(0, 6).map((model) => (
                <button
                  key={model}
                  type="button"
                  onClick={() => quickFillModel(model)}
                  className="rounded-md border border-border bg-background px-2 py-0.5 font-mono text-[11px] text-foreground transition-colors hover:bg-accent"
                >
                  {model}
                </button>
              ))}
            </div>
          ) : null}
          <div className="grid grid-cols-1 gap-3 sm:grid-cols-5">
            <div className="flex flex-col gap-1 sm:col-span-2">
              <Label htmlFor="usage-price-model" className="text-xs text-muted-foreground">
                Model ID
              </Label>
              <Input
                id="usage-price-model"
                size="sm"
                placeholder="e.g. gpt-6.1-sol"
                value={form.model}
                onChange={(e) => {
                  setForm((prev) => ({ ...prev, model: e.target.value }));
                  setFormError(null);
                }}
              />
            </div>
            {USAGE_PRICE_FIELDS.slice(0, 3).map((field) => (
              <div key={field.key} className="flex flex-col gap-1">
                <Label
                  htmlFor={`usage-price-${field.key}`}
                  className="text-xs text-muted-foreground"
                >
                  {field.label} ($/1M){field.optional ? " · opt" : ""}
                </Label>
                <Input
                  id={`usage-price-${field.key}`}
                  size="sm"
                  inputMode="decimal"
                  placeholder={field.optional ? "Input rate" : "0.00"}
                  value={form[field.key]}
                  onChange={(e) => handleFieldChange(field.key, e.target.value)}
                />
              </div>
            ))}
          </div>
          {formError ? (
            <p role="alert" className="text-xs text-destructive-foreground">
              {formError}
            </p>
          ) : null}
          <div className="flex items-center justify-end gap-2">
            <Button
              type="button"
              size="xs"
              variant="ghost-muted"
              onClick={() => {
                setForm(usagePriceForm());
                setFormError(null);
              }}
            >
              Reset
            </Button>
            <Button type="submit" size="xs">
              Save override
            </Button>
          </div>
        </form>
      ) : null}
    </section>
  );
}

export function V1UsageScreen({
  entries,
  providersRefused,
  cards,
  onRefreshProviders,
  onOpenThread,
  onOpenProviderSettings,
  now: fixedNow,
}: V1UsageScreenProps) {
  const timestampFormat = usePrimarySettings((settings) => settings.timestampFormat);
  const [refreshTickNow, setRefreshTickNow] = useState<number>(() => fixedNow ?? Date.now());
  const now = fixedNow ?? refreshTickNow;

  const [hiddenProviders, setHiddenProviders] = useState<ReadonlySet<UsageProviderKind>>(() => {
    const prefs = readUsagePagePreferences();
    return new Set(prefs.hiddenProviders ?? []);
  });
  const [priceOverrides, setPriceOverrides] = useState<Record<string, UsageModelPriceOverride>>(
    () => readLocalPriceOverrides(),
  );
  const [refreshing, setRefreshing] = useState(false);
  const [refreshError, setRefreshError] = useState<string | null>(null);

  const toggleProviderFilter = useCallback(
    (kind: UsageProviderKind) => {
      const next = new Set(hiddenProviders);
      if (next.has(kind)) next.delete(kind);
      else next.add(kind);
      setHiddenProviders(next);
      const currentPrefs = readUsagePagePreferences();
      saveUsagePagePreferences({
        ...currentPrefs,
        hiddenProviders: [...next],
      });
    },
    [hiddenProviders],
  );

  const clearProviderFilters = useCallback(() => {
    setHiddenProviders(new Set());
    const currentPrefs = readUsagePagePreferences();
    saveUsagePagePreferences({ ...currentPrefs, hiddenProviders: [] });
  }, []);

  const handleRefresh = useCallback(async () => {
    if (refreshing) return;
    setRefreshing(true);
    setRefreshError(null);
    try {
      await onRefreshProviders();
      if (fixedNow === undefined) setRefreshTickNow(Date.now());
    } catch (error) {
      setRefreshError(error instanceof Error ? error.message : "Could not refresh provider limits.");
    } finally {
      setRefreshing(false);
    }
  }, [fixedNow, onRefreshProviders, refreshing]);

  const handleSaveOverride = useCallback(
    (model: string, price: UsageModelPriceOverride) => {
      const trimmed = model.trim();
      if (!isSafeOverrideKey(trimmed)) return;
      const next: Record<string, UsageModelPriceOverride> = { ...priceOverrides };
      Object.defineProperty(next, trimmed, {
        value: price,
        enumerable: true,
        writable: true,
        configurable: true,
      });
      setPriceOverrides(next);
      writeLocalPriceOverrides(next);
    },
    [priceOverrides],
  );

  const handleDeleteOverride = useCallback(
    (model: string) => {
      const next: Record<string, UsageModelPriceOverride> = {};
      for (const [key, value] of Object.entries(priceOverrides)) {
        if (key === model || !isSafeOverrideKey(key)) continue;
        Object.defineProperty(next, key, {
          value,
          enumerable: true,
          writable: true,
          configurable: true,
        });
      }
      setPriceOverrides(next);
      writeLocalPriceOverrides(next);
    },
    [priceOverrides],
  );

  const handleResetOverrides = useCallback(() => {
    setPriceOverrides({});
    writeLocalPriceOverrides({});
  }, []);

  const presentProviders = useMemo(
    () => availableUsageProviders(entries, cards),
    [entries, cards],
  );
  const providerCards = useMemo(
    () => buildProviderUsageCards(entries ?? [], now, hiddenProviders),
    [entries, now, hiddenProviders],
  );
  const breakdown = useMemo(
    () => aggregateThreadTokenUsage(cards, entries, priceOverrides, hiddenProviders),
    [cards, entries, priceOverrides, hiddenProviders],
  );

  const reportingCards = useMemo(
    () => providerCards.filter((card) => card.windows.length > 0 || card.status === "unavailable"),
    [providerCards],
  );
  const idleCards = useMemo(
    () => providerCards.filter((card) => card.windows.length === 0 && card.status !== "unavailable"),
    [providerCards],
  );
  const reportingCount = providerCards.filter((card) => card.windows.length > 0).length;
  const activeModels = useMemo(
    () => [...new Set(breakdown.models.map((row) => row.model))],
    [breakdown.models],
  );

  return (
    <div
      data-goat2-usage=""
      className="flex h-full min-h-0 flex-1 flex-col overflow-hidden bg-background text-foreground"
    >
      <header className="flex shrink-0 flex-wrap items-center justify-between gap-3 border-b border-border px-5 py-3 sm:px-6">
        <div className="min-w-0 space-y-0.5">
          <h1 className="text-base font-semibold tracking-tight text-foreground">Usage</h1>
          <p className="text-xs text-muted-foreground tabular-nums">
            {reportingCount > 0
              ? `${formatCount(reportingCount)} ${reportingCount === 1 ? "provider" : "providers"} reporting live limits`
              : `${formatCount(providerCards.length)} ${providerCards.length === 1 ? "provider" : "providers"} tracked`}
            {" · "}
            {breakdown.totalTokens > 0
              ? `${formatTokens(breakdown.totalTokens)} tokens across ${formatCount(breakdown.threadCount)} ${breakdown.threadCount === 1 ? "thread" : "threads"}`
              : "No active thread token snapshots yet"}
          </p>
        </div>

        <div className="flex flex-wrap items-center gap-2">
          {presentProviders.length > 1 ? (
            <div
              role="group"
              aria-label="Filter providers"
              className="flex flex-wrap items-center gap-1"
            >
              {presentProviders.map((kind) => {
                const meta = PROVIDER_PRESENTATION[kind];
                const active = !hiddenProviders.has(kind);
                return (
                  <button
                    key={kind}
                    type="button"
                    aria-pressed={active}
                    onClick={() => toggleProviderFilter(kind)}
                    className={cn(
                      "inline-flex items-center gap-1.5 rounded-full border px-2.5 py-1 text-xs font-medium transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring",
                      active
                        ? "border-border bg-card text-foreground"
                        : "border-transparent bg-muted/50 text-muted-foreground opacity-65 hover:opacity-100",
                    )}
                  >
                    <span
                      aria-hidden
                      className="size-2 rounded-full"
                      style={{ backgroundColor: meta.color }}
                    />
                    {meta.label}
                  </button>
                );
              })}
              {hiddenProviders.size > 0 ? (
                <Button size="xs" variant="ghost-muted" onClick={clearProviderFilters}>
                  Show all
                </Button>
              ) : null}
            </div>
          ) : null}

          <Button
            size="sm"
            variant="outline"
            disabled={refreshing}
            aria-label="Refresh provider limits"
            aria-busy={refreshing}
            onClick={() => void handleRefresh()}
          >
            <RefreshIcon size="sm" refreshing={refreshing} />
            Refresh
          </Button>
        </div>
      </header>

      <main className="min-h-0 flex-1 overflow-y-auto">
        <WorkspacePageContainer width="wide" className="gap-8">
          {refreshError ? (
            <div
              role="alert"
              className="rounded-xl border border-destructive/30 bg-destructive/8 px-4 py-2.5 text-xs text-destructive-foreground"
            >
              {refreshError}
            </div>
          ) : null}

          {/* Section 1 — Live Provider Rate Limits */}
          <section aria-label="Live provider rate limits" className="flex flex-col gap-3">
            <div className="flex flex-wrap items-baseline justify-between gap-2">
              <div>
                <h2 className="text-sm font-semibold text-foreground">Provider rate limits</h2>
                <p className="text-xs text-muted-foreground">
                  Live window headroom, pace indicators, and reset countdowns reported by connected providers.
                </p>
              </div>
              {providerCards.length > 0 ? (
                <span className="text-xs text-muted-foreground tabular-nums">
                  {reportingCount}/{providerCards.length} reporting
                </span>
              ) : null}
            </div>

            {providersRefused ? (
              <div
                role="status"
                className="rounded-xl border border-border bg-card px-4 py-6 text-sm text-muted-foreground"
              >
                {providersRefused}
              </div>
            ) : entries === null ? (
              <div
                role="status"
                className="rounded-xl border border-border bg-card px-4 py-6 text-sm text-muted-foreground"
              >
                Loading live provider rate limits…
              </div>
            ) : providerCards.length === 0 ? (
              <div
                role="status"
                className="flex flex-wrap items-center justify-between gap-3 rounded-xl border border-border bg-card px-4 py-6 text-sm text-muted-foreground"
              >
                <span>
                  {hiddenProviders.size > 0
                    ? "All providers are currently filtered out."
                    : "No enabled providers yet. Enable a provider in Settings to track live rate limits."}
                </span>
                {hiddenProviders.size > 0 ? (
                  <Button size="xs" variant="outline" onClick={clearProviderFilters}>
                    Reset filters
                  </Button>
                ) : onOpenProviderSettings ? (
                  <Button size="xs" variant="outline" onClick={() => onOpenProviderSettings()}>
                    Open Providers
                  </Button>
                ) : null}
              </div>
            ) : (
              <div className="flex flex-col gap-3">
                {reportingCards.map((card) => (
                  <ProviderUsageCard
                    key={card.instanceId}
                    card={card}
                    now={now}
                    timestampFormat={timestampFormat}
                    onOpenSettings={onOpenProviderSettings}
                  />
                ))}
                {idleCards.length > 0 ? (
                  <div className="flex flex-col gap-2 pt-1">
                    {reportingCards.length > 0 ? (
                      <h3 className="text-xs font-medium text-muted-foreground">
                        Other connected providers (awaiting rate-limit reading)
                      </h3>
                    ) : null}
                    <div className="grid grid-cols-1 gap-2 sm:grid-cols-2 lg:grid-cols-3">
                      {idleCards.map((card) => (
                        <CompactProviderStatusRow
                          key={card.instanceId}
                          card={card}
                          onOpenSettings={onOpenProviderSettings}
                        />
                      ))}
                    </div>
                  </div>
                ) : null}
              </div>
            )}
          </section>

          {/* Section 2 — Live Active Thread Token Breakdown */}
          <section aria-label="Active thread token breakdown" className="flex flex-col gap-4">
            <div className="flex flex-wrap items-baseline justify-between gap-2">
              <div>
                <h2 className="text-sm font-semibold text-foreground">Active thread tokens</h2>
                <p className="text-xs text-muted-foreground">
                  Aggregated from live thread token snapshots on this host.
                </p>
              </div>
              {breakdown.threadCount > 0 ? (
                <span className="text-xs text-muted-foreground tabular-nums">
                  {formatCount(breakdown.threadCount)} of {formatCount(breakdown.totalCardCount)} threads reporting
                </span>
              ) : null}
            </div>

            <div className="grid grid-cols-2 gap-3 sm:grid-cols-4">
              <SummaryMetric
                label="Total tokens"
                value={breakdown.totalTokens > 0 ? formatTokens(breakdown.totalTokens) : "—"}
                hint={
                  breakdown.totalReasoningTokens > 0
                    ? `${formatTokens(breakdown.totalReasoningTokens)} reasoning`
                    : undefined
                }
              />
              <SummaryMetric
                label="Threads reporting"
                value={formatCount(breakdown.threadCount)}
                hint={`of ${formatCount(breakdown.totalCardCount)} total`}
              />
              <SummaryMetric
                label="Cache hit rate"
                value={
                  breakdown.cacheHitRate !== null
                    ? formatPercent(breakdown.cacheHitRate)
                    : "—"
                }
                hint={
                  breakdown.totalCachedInputTokens > 0
                    ? `${formatTokens(breakdown.totalCachedInputTokens)} cached`
                    : "No cache split reported"
                }
              />
              <SummaryMetric
                label={breakdown.hasEstimatedCost ? "Est. thread cost" : "Reported cost"}
                value={
                  breakdown.totalCostUsd !== null
                    ? `${breakdown.hasEstimatedCost ? "~" : ""}${formatUsd(breakdown.totalCostUsd)}`
                    : "—"
                }
                hint={
                  breakdown.hasEstimatedCost
                    ? "Includes local price overrides"
                    : breakdown.totalCostUsd !== null
                      ? "From provider snapshots"
                      : "Add price overrides below"
                }
              />
            </div>

            {breakdown.totalTokens > 0 ? (
              <div className="flex flex-col gap-5 rounded-xl border border-border bg-card p-4">
                <UsageShareBar
                  label="Tokens by provider"
                  segments={breakdown.providerSegments}
                  format={formatTokens}
                />
                <UsageShareBar
                  label="Token types"
                  segments={breakdown.tokenTypeSegments}
                  format={formatTokens}
                />
              </div>
            ) : (
              <div
                role="status"
                className="rounded-xl border border-border bg-card px-4 py-6 text-sm text-muted-foreground"
              >
                No threads have reported token usage yet. Run a turn in any thread to populate live token breakdowns.
              </div>
            )}

            {breakdown.models.length > 0 ? (
              <div className="overflow-hidden rounded-xl border border-border bg-card">
                <div className="border-b border-border/70 px-4 py-2.5">
                  <h3 className="text-xs font-medium text-foreground">By model</h3>
                </div>
                <div className="overflow-x-auto">
                  <table className="w-full border-collapse text-xs">
                    <thead>
                      <tr className="border-b border-border/60 bg-muted/35 text-left text-muted-foreground">
                        <th scope="col" className="px-4 py-2 font-medium">Model</th>
                        <th scope="col" className="px-3 py-2 font-medium">Provider</th>
                        <th scope="col" className="px-3 py-2 text-right font-medium">Threads</th>
                        <th scope="col" className="px-3 py-2 text-right font-medium">Tokens</th>
                        <th scope="col" className="px-3 py-2 text-right font-medium">Cache hit</th>
                        <th scope="col" className="px-4 py-2 text-right font-medium">Cost</th>
                      </tr>
                    </thead>
                    <tbody>
                      {breakdown.models.map((row) => (
                        <tr key={row.key} className="border-t border-border/50">
                          <td className="px-4 py-2 font-mono text-[11px] text-foreground">
                            {row.model}
                          </td>
                          <td className="px-3 py-2 text-muted-foreground">{row.providerLabel}</td>
                          <td className="px-3 py-2 text-right tabular-nums text-muted-foreground">
                            {formatCount(row.threadCount)}
                          </td>
                          <td className="px-3 py-2 text-right font-medium tabular-nums text-foreground">
                            {formatTokens(row.totalTokens)}
                          </td>
                          <td className="px-3 py-2 text-right tabular-nums text-muted-foreground">
                            {row.cacheHitRate !== null ? formatPercent(row.cacheHitRate) : "—"}
                          </td>
                          <td className="px-4 py-2 text-right tabular-nums text-foreground">
                            {row.costUsd !== null
                              ? `${row.costEstimated ? "~" : ""}${formatUsd(row.costUsd)}`
                              : "—"}
                          </td>
                        </tr>
                      ))}
                    </tbody>
                  </table>
                </div>
              </div>
            ) : null}

            {breakdown.topThreads.length > 0 ? (
              <div className="rounded-xl border border-border bg-card p-3">
                <div className="flex items-baseline justify-between px-3 pb-2">
                  <h3 className="text-xs font-medium text-foreground">Top threads by tokens</h3>
                  <span className="text-xs text-muted-foreground">Click a thread to jump in</span>
                </div>
                <ul aria-label="Top threads by tokens" className="flex flex-col gap-0.5">
                  {breakdown.topThreads.slice(0, 12).map((row) => (
                    <TopThreadRow key={row.threadId} row={row} onOpen={onOpenThread} />
                  ))}
                </ul>
              </div>
            ) : null}
          </section>

          {/* Section 3 — Local Custom Price Overrides */}
          <LocalPriceOverridesSection
            overrides={priceOverrides}
            suggestedModels={activeModels}
            onSave={handleSaveOverride}
            onDelete={handleDeleteOverride}
            onResetAll={handleResetOverrides}
          />

          {/* Honest P6-U Backend Disclosure */}
          <aside
            aria-label="Historical usage availability"
            data-usage-history-notice=""
            className="flex items-start gap-2.5 rounded-xl border border-border/70 bg-muted/35 px-4 py-3 text-xs text-muted-foreground"
          >
            <InfoIcon className="mt-0.5 size-4 shrink-0 text-muted-foreground" aria-hidden />
            <div className="space-y-0.5">
              <p className="font-medium text-foreground/90">
                Multi-day historical spend &amp; transcript charts are coming with P6-U
              </p>
              <p>
                This dashboard shows live provider rate limits and current host thread token snapshots.
                24h / 7d / 30d / 90d historical CLI transcript aggregation and daily cost charts will arrive
                once the Rust <span className="font-mono">UsageService</span> backend lands.
              </p>
            </div>
          </aside>
        </WorkspacePageContainer>
      </main>
    </div>
  );
}
