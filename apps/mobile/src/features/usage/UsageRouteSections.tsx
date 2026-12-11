import type { EnvironmentId, UsageProviderKind } from "@goat2/contracts";
import {
  isModelCostUnknown,
  type DailyTotals,
  type MergedUsage,
  type ModelTotals,
} from "@goat2/shared/usageMerge";
import {
  formatCount,
  formatDayShort,
  formatHourShort,
  formatPercent,
  formatTokens,
  formatUsd,
} from "@goat2/shared/usageFormat";
import { useState, type ReactNode } from "react";
import { View } from "react-native";
import Animated, { FadeIn, ReduceMotion } from "react-native-reanimated";

import { ProviderIcon } from "../../components/ProviderIcon";
import { AppActivityIndicator } from "../../components/ui/AppActivityIndicator";
import { AppText as Text } from "../../components/ui/AppText";
import { Button } from "../../components/ui/Button";
import { useSafeGT } from "../../i18n/safeGT";
import { useReduceMotionEnabled } from "../../lib/appState";
import { cn } from "../../lib/cn";
import { serverEnvironment } from "../../state/server";
import type { EnvironmentUsageStatus } from "../../state/usage";
import { useAtomCommand } from "../../state/use-atom-command";
import { SettingsSection } from "../settings/components/SettingsSection";
import type { LedgerHeatmap } from "@goat2/client-runtime/goat2/usage-ledger";
import { UsageDailyChart, type UsageChartKind } from "./UsageDailyChart";
import { UsageTokenHeatmap } from "./UsageTokenHeatmap";
import type { UsageChartMetric } from "./usageChartData";
import { PROVIDER_LABEL, useProviderColors, useUsageMixColors } from "./usageProviders";

const CHART_HEIGHT = 180;

export function UsageUpdating({
  busy,
  label,
  children,
}: {
  readonly busy: boolean;
  readonly label: string | null;
  readonly children: ReactNode;
}) {
  return (
    <View>
      <View className="gap-6" accessibilityState={{ busy }}>
        {children}
      </View>
      {label !== null ? (
        <Animated.View
          entering={FadeIn.delay(150).duration(150).reduceMotion(ReduceMotion.System)}
          accessibilityLiveRegion="polite"
          pointerEvents="none"
          className="absolute right-4 top-4 h-5 max-w-[55%] flex-row items-center gap-1.5"
        >
          <AppActivityIndicator size="small" colorClassName="accent-adaptive-sky-600-400" />
          <Text className="shrink text-sm text-adaptive-sky-600-400" numberOfLines={1}>
            {label}
          </Text>
        </Animated.View>
      ) : null}
    </View>
  );
}

/** Saved figures shown at half strength while they update. */
export function UsageDim({
  dimmed,
  className,
  children,
}: {
  readonly dimmed: boolean;
  readonly className?: string;
  readonly children: ReactNode;
}) {
  const reduceMotion = useReduceMotionEnabled();
  const dimStyle = {
    opacity: dimmed ? 0.5 : 1,
    transitionProperty: "opacity",
    transitionDuration: reduceMotion ? 0 : 150,
    transitionDelay: dimmed ? 150 : 0,
  } as const;
  return (
    <Animated.View style={dimStyle} className={className}>
      {children}
    </Animated.View>
  );
}

function CursorEnableAction({
  environmentId,
  label,
  onEnabled,
  buttonText,
}: {
  readonly environmentId: EnvironmentId;
  readonly label: string;
  readonly onEnabled: () => void;
  readonly buttonText?: string;
}) {
  const gt = useSafeGT();
  const updateSettings = useAtomCommand(serverEnvironment.updateSettings, {
    label: "enable Cursor account usage",
  });
  const [pending, setPending] = useState(false);
  const enable = async () => {
    setPending(true);
    const result = await updateSettings({
      environmentId,
      input: { patch: { cursorKeychainUsageEnabled: true } },
    }).finally(() => setPending(false));
    if (result._tag === "Success") onEnabled();
  };
  return (
    <Button
      label={buttonText ?? gt("Enable")}
      tone="primary"
      accessibilityLabel={gt("Enable Cursor usage from {label}", { label })}
      accessibilityHint={gt("Requires access to your Cursor login in macOS Keychain.")}
      disabled={pending}
      onPress={() => void enable()}
      loading={pending}
    />
  );
}

