import type {
  ServerProviderEntry,
  ThreadCard,
  UsageLedgerAggregate,
  UsageLedgerBucket,
  UsageLedgerDailyRow,
  UsageLedgerModelRow,
  UsageLedgerProvider,
  UsageLedgerProviderRow,
  UsageLedgerSessionRow,
  UsageLedgerSnapshot,
  UsageLedgerWindow,
} from "@goat2/contracts-rs";
import type {
  UsageCostSource,
  UsageModelPriceOverride,
  UsageProviderKind,
} from "@goat2/contracts";
import {
  driverDisplayLabel,
  PROVIDER_LABELS,
  PROVIDER_ORDER,
  providerOrderRank,
} from "./drivers.ts";
import {
  buildLedgerDailyChartSeriesWithResolver,
  type LedgerChartSeries,
  type UsageLedgerRange,
} from "./ledgerChart.ts";
import { deriveQuarter90dBucket } from "./ledgerQuarter90d.ts";
import {
  buildLedgerHeatmapWithResolver,
  buildLedgerHourlyChartSeriesWithResolver,
  type LedgerHeatmap,
} from "./ledgerTimeline.ts";
import { isSafeOverrideKey } from "./priceOverrides.ts";
import {
  availableUsageProviders,
  type ModelUsageRow,
  type ProviderTokenShare,
  type SnapshotCategoryCost,
  type ThreadTokenBreakdown,
  type TopThreadUsageRow,
} from "./tokens.ts";

export type {
  UsageLedgerAggregate,
  UsageLedgerBucket,
  UsageLedgerDailyRow,
  UsageLedgerModelRow,
  UsageLedgerProvider,
  UsageLedgerProviderRow,
  UsageLedgerSessionRow,
  UsageLedgerSnapshot,
  UsageLedgerWindow,
};

export type { LedgerChartSeries, UsageLedgerRange };

export interface LedgerSessionRow extends TopThreadUsageRow {
  readonly isCliSession: boolean;
  readonly models: ReadonlyArray<string>;
  readonly eventCount: number;
}

export interface LedgerTokenBreakdown extends ThreadTokenBreakdown {
  readonly source: "ledger";
  readonly sessionCount: number;
  /** True when the host wire session list hit MAX_WIRE_SESSIONS (50), so total sessions may exceed sessionCount. */
  readonly sessionCountTruncated?: boolean;
  readonly eventCount: number;
  readonly totalCacheWriteTokens: number;
  readonly topThreads: ReadonlyArray<LedgerSessionRow>;
}

// Mirrors MAX_WIRE_SESSIONS in crates/goat2-host-engines/src/providers/usage_ledger/service.rs.
const MAX_WIRE_SESSIONS = 50;

const LEDGER_PROVIDER_TO_KIND: ReadonlyMap<string, UsageProviderKind> = new Map<
  string,
  UsageProviderKind
>([
  ["codex", "codex"],
  ["claude", "claude"],
  ["claudeagent", "claude"],
  ["claude-code", "claude"],
  ["grok", "grok"],
  ["cursor", "cursor"],
  ["opencode", "opencode"],
  ["antigravity", "antigravity"],
  ["pi", "pi"],
  ["omo", "omo"],
  ["muse", "muse"],
]);

const LEDGER_PROVIDER_TO_DRIVER: ReadonlyMap<string, string> = new Map<string, string>([
  ["codex", "codex"],
  ["claude", "claudeAgent"],
  ["claudeagent", "claudeAgent"],
  ["claude-code", "claudeAgent"],
  ["claudecloud", "claudeCloud"],
  ["claude-cloud", "claudeCloud"],
  ["gemini", "gemini"],
  ["grok", "grok"],
  ["cursor", "cursor"],
  ["opencode", "opencode"],
  ["antigravity", "antigravity"],
  ["aside", "aside"],
  ["fx", "fx"],
  ["pi", "pi"],
  ["omo", "omo"],
  ["mhc", "mhc"],
  ["muse", "muse"],
  ["acp", "acpRegistry"],
  ["acpregistry", "acpRegistry"],
  ["acp-registry", "acpRegistry"],
  ["acp_registry", "acpRegistry"],
  ["devin", "devinCloud"],
  ["devincloud", "devinCloud"],
  ["devin-cloud", "devinCloud"],
]);

const EXTRA_LEDGER_LABELS: ReadonlyMap<string, string> = new Map<string, string>([
  ["gemini", "Gemini CLI"],
  ["other", "Other"],
]);

const EMPTY_CATEGORY_COST = {
  input: 0,
  cacheRead: 0,
  cacheWrite: 0,
  output: 0,
  unsplit: 0,
} as const;