function CursorEnableRow({
  environmentId,
  label,
  showEnvironment,
  bordered,
  onEnabled,
}: {
  readonly environmentId: EnvironmentId;
  readonly label: string;
  readonly showEnvironment: boolean;
  readonly bordered: boolean;
  readonly onEnabled: () => void;
}) {
  const colors = useProviderColors();
  return (
    <View
      className={cn(
        "flex-row items-center justify-between gap-3 p-4",
        bordered && "border-t border-border-subtle",
      )}
    >
      <View className="min-w-0 flex-1 flex-row items-center gap-2">
        <View className="size-2.5 rounded-full" style={{ backgroundColor: colors.cursor }} />
        <Text className="shrink text-lg text-foreground">
          Cursor{showEnvironment ? ` · ${label}` : ""}
        </Text>
      </View>
      <CursorEnableAction environmentId={environmentId} label={label} onEnabled={onEnabled} />
    </View>
  );
}

export function CursorEnableLimits({
  environments,
  onEnabled,
}: {
  readonly environments: readonly EnvironmentUsageStatus[];
  readonly onEnabled: () => void;
}) {
  const gt = useSafeGT();
  return (
    <View className="gap-3">
      <View className="flex-row items-center gap-2 px-1">
        <ProviderIcon provider="cursor" size={18} />
        <Text className="text-base font-goat-medium text-foreground">Cursor</Text>
      </View>
      <View className="items-start gap-3 rounded-[24px] border-continuous bg-grouped-card p-4">
        <Text className="text-xs text-foreground-muted">
          {gt("Requires access to your Cursor login in macOS Keychain.")}
        </Text>
        <View className="flex-row flex-wrap gap-2">
          {environments.map((environment) => (
            <CursorEnableAction
              key={environment.environmentId}
              environmentId={environment.environmentId}
              label={environment.label}
              buttonText={
                environments.length > 1
                  ? gt("Enable on {label}", { label: environment.label })
                  : gt("Enable")
              }
              onEnabled={onEnabled}
            />
          ))}
        </View>
      </View>
    </View>
  );
}

export function ChartCard(props: {
  readonly merged: MergedUsage;
  readonly days: readonly string[];
  readonly daily: readonly DailyTotals[];
  readonly metric: UsageChartMetric;
  readonly sinceDay: string;
  readonly untilDay: string;
  readonly isPast24Hours: boolean;
  readonly timeZone: string;
  readonly periodOnlyModel?: ModelTotals;
  readonly periodLabel: string;
  /** Bars or stacked lines. */
  readonly kind?: UsageChartKind;
  /** The contribution calendar shown instead of the chart (30D, All). */
  readonly heatmap?: LedgerHeatmap | null;
  /** Names a column; with `axisLabels` for columns that are not days or ISO hours (a ledger's "00".."23"). */
  readonly formatLabel?: (key: string) => string;
  readonly axisLabels?: readonly [string, string];
  /** Heatmap / Line / Bar, at the top right of the card. */
  readonly viewControl?: ReactNode;
}) {
  const gt = useSafeGT();
  const { merged, metric } = props;
  const colors = useProviderColors();
  const hasActivity = props.daily.some((period) => period.totalTokens > 0);
  const heatmap = props.heatmap ?? null;
  const startLabel =
    props.axisLabels?.[0] ??
    (props.isPast24Hours
      ? formatHourShort(props.days[0] ?? "", props.timeZone)
      : formatDayShort(props.sinceDay));
  const endLabel =
    props.axisLabels?.[1] ??
    (props.isPast24Hours
      ? formatHourShort(props.days[props.days.length - 1] ?? "", props.timeZone)
      : formatDayShort(props.untilDay));

  return (
    <View className="gap-4 rounded-[24px] border-continuous bg-grouped-card p-4">
      <View className="flex-row items-start justify-between gap-3">
        <View className="min-w-0 shrink gap-0.5">
          <Text className="text-sm text-foreground-muted">
            {metric === "cost" ? gt("Raw token cost") : gt("Processed tokens")}
          </Text>
          <Text className="text-4xl font-goat-bold tabular-nums text-foreground">
            {metric === "cost" ? `${formatUsd(merged.costUsd)}*` : formatTokens(merged.totalTokens)}
          </Text>
          <Text className="text-sm text-foreground-muted">
            {metric === "cost"
              ? gt("* if billed at full API rate")
              : merged.sessions === 1
                ? gt("Across {count} session", { count: formatCount(merged.sessions) })
                : gt("Across {count} sessions", { count: formatCount(merged.sessions) })}
          </Text>
        </View>
        {props.viewControl ?? null}
      </View>

      {props.periodOnlyModel ? (
        <View className="gap-2">
          <View className="gap-2 rounded-xl bg-subtle p-4">
            <Text className="text-sm text-foreground">
              {gt("{model}, {period}", {
                model: props.periodOnlyModel.model,
                period: props.periodLabel,
              })}
            </Text>
            <Text
              className="text-lg font-goat-medium tabular-nums"
              style={{ color: colors[props.periodOnlyModel.provider] }}
            >
              {gt("{tokens} tokens", { tokens: formatTokens(merged.totalTokens) })} ·{" "}
              {isModelCostUnknown(props.periodOnlyModel)
                ? gt("Unpriced")
                : formatUsd(merged.costUsd)}
            </Text>
          </View>
          <Text className="text-xs text-foreground-muted">
            {gt("Daily usage by model isn't available yet. This shows the total for the period.")}
          </Text>
        </View>
      ) : heatmap !== null ? (
        <UsageTokenHeatmap heatmap={heatmap} metric={metric} />
      ) : hasActivity ? (
        <UsageDailyChart
          days={props.days}
          daily={props.daily}
          metric={metric}
          height={CHART_HEIGHT}
          kind={props.kind ?? "bar"}
          {...(props.formatLabel ? { formatLabel: props.formatLabel } : {})}
        />
      ) : (
        <View style={{ height: CHART_HEIGHT }} className="items-center justify-center">
          <Text className="text-base text-foreground-muted">
            {gt("No activity in this window.")}
          </Text>
        </View>
      )}

      {!props.periodOnlyModel && heatmap === null ? (
        <View className="gap-2">
          <View className="flex-row items-center justify-between">
            <Text className="text-xs text-foreground-tertiary">{startLabel}</Text>
            <Text className="text-xs text-foreground-tertiary">{endLabel}</Text>
          </View>
          <View className="flex-row flex-wrap items-center gap-x-4 gap-y-1">
            {merged.providers.map((provider) => (
              <View key={provider.provider} className="flex-row items-center gap-1.5">
                <View
                  className="size-2 rounded-full"
                  style={{ backgroundColor: colors[provider.provider] }}
                />
                <Text className="text-xs text-foreground-muted">
                  {PROVIDER_LABEL[provider.provider]}
                </Text>
              </View>
            ))}
          </View>
        </View>
      ) : null}
    </View>
  );
}