function isFiniteNonNegative(value: unknown): value is number {
  return typeof value === "number" && Number.isFinite(value) && value >= 0;
}

function nonNegative(value: unknown): number {
  return isFiniteNonNegative(value) ? value : 0;
}

function safeAddFinite(sum: number, delta: number): number {
  if (!Number.isFinite(delta) || delta <= 0) return sum;
  const next = sum + delta;
  return Number.isFinite(next) ? next : sum;
}

export function selectLedgerBucket(
  snapshot: UsageLedgerSnapshot,
  range: UsageLedgerRange,
  nowMs?: number,
): UsageLedgerBucket {
  switch (range) {
    case "today":
      return snapshot.today;
    case "7d":
      return snapshot.week7d;
    case "30d":
      return snapshot.month30d;
    case "90d":
      return snapshot.quarter90d ?? deriveQuarter90dBucket(snapshot, nowMs);
    case "all":
      return snapshot.all;
  }
}

export function ledgerProviderToUsageProviderKind(provider: string): UsageProviderKind | null {
  if (typeof provider !== "string") return null;
  const normalized = provider.trim().toLowerCase();
  return LEDGER_PROVIDER_TO_KIND.get(normalized) ?? null;
}

export function ledgerProviderToDriver(provider: string): string {
  if (typeof provider !== "string") return "other";
  const trimmed = provider.trim();
  if (trimmed.length === 0) return "other";
  return LEDGER_PROVIDER_TO_DRIVER.get(trimmed.toLowerCase()) ?? trimmed;
}

function ledgerProviderDisplayLabel(provider: string): string {
  const kind = ledgerProviderToUsageProviderKind(provider);
  if (kind !== null) return PROVIDER_LABELS[kind];
  const normalized = provider.trim().toLowerCase();
  const extra = EXTRA_LEDGER_LABELS.get(normalized);
  if (extra !== undefined) return extra;
  return driverDisplayLabel(ledgerProviderToDriver(provider));
}

export function buildLedgerDailyChartSeries(
  bucket: UsageLedgerBucket,
  hiddenProviders: ReadonlySet<UsageProviderKind> = new Set(),
  range: UsageLedgerRange = "7d",
  nowMs: number = Date.now(),
  timeZone?: string,
): LedgerChartSeries {
  return buildLedgerDailyChartSeriesWithResolver(
    bucket,
    ledgerProviderToUsageProviderKind,
    hiddenProviders,
    range,
    nowMs,
    timeZone,
  );
}

/** The today bucket by hour of the day ("00".."23"), or null when the host sent no hourly rows. */
export function buildLedgerHourlyChartSeries(
  bucket: UsageLedgerBucket,
  hiddenProviders: ReadonlySet<UsageProviderKind> = new Set(),
): LedgerChartSeries | null {
  return buildLedgerHourlyChartSeriesWithResolver(bucket, ledgerProviderToUsageProviderKind, hiddenProviders);
}

/** The bucket's days as a contribution calendar (30 days or all time). */
export function buildLedgerHeatmap(
  bucket: UsageLedgerBucket,
  options: Parameters<typeof buildLedgerHeatmapWithResolver>[2],
): LedgerHeatmap {
  return buildLedgerHeatmapWithResolver(bucket, ledgerProviderToUsageProviderKind, options);
}

interface PricedAggregateResult {
  readonly costUsd: number | null;
  readonly costSource: UsageCostSource;
  readonly costEstimated: boolean;
  readonly unpricedTokens: number;
  readonly cacheSavingsUsd: number;
  readonly categoryCostUsd: SnapshotCategoryCost | null;
}