export function ProviderSection(props: {
  readonly merged: MergedUsage;
  readonly metric: UsageChartMetric;
  readonly cursorAccessEnvironments: readonly EnvironmentUsageStatus[];
  readonly showCursorEnvironment: boolean;
  readonly onCursorEnabled: () => void;
  readonly loading: (provider: UsageProviderKind) => boolean;
}) {
  const gt = useSafeGT();
  const { merged, metric } = props;
  const colors = useProviderColors();
  if (merged.providers.length === 0 && props.cursorAccessEnvironments.length === 0) return null;

  const ordered = [...merged.providers].sort((a, b) =>
    metric === "cost" ? b.costUsd - a.costUsd : b.totalTokens - a.totalTokens,
  );
  const rows: Array<
    | { readonly kind: "usage"; readonly provider: (typeof ordered)[number] }
    | { readonly kind: "enable"; readonly environment: EnvironmentUsageStatus }
  > = ordered.map((provider) => ({ kind: "usage", provider }));
  const cursorInsertAt =
    Math.max(
      ordered.findIndex((provider) => provider.provider === "codex"),
      ordered.findIndex((provider) => provider.provider === "claude"),
    ) + 1;
  rows.splice(
    cursorInsertAt,
    0,
    ...props.cursorAccessEnvironments.map((environment) => ({
      kind: "enable" as const,
      environment,
    })),
  );

  return (
    <SettingsSection title={gt("Providers")}>
      {rows.map((row, index) => {
        if (row.kind === "enable") {
          return (
            <CursorEnableRow
              key={`enable:${row.environment.environmentId}`}
              environmentId={row.environment.environmentId}
              label={row.environment.label}
              showEnvironment={props.showCursorEnvironment}
              bordered={index > 0}
              onEnabled={props.onCursorEnabled}
            />
          );
        }
        const provider = row.provider;
        const share = metric === "cost" ? provider.costShare : provider.tokenShare;
        return (
          <UsageDim
            key={provider.provider}
            dimmed={props.loading(provider.provider)}
            className={index === 0 ? "gap-2 p-4" : "gap-2 border-t border-border-subtle p-4"}
          >
            <View className="flex-row items-baseline justify-between gap-3">
              <View className="flex-row items-center gap-2">
                <View
                  className="size-2.5 rounded-full"
                  style={{ backgroundColor: colors[provider.provider] }}
                />
                <Text className="text-lg text-foreground">{PROVIDER_LABEL[provider.provider]}</Text>
              </View>
              <Text className="text-lg tabular-nums text-foreground">
                {metric === "cost"
                  ? formatUsd(provider.costUsd)
                  : formatTokens(provider.totalTokens)}
              </Text>
            </View>
            <View className="h-1 flex-row overflow-hidden rounded-full bg-subtle">
              <View
                className="h-full rounded-full"
                style={{ flex: share, backgroundColor: colors[provider.provider] }}
              />
              <View style={{ flex: 1 - share }} />
            </View>
            <Text className="text-sm text-foreground-muted">
              {metric === "cost"
                ? gt("{share} of cost · {tokens} tokens", {
                    share: formatPercent(share),
                    tokens: formatTokens(provider.totalTokens),
                  })
                : gt("{share} of tokens · {cost}", {
                    share: formatPercent(share),
                    cost: formatUsd(provider.costUsd),
                  })}
            </Text>
          </UsageDim>
        );
      })}
    </SettingsSection>
  );
}