function priceLedgerAggregate(
  aggregate: UsageLedgerAggregate,
  override?: UsageModelPriceOverride,
): PricedAggregateResult {
  const inputTokens = nonNegative(aggregate.inputTokens);
  const cacheReadTokens = nonNegative(aggregate.cacheReadTokens);
  const cacheWriteTokens = nonNegative(aggregate.cacheWriteTokens);
  const outputTokens = nonNegative(aggregate.outputTokens);
  const reasoningTokens = nonNegative(aggregate.reasoningTokens);
  const totalTokens = nonNegative(aggregate.totalTokens);

  if (override !== undefined) {
    if (
      !isFiniteNonNegative(override.inputCostPerMillionTokens) ||
      !isFiniteNonNegative(override.outputCostPerMillionTokens)
    ) {
      return {
        costUsd: null,
        costSource: "unpriced",
        costEstimated: false,
        unpricedTokens: totalTokens,
        cacheSavingsUsd: 0,
        categoryCostUsd: null,
      };
    }

    const inputRate = override.inputCostPerMillionTokens;
    const outputRate = override.outputCostPerMillionTokens;
    const cacheReadRate = isFiniteNonNegative(override.cacheReadCostPerMillionTokens)
      ? override.cacheReadCostPerMillionTokens
      : inputRate;
    const cacheWriteRate = isFiniteNonNegative(override.cacheWriteCostPerMillionTokens)
      ? override.cacheWriteCostPerMillionTokens
      : inputRate;

    const billableOutputTokens = safeAddFinite(outputTokens, reasoningTokens);
    const hasSplit =
      inputTokens > 0 || cacheReadTokens > 0 || cacheWriteTokens > 0 || billableOutputTokens > 0;

    if (!hasSplit) {
      if (totalTokens <= 0) {
        return {
          costUsd: null,
          costSource: "unpriced",
          costEstimated: false,
          unpricedTokens: 0,
          cacheSavingsUsd: 0,
          categoryCostUsd: null,
        };
      }
      const fallbackCost = (totalTokens / 1_000_000) * inputRate;
      if (!Number.isFinite(fallbackCost) || fallbackCost < 0) {
        return {
          costUsd: null,
          costSource: "unpriced",
          costEstimated: false,
          unpricedTokens: totalTokens,
          cacheSavingsUsd: 0,
          categoryCostUsd: null,
        };
      }
      return {
        costUsd: fallbackCost,
        costSource: "modelPriced",
        costEstimated: true,
        unpricedTokens: 0,
        cacheSavingsUsd: 0,
        categoryCostUsd: null,
      };
    }

    const inputPart = (inputTokens / 1_000_000) * inputRate;
    const cacheReadPart = (cacheReadTokens / 1_000_000) * cacheReadRate;
    const cacheWritePart = (cacheWriteTokens / 1_000_000) * cacheWriteRate;
    const outputPart = (billableOutputTokens / 1_000_000) * outputRate;
    const total = inputPart + cacheReadPart + cacheWritePart + outputPart;
    if (
      !Number.isFinite(inputPart) ||
      !Number.isFinite(cacheReadPart) ||
      !Number.isFinite(cacheWritePart) ||
      !Number.isFinite(outputPart) ||
      !Number.isFinite(total) ||
      total < 0
    ) {
      return {
        costUsd: null,
        costSource: "unpriced",
        costEstimated: false,
        unpricedTokens: totalTokens,
        cacheSavingsUsd: 0,
        categoryCostUsd: null,
      };
    }

    const rawSavings =
      cacheReadTokens > 0 && inputRate > cacheReadRate
        ? (cacheReadTokens / 1_000_000) * (inputRate - cacheReadRate)
        : 0;
    const cacheSavingsUsd = Number.isFinite(rawSavings) && rawSavings >= 0 ? rawSavings : 0;

    return {
      costUsd: total,
      costSource: "modelPriced",
      costEstimated: true,
      unpricedTokens: 0,
      cacheSavingsUsd,
      categoryCostUsd: {
        input: inputPart,
        cacheRead: cacheReadPart,
        cacheWrite: cacheWritePart,
        output: outputPart,
      },
    };
  }

  const pricedEvents = nonNegative(aggregate.pricedEventCount);
  const unpricedEvents = nonNegative(aggregate.unpricedEventCount);
  const reported = isFiniteNonNegative(aggregate.reportedCostUsd)
    ? aggregate.reportedCostUsd
    : null;
  const effective = isFiniteNonNegative(aggregate.effectiveCostUsd)
    ? aggregate.effectiveCostUsd
    : null;
  const estimated = isFiniteNonNegative(aggregate.estimatedCostUsd)
    ? aggregate.estimatedCostUsd
    : null;

  const hasPricing =
    pricedEvents > 0 ||
    (reported !== null && reported > 0) ||
    (effective !== null && effective > 0) ||
    (estimated !== null && estimated > 0);

  if (!hasPricing) {
    return {
      costUsd: null,
      costSource: "unpriced",
      costEstimated: false,
      unpricedTokens: totalTokens,
      cacheSavingsUsd: 0,
      categoryCostUsd: null,
    };
  }

  const costUsd = effective ?? reported ?? estimated;
  if (costUsd === null || !Number.isFinite(costUsd) || costUsd < 0) {
    return {
      costUsd: null,
      costSource: "unpriced",
      costEstimated: false,
      unpricedTokens: totalTokens,
      cacheSavingsUsd: 0,
      categoryCostUsd: null,
    };
  }

  const isPureReported =
    reported !== null &&
    reported > 0 &&
    (estimated === null || estimated === 0 || Math.abs(costUsd - reported) < 1e-9);
  const costSource: UsageCostSource = isPureReported ? "providerReported" : "modelPriced";
  const totalCountedEvents = pricedEvents + unpricedEvents;
  const unpricedTokens =
    unpricedEvents > 0 && totalCountedEvents > 0
      ? Math.round(totalTokens * (unpricedEvents / totalCountedEvents))
      : 0;

  return {
    costUsd,
    costSource,
    costEstimated: costSource === "modelPriced",
    unpricedTokens,
    cacheSavingsUsd: 0,
    categoryCostUsd: null,
  };
}

function resolveAggregateCostSource(
  hasCost: boolean,
  costOverflowed: boolean,
  hasEstimatedCost: boolean,
): UsageCostSource {
  if (!hasCost || costOverflowed) return "unpriced";
  return hasEstimatedCost ? "modelPriced" : "providerReported";
}

function lookupPriceOverride(
  model: string,
  priceOverrides: Readonly<Record<string, UsageModelPriceOverride>>,
): UsageModelPriceOverride | undefined {
  return isSafeOverrideKey(model) && Object.hasOwn(priceOverrides, model)
    ? priceOverrides[model]
    : undefined;
}

export interface AggregateLedgerBucketInput {
  readonly bucket: UsageLedgerBucket;
  readonly cards?: Readonly<Record<string, ThreadCard>>;
  readonly priceOverrides?: Readonly<Record<string, UsageModelPriceOverride>>;
  readonly hiddenProviders?: ReadonlySet<UsageProviderKind>;
}

function engineSessionKey(driver: string, sessionId: string): string {
  return `${driver}\u0000${sessionId}`;
}

/**
 * This machine's GOAT threads by the engine session they last ran in (card `engineRef`: Codex thread id, Claude
 * session id), so a CLI history session that a GOAT thread ran is shown and opened as that thread. An id that two
 * threads claim stays unjoined, as GOAT 1 keeps a native turn two GOAT turns claim ambiguous
 * (v1 apps/server/src/usage/CodexUsageHistory.ts:91-95 @ 916b5ccc1b2). Cards relayed from another machine never
 * join: the ledger reads this machine's history.
 */
function indexCardsByEngineSession(
  cards: Readonly<Record<string, ThreadCard>>,
): ReadonlyMap<string, ThreadCard | null> {
  const index = new Map<string, ThreadCard | null>();
  for (const card of Object.values(cards)) {
    const ref = card.engineRef;
    if (card.machine !== undefined || ref === null || ref === undefined) continue;
    if (typeof ref.driver !== "string" || typeof ref.id !== "string" || ref.id.length === 0) continue;
    const key = engineSessionKey(ref.driver, ref.id);
    index.set(key, index.has(key) ? null : card);
  }
  return index;
}