export function TotalsSection(props: {
  readonly merged: MergedUsage;
  readonly isPast24Hours: boolean;
  readonly isSnapshot: boolean;
  readonly periodOnly?: boolean;
}) {
  const gt = useSafeGT();
  const { merged } = props;
  const activePeriods = (props.isPast24Hours ? merged.hourly : merged.daily).filter(
    (period) => period.totalTokens > 0,
  ).length;
  const periodAverage = activePeriods === 0 ? 0 : merged.totalTokens / activePeriods;
  const observedInput = merged.uncachedInputTokens + merged.cachedInputTokens;
  const cachedShare = observedInput === 0 ? 0 : merged.cachedInputTokens / observedInput;

  return (
    <SettingsSection title={gt("Totals")}>
      <View className="flex-row flex-wrap">
        <MetricCell
          label={gt("Processed tokens")}
          value={formatTokens(merged.totalTokens)}
          detail={
            props.periodOnly
              ? undefined
              : props.isSnapshot
                ? merged.sessions === 1
                  ? gt("Across {count} thread", { count: formatCount(merged.sessions) })
                  : gt("Across {count} threads", { count: formatCount(merged.sessions) })
                : props.isPast24Hours
                  ? gt("{tokens} per active hour", { tokens: formatTokens(periodAverage) })
                  : gt("{tokens} per active day", { tokens: formatTokens(periodAverage) })
          }
        />
        <MetricCell
          label={gt("Cache savings")}
          value={formatUsd(merged.costQuality.cacheSavingsUsd)}
          detail={
            merged.costUsd > 0
              ? gt("{ratio}x the raw cost", {
                  ratio: (merged.costQuality.cacheSavingsUsd / merged.costUsd).toFixed(1),
                })
              : gt("vs full input rates")
          }
        />
        <MetricCell
          label={gt("Cached input")}
          value={formatTokens(merged.cachedInputTokens)}
          detail={gt("{share} of observed input", { share: formatPercent(cachedShare) })}
        />
        <MetricCell
          label={gt("Uncached input")}
          value={formatTokens(merged.uncachedInputTokens)}
          detail={gt("{tokens} cache writes", { tokens: formatTokens(merged.cacheCreationTokens) })}
        />
        <MetricCell
          label={gt("Output")}
          value={formatTokens(merged.outputTokens)}
          detail={gt("incl. {tokens} reasoning", { tokens: formatTokens(merged.reasoningTokens) })}
        />
        <MetricCell
          label={gt("Unpriced")}
          value={formatPercent(merged.costQuality.unpricedShare)}
          detail={gt("of records, excluded from cost")}
        />
      </View>
    </SettingsSection>
  );
}

export function CostSection(props: { readonly merged: MergedUsage }) {
  const gt = useSafeGT();
  const { categoryCost, speedCost } = props.merged;
  const colors = useUsageMixColors();
  const byType = [
    { label: gt("Input"), value: categoryCost.input, color: colors.input },
    { label: gt("Cache read"), value: categoryCost.cacheRead, color: colors.cacheRead },
    { label: gt("Cache write"), value: categoryCost.cacheWrite, color: colors.cacheWrite },
    { label: gt("Output"), value: categoryCost.output, color: colors.output },
    {
      label: gt("Other"),
      value: categoryCost.unsplit >= 0.005 ? categoryCost.unsplit : 0,
      color: colors.other,
    },
  ];
  const bySpeed = [
    { label: gt("Standard"), value: speedCost.standard, color: colors.standard },
    { label: gt("Fast"), value: speedCost.fast, color: colors.fast },
    { label: gt("Ultrafast"), value: speedCost.ultrafast, color: colors.ultrafast },
  ];
  if (props.merged.costUsd <= 0) return null;

  return (
    <SettingsSection title={gt("Cost")}>
      <ShareBar label={gt("By type")} segments={byType} />
      {speedCost.fast + speedCost.ultrafast > 0 ? (
        <View className="border-t border-border-subtle">
          <ShareBar
            label={gt("By speed")}
            segments={bySpeed}
            aside={gt("{cost} premium", { cost: formatUsd(speedCost.premium) })}
          />
        </View>
      ) : null}
    </SettingsSection>
  );
}