export function aggregateLedgerBucket(input: AggregateLedgerBucketInput): LedgerTokenBreakdown {
  const { bucket } = input;
  const cards = input.cards ?? {};
  const priceOverrides = input.priceOverrides ?? {};
  const hiddenProviders = input.hiddenProviders ?? new Set<UsageProviderKind>();
  const cardsByEngineSession = indexCardsByEngineSession(cards);

  const isVisibleProvider = (provider: string): boolean => {
    const kind = ledgerProviderToUsageProviderKind(provider);
    return kind === null || !hiddenProviders.has(kind);
  };

  // Count sessions per provider and per (provider, model) from visible bySession rows.
  const sessionCountByDriverKey = new Map<string, number>();
  const sessionCountByModelKey = new Map<string, number>();
  const topThreads: LedgerSessionRow[] = [];

  for (const session of bucket.bySession) {
    if (!isVisibleProvider(session.provider)) continue;
    const totalTokens = nonNegative(session.aggregate.totalTokens);
    const eventCount = nonNegative(session.aggregate.eventCount);
    if (totalTokens <= 0 && eventCount <= 0) continue;

    const driver = ledgerProviderToDriver(session.provider);
    const providerKind = ledgerProviderToUsageProviderKind(session.provider);
    const providerLabel = ledgerProviderDisplayLabel(session.provider);
    const driverKey = providerKind ?? driver;

    sessionCountByDriverKey.set(driverKey, (sessionCountByDriverKey.get(driverKey) ?? 0) + 1);
    const models = session.models.filter((m) => typeof m === "string" && m.trim().length > 0);
    for (const model of models) {
      const modelKey = `${driverKey}::${model}`;
      sessionCountByModelKey.set(modelKey, (sessionCountByModelKey.get(modelKey) ?? 0) + 1);
    }

    const firstModel = models[0];
    const primaryModel =
      firstModel === undefined
        ? "Unknown model"
        : models.length === 1
          ? firstModel
          : `${firstModel} +${models.length - 1}`;

    const sessionOverride =
      models.length === 1 && firstModel !== undefined
        ? lookupPriceOverride(firstModel, priceOverrides)
        : undefined;
    const priced = priceLedgerAggregate(session.aggregate, sessionOverride);

    // Only the validated engine-session index joins: a session id that merely equals a card key proves nothing.
    const card = cardsByEngineSession.get(engineSessionKey(driver, session.sessionId)) ?? undefined;
    const usedTokens =
      card?.contextUsage && isFiniteNonNegative(card.contextUsage.usedTokens)
        ? card.contextUsage.usedTokens
        : 0;
    const maxTokens =
      card?.contextUsage &&
      typeof card.contextUsage.maxTokens === "number" &&
      Number.isFinite(card.contextUsage.maxTokens) &&
      card.contextUsage.maxTokens > 0
        ? card.contextUsage.maxTokens
        : null;
    const contextPercent =
      maxTokens !== null ? Math.min(100, Math.max(0, (usedTokens / maxTokens) * 100)) : null;

    topThreads.push({
      threadId: card?.id ?? session.sessionId,
      title: card ? card.title.trim() || "Untitled thread" : session.sessionId,
      kind: card?.kind ?? "thread",
      botId: card?.botId ?? null,
      driver,
      providerKind,
      providerLabel,
      model: primaryModel,
      models,
      totalTokens,
      usedTokens,
      maxTokens,
      contextPercent,
      costUsd: priced.costUsd,
      costSource: priced.costSource,
      costEstimated: priced.costEstimated,
      updatedAt: session.lastSeen ?? card?.updatedAt ?? session.firstSeen ?? "",
      archived: card ? card.archivedAt !== null : false,
      isCliSession: card === undefined,
      eventCount,
    });
  }

  topThreads.sort((a, b) => {
    if (b.totalTokens !== a.totalTokens) return b.totalTokens - a.totalTokens;
    const ta = Date.parse(a.updatedAt);
    const tb = Date.parse(b.updatedAt);
    const timeDiff = (Number.isFinite(tb) ? tb : 0) - (Number.isFinite(ta) ? ta : 0);
    if (timeDiff !== 0) return timeDiff;
    return a.threadId.localeCompare(b.threadId);
  });

  // Aggregate visible model rows (applying local price overrides).
  const byDriver = new Map<
    string,
    {
      driver: string;
      providerKind: UsageProviderKind | null;
      label: string;
      tokens: number;
      costSum: number;
      costOverflowed: boolean;
      hasCost: boolean;
      hasEstimatedCost: boolean;
      threadCount: number;
    }
  >();

  const byModel = new Map<
    string,
    {
      model: string;
      driver: string;
      providerKind: UsageProviderKind | null;
      providerLabel: string;
      threadCount: number;
      totalTokens: number;
      uncachedInputTokens: number;
      cachedInputTokens: number;
      cacheWriteTokens: number;
      outputTokens: number;
      reasoningTokens: number;
      costSum: number;
      costOverflowed: boolean;
      hasCost: boolean;
      costEstimated: boolean;
      unpricedTokens: number;
      cacheSavingsUsd: number;
      fallbackCacheHitRate: number;
    }
  >();

  let totalTokens = 0;
  let totalUncachedInputTokens = 0;
  let totalCachedInputTokens = 0;
  let totalCacheWriteTokens = 0;
  let totalOutputTokens = 0;
  let totalReasoningTokens = 0;
  let totalEventCount = 0;
  let totalCostSum = 0;
  let totalCostOverflowed = false;
  let totalCacheSavingsUsd = 0;
  let categoryInput = 0;
  let categoryCacheRead = 0;
  let categoryCacheWrite = 0;
  let categoryOutput = 0;
  let categoryUnsplit = 0;
  let hasAnyCost = false;
  let hasEstimatedCost = false;
  let unpricedTokens = 0;

  const visibleModelRows = bucket.byModel.filter((row) => isVisibleProvider(row.provider));
  const providersCoveredByModels = new Set<string>();

  const accumulateRow = (
    provider: string,
    aggregate: UsageLedgerAggregate,
    priced: PricedAggregateResult,
  ) => {
    const rowTokens = nonNegative(aggregate.totalTokens);
    const rowInput = nonNegative(aggregate.inputTokens);
    const rowCacheRead = nonNegative(aggregate.cacheReadTokens);
    const rowCacheWrite = nonNegative(aggregate.cacheWriteTokens);
    const rowOutput = nonNegative(aggregate.outputTokens);
    const rowReasoning = nonNegative(aggregate.reasoningTokens);
    const rowEvents = nonNegative(aggregate.eventCount);

    totalTokens = safeAddFinite(totalTokens, rowTokens);
    totalUncachedInputTokens = safeAddFinite(totalUncachedInputTokens, rowInput);
    totalCachedInputTokens = safeAddFinite(totalCachedInputTokens, rowCacheRead);
    totalCacheWriteTokens = safeAddFinite(totalCacheWriteTokens, rowCacheWrite);
    totalOutputTokens = safeAddFinite(totalOutputTokens, rowOutput);
    totalReasoningTokens = safeAddFinite(totalReasoningTokens, rowReasoning);
    totalEventCount = safeAddFinite(totalEventCount, rowEvents);
    totalCacheSavingsUsd = safeAddFinite(totalCacheSavingsUsd, priced.cacheSavingsUsd);
    unpricedTokens = safeAddFinite(unpricedTokens, priced.unpricedTokens);

    if (priced.costUsd !== null && Number.isFinite(priced.costUsd)) {
      const nextTotalCost = totalCostSum + priced.costUsd;
      if (Number.isFinite(nextTotalCost)) {
        totalCostSum = nextTotalCost;
      } else {
        totalCostOverflowed = true;
      }
      hasAnyCost = true;
      if (priced.costEstimated) hasEstimatedCost = true;

      if (priced.categoryCostUsd !== null) {
        categoryInput = safeAddFinite(categoryInput, priced.categoryCostUsd.input);
        categoryCacheRead = safeAddFinite(categoryCacheRead, priced.categoryCostUsd.cacheRead);
        categoryCacheWrite = safeAddFinite(categoryCacheWrite, priced.categoryCostUsd.cacheWrite);
        categoryOutput = safeAddFinite(categoryOutput, priced.categoryCostUsd.output);
      } else {
        categoryUnsplit = safeAddFinite(categoryUnsplit, priced.costUsd);
      }
    }

    const driver = ledgerProviderToDriver(provider);
    const providerKind = ledgerProviderToUsageProviderKind(provider);
    const providerLabel = ledgerProviderDisplayLabel(provider);
    const driverKey = providerKind ?? driver;
    const sessions = sessionCountByDriverKey.get(driverKey) ?? 0;

    const prevDriver = byDriver.get(driverKey);
    if (prevDriver) {
      prevDriver.tokens = safeAddFinite(prevDriver.tokens, rowTokens);
      if (priced.costUsd !== null && Number.isFinite(priced.costUsd)) {
        const nextDriverCost = prevDriver.costSum + priced.costUsd;
        if (Number.isFinite(nextDriverCost)) {
          prevDriver.costSum = nextDriverCost;
        } else {
          prevDriver.costOverflowed = true;
        }
        prevDriver.hasCost = true;
        if (priced.costEstimated) prevDriver.hasEstimatedCost = true;
      }
    } else {
      byDriver.set(driverKey, {
        driver,
        providerKind,
        label: providerLabel,
        tokens: rowTokens,
        costSum: priced.costUsd ?? 0,
        costOverflowed: false,
        hasCost: priced.costUsd !== null,
        hasEstimatedCost: priced.costEstimated,
        threadCount: sessions,
      });
    }
  };

  for (const row of visibleModelRows) {
    const rowTokens = nonNegative(row.aggregate.totalTokens);
    const rowEvents = nonNegative(row.aggregate.eventCount);
    if (rowTokens <= 0 && rowEvents <= 0) continue;

    const driver = ledgerProviderToDriver(row.provider);
    const providerKind = ledgerProviderToUsageProviderKind(row.provider);
    const providerLabel = ledgerProviderDisplayLabel(row.provider);
    const driverKey = providerKind ?? driver;
    const model = row.model.trim() || "Unknown model";
    const override = lookupPriceOverride(model, priceOverrides);
    const priced = priceLedgerAggregate(row.aggregate, override);

    providersCoveredByModels.add(driverKey);
    accumulateRow(row.provider, row.aggregate, priced);

    const modelKey = `${driverKey}::${model}`;
    const prevModel = byModel.get(modelKey);
    const rowInput = nonNegative(row.aggregate.inputTokens);
    const rowCacheRead = nonNegative(row.aggregate.cacheReadTokens);
    const rowCacheWrite = nonNegative(row.aggregate.cacheWriteTokens);
    const rowOutput = nonNegative(row.aggregate.outputTokens);
    const rowReasoning = nonNegative(row.aggregate.reasoningTokens);
    const modelSessions = sessionCountByModelKey.get(modelKey) ?? 0;

    if (prevModel) {
      prevModel.totalTokens = safeAddFinite(prevModel.totalTokens, rowTokens);
      prevModel.uncachedInputTokens = safeAddFinite(prevModel.uncachedInputTokens, rowInput);
      prevModel.cachedInputTokens = safeAddFinite(prevModel.cachedInputTokens, rowCacheRead);
      prevModel.cacheWriteTokens = safeAddFinite(prevModel.cacheWriteTokens, rowCacheWrite);
      prevModel.outputTokens = safeAddFinite(prevModel.outputTokens, rowOutput);
      prevModel.reasoningTokens = safeAddFinite(prevModel.reasoningTokens, rowReasoning);
      prevModel.cacheSavingsUsd = safeAddFinite(prevModel.cacheSavingsUsd, priced.cacheSavingsUsd);
      prevModel.unpricedTokens = safeAddFinite(prevModel.unpricedTokens, priced.unpricedTokens);
      if (priced.costUsd !== null && Number.isFinite(priced.costUsd)) {
        const nextModelCost = prevModel.costSum + priced.costUsd;
        if (Number.isFinite(nextModelCost)) {
          prevModel.costSum = nextModelCost;
        } else {
          prevModel.costOverflowed = true;
        }
        prevModel.hasCost = true;
        if (priced.costEstimated) prevModel.costEstimated = true;
      }
    } else {
      byModel.set(modelKey, {
        model,
        driver,
        providerKind,
        providerLabel,
        threadCount: modelSessions,
        totalTokens: rowTokens,
        uncachedInputTokens: rowInput,
        cachedInputTokens: rowCacheRead,
        cacheWriteTokens: rowCacheWrite,
        outputTokens: rowOutput,
        reasoningTokens: rowReasoning,
        costSum: priced.costUsd ?? 0,
        costOverflowed: false,
        hasCost: priced.costUsd !== null,
        costEstimated: priced.costEstimated,
        unpricedTokens: priced.unpricedTokens,
        cacheSavingsUsd: priced.cacheSavingsUsd,
        fallbackCacheHitRate: isFiniteNonNegative(row.aggregate.cacheHitRate)
          ? row.aggregate.cacheHitRate
          : 0,
      });
    }
  }

  // Include any visible byProvider rows not already represented in byModel (e.g. minimal fixtures).
  for (const row of bucket.byProvider) {
    if (!isVisibleProvider(row.provider)) continue;
    const driver = ledgerProviderToDriver(row.provider);
    const providerKind = ledgerProviderToUsageProviderKind(row.provider);
    const driverKey = providerKind ?? driver;
    if (providersCoveredByModels.has(driverKey)) continue;
    const rowTokens = nonNegative(row.aggregate.totalTokens);
    const rowEvents = nonNegative(row.aggregate.eventCount);
    if (rowTokens <= 0 && rowEvents <= 0) continue;
    const priced = priceLedgerAggregate(row.aggregate);
    accumulateRow(row.provider, row.aggregate, priced);
  }

  const providers: ProviderTokenShare[] = [...byDriver.values()]
    .filter((item) => Number.isFinite(item.tokens) && item.tokens > 0)
    .sort(
      (a, b) =>
        b.tokens - a.tokens ||
        providerOrderRank(a.driver) - providerOrderRank(b.driver) ||
        a.driver.localeCompare(b.driver),
    )
    .map((item) => ({
      driver: item.driver,
      providerKind: item.providerKind,
      label: item.label,
      tokens: item.tokens,
      costUsd:
        item.hasCost && !item.costOverflowed && Number.isFinite(item.costSum)
          ? item.costSum
          : null,
      hasEstimatedCost: item.hasEstimatedCost && !item.costOverflowed,
      threadCount: item.threadCount,
    }));

  const models: ModelUsageRow[] = [...byModel.entries()]
    .map(([key, row]) => {
      const inputTotal = row.uncachedInputTokens + row.cachedInputTokens + row.cacheWriteTokens;
      const cacheRate =
        Number.isFinite(inputTotal) && inputTotal > 0
          ? row.cachedInputTokens / inputTotal
          : row.fallbackCacheHitRate > 0
            ? row.fallbackCacheHitRate
            : null;
      const modelCostUsd =
        row.hasCost && !row.costOverflowed && Number.isFinite(row.costSum) ? row.costSum : null;
      const modelCostSource = resolveAggregateCostSource(
        row.hasCost,
        row.costOverflowed,
        row.costEstimated,
      );
      const modelUnpricedShare =
        row.totalTokens > 0 && Number.isFinite(row.unpricedTokens / row.totalTokens)
          ? Math.min(1, row.unpricedTokens / row.totalTokens)
          : 0;
      return {
        key,
        model: row.model,
        driver: row.driver,
        providerKind: row.providerKind,
        providerLabel: row.providerLabel,
        threadCount: row.threadCount,
        totalTokens: row.totalTokens,
        uncachedInputTokens: row.uncachedInputTokens,
        cachedInputTokens: row.cachedInputTokens,
        outputTokens: row.outputTokens,
        reasoningTokens: row.reasoningTokens,
        cacheHitRate: cacheRate !== null && Number.isFinite(cacheRate) ? cacheRate : null,
        costUsd: modelCostUsd,
        costSource: modelCostSource,
        costEstimated: modelCostSource === "modelPriced",
        unpricedTokens: row.unpricedTokens,
        unpricedShare: modelUnpricedShare,
        cacheSavingsUsd: row.cacheSavingsUsd,
      };
    })
    .sort(
      (a, b) =>
        b.totalTokens - a.totalTokens ||
        a.model.localeCompare(b.model) ||
        a.key.localeCompare(b.key),
    );

  const totalInput = totalUncachedInputTokens + totalCachedInputTokens + totalCacheWriteTokens;
  const totalCacheHitRate =
    Number.isFinite(totalInput) && totalInput > 0 ? totalCachedInputTokens / totalInput : null;
  const totalCostUsd =
    hasAnyCost && !totalCostOverflowed && Number.isFinite(totalCostSum) ? totalCostSum : null;
  const costSource = resolveAggregateCostSource(hasAnyCost, totalCostOverflowed, hasEstimatedCost);
  const overallUnpricedShare =
    totalTokens > 0 && Number.isFinite(unpricedTokens / totalTokens)
      ? Math.min(1, unpricedTokens / totalTokens)
      : 0;

  return {
    source: "ledger",
    totalTokens,
    totalUncachedInputTokens,
    totalCachedInputTokens,
    totalCacheWriteTokens,
    totalOutputTokens,
    totalReasoningTokens,
    cacheHitRate:
      totalCacheHitRate !== null && Number.isFinite(totalCacheHitRate) ? totalCacheHitRate : null,
    totalCostUsd,
    totalCacheSavingsUsd,
    categoryCostUsd: totalCostOverflowed
      ? EMPTY_CATEGORY_COST
      : {
          input: categoryInput,
          cacheRead: categoryCacheRead,
          cacheWrite: categoryCacheWrite,
          output: categoryOutput,
          unsplit: categoryUnsplit,
        },
    hasEstimatedCost: costSource === "modelPriced",
    costSource,
    unpricedTokens,
    unpricedShare: overallUnpricedShare,
    threadCount: topThreads.length,
    sessionCount: topThreads.length,
    sessionCountTruncated: bucket.bySession.length >= MAX_WIRE_SESSIONS,
    eventCount: totalEventCount,
    totalCardCount: Object.keys(cards).length,
    providers,
    models,
    topThreads,
  };
}

export function availableUsageProvidersWithLedger(
  entries: ReadonlyArray<ServerProviderEntry> | null,
  cards: Readonly<Record<string, ThreadCard>>,
  snapshot: UsageLedgerSnapshot | null | undefined,
): UsageProviderKind[] {
  const present = new Set<UsageProviderKind>(availableUsageProviders(entries, cards));
  if (snapshot) {
    const buckets: readonly UsageLedgerBucket[] = [
      snapshot.all,
      ...(snapshot.quarter90d ? [snapshot.quarter90d] : []),
      snapshot.month30d,
      snapshot.week7d,
      snapshot.today,
    ];
    for (const bucket of buckets) {
      for (const row of bucket.byProvider) {
        if (nonNegative(row.aggregate.totalTokens) <= 0 && nonNegative(row.aggregate.eventCount) <= 0) {
          continue;
        }
        const kind = ledgerProviderToUsageProviderKind(row.provider);
        if (kind !== null) present.add(kind);
      }
      for (const row of bucket.byModel) {
        if (nonNegative(row.aggregate.totalTokens) <= 0 && nonNegative(row.aggregate.eventCount) <= 0) {
          continue;
        }
        const kind = ledgerProviderToUsageProviderKind(row.provider);
        if (kind !== null) present.add(kind);
      }
    }
  }
  return PROVIDER_ORDER.filter((kind) => present.has(kind));
}