function ShareBar(props: {
  readonly label: string;
  readonly segments: readonly { label: string; value: number; color: string }[];
  readonly aside?: string;
}) {
  const visible = props.segments.filter((segment) => segment.value > 0);
  if (visible.length === 0) return null;

  return (
    <View className="gap-3 p-4">
      <View className="flex-row items-baseline justify-between gap-3">
        <Text className="text-sm text-foreground-muted">{props.label}</Text>
        {props.aside ? (
          <Text className="text-sm tabular-nums text-foreground-muted">{props.aside}</Text>
        ) : null}
      </View>
      <View className="h-2 flex-row gap-0.5">
        {visible.map((segment) => (
          <View
            key={segment.label}
            className="h-full rounded-sm"
            style={{ flex: segment.value, backgroundColor: segment.color }}
          />
        ))}
      </View>
      <View className="flex-row flex-wrap gap-x-4 gap-y-1.5">
        {visible.map((segment) => (
          <View key={segment.label} className="flex-row items-center gap-1.5">
            <View className="size-2 rounded-sm" style={{ backgroundColor: segment.color }} />
            <Text className="text-sm text-foreground-muted">{segment.label}</Text>
            <Text className="text-sm tabular-nums text-foreground">{formatUsd(segment.value)}</Text>
          </View>
        ))}
      </View>
    </View>
  );
}

function MetricCell(props: {
  readonly label: string;
  readonly value: string;
  readonly detail?: string;
}) {
  return (
    <View className="w-1/2 gap-0.5 p-4">
      <Text className="text-sm text-foreground-muted">{props.label}</Text>
      <Text className="text-xl font-goat-medium tabular-nums text-foreground">{props.value}</Text>
      {props.detail !== undefined ? (
        <Text className="text-xs text-foreground-tertiary">{props.detail}</Text>
      ) : null}
    </View>
  );
}

export function ModelsSection(props: {
  readonly merged: MergedUsage;
  readonly metric: UsageChartMetric;
  readonly loading: (provider: UsageProviderKind) => boolean;
}) {
  const gt = useSafeGT();
  const { merged, metric } = props;
  const colors = useProviderColors();
  if (merged.models.length === 0) return null;

  const ordered = [...merged.models].sort((a, b) =>
    metric === "cost"
      ? b.costUsd - a.costUsd || b.totalTokens - a.totalTokens
      : b.totalTokens - a.totalTokens || b.costUsd - a.costUsd,
  );

  return (
    <SettingsSection title={gt("By model")}>
      {ordered.map((model, index) => (
        <UsageDim
          key={`${model.provider}:${model.model}`}
          dimmed={props.loading(model.provider)}
          className={
            index === 0
              ? "flex-row items-center gap-3 p-4"
              : "flex-row items-center gap-3 border-t border-border-subtle p-4"
          }
        >
          <View
            className="size-2.5 shrink-0 rounded-full"
            style={{ backgroundColor: colors[model.provider] }}
          />
          <View className="min-w-0 flex-1 gap-0.5">
            <Text className="text-base text-foreground" numberOfLines={1}>
              {model.model}
            </Text>
            <Text className="text-sm text-foreground-muted">
              {metric === "tokens"
                ? isModelCostUnknown(model)
                  ? gt("{share} of tokens · no known rates", {
                      share: formatPercent(model.tokenShare),
                    })
                  : gt("{share} of tokens · {cost}", {
                      share: formatPercent(model.tokenShare),
                      cost: formatUsd(model.costUsd),
                    })
                : isModelCostUnknown(model)
                  ? gt("no known rates · {tokens} tokens", {
                      tokens: formatTokens(model.totalTokens),
                    })
                  : gt("{share} of cost · {tokens} tokens", {
                      share: formatPercent(model.costShare),
                      tokens: formatTokens(model.totalTokens),
                    })}
            </Text>
          </View>
          <Text className="text-base tabular-nums text-foreground">
            {metric === "tokens"
              ? formatTokens(model.totalTokens)
              : isModelCostUnknown(model)
                ? gt("Unpriced")
                : formatUsd(model.costUsd)}
          </Text>
        </UsageDim>
      ))}
    </SettingsSection>
  );
}
