import type {
  ProviderUsageWindow,
  ServerProviderEntry,
  ThreadCard,
  ThreadTokenUsageSnapshot,
} from "@goat2/contracts-rs";
import type {
  UsageCostSource,
  UsageModelPriceOverride,
  UsageProviderKind,
} from "@goat2/contracts";
import {
  driverDisplayLabel,
  driverToUsageProviderKind,
  inferDriverFromInstanceId,
  LIMIT_REPORTING_DRIVERS,
  PROVIDER_ORDER,
  providerOrderRank,
} from "./drivers.ts";
import { isSafeOverrideKey } from "./priceOverrides.ts";

export interface SnapshotTokenSplit {
  readonly totalTokens: number;
  readonly uncachedInputTokens: number;
  readonly cachedInputTokens: number;
  readonly outputTokens: number;
  readonly reasoningTokens: number;
  readonly hasSplit: boolean;
}

export interface SnapshotCategoryCost {
  readonly input: number;
  readonly cacheRead: number;
  readonly cacheWrite: number;
  readonly output: number;
}

export interface SnapshotCostResult {
  readonly costUsd: number | null;
  readonly cacheSavingsUsd: number;
  readonly costSource: UsageCostSource;
  readonly categoryCostUsd: SnapshotCategoryCost | null;
}

export interface ProviderTokenShare {
  readonly driver: string;
  readonly providerKind: UsageProviderKind | null;
  readonly label: string;
  readonly tokens: number;
  readonly costUsd: number | null;
  readonly hasEstimatedCost: boolean;
  readonly threadCount: number;
}

export interface ModelUsageRow {
  readonly key: string;
  readonly model: string;
  readonly driver: string;
  readonly providerKind: UsageProviderKind | null;
  readonly providerLabel: string;
  readonly threadCount: number;
  readonly totalTokens: number;
  readonly uncachedInputTokens: number;
  readonly cachedInputTokens: number;
  readonly outputTokens: number;
  readonly reasoningTokens: number;
  readonly cacheHitRate: number | null;
  readonly costUsd: number | null;
  readonly costSource: UsageCostSource;
  readonly costEstimated: boolean;
  readonly unpricedTokens: number;
  readonly unpricedShare: number;
  readonly cacheSavingsUsd: number;
}

export interface TopThreadUsageRow {
  readonly threadId: string;
  readonly title: string;
  readonly kind: ThreadCard["kind"];
  readonly botId: string | null;
  readonly driver: string;
  readonly providerKind: UsageProviderKind | null;
  readonly providerLabel: string;
  readonly model: string;
  readonly totalTokens: number;
  readonly usedTokens: number;
  readonly maxTokens: number | null;
  readonly contextPercent: number | null;
  readonly costUsd: number | null;
  readonly costSource: UsageCostSource;
  readonly costEstimated: boolean;
  readonly updatedAt: string;
  readonly archived: boolean;
}

export interface ThreadTokenBreakdown {
  readonly totalTokens: number;
  readonly totalUncachedInputTokens: number;
  readonly totalCachedInputTokens: number;
  readonly totalOutputTokens: number;
  readonly totalReasoningTokens: number;
  readonly cacheHitRate: number | null;
  readonly totalCostUsd: number | null;
  readonly totalCacheSavingsUsd: number;
  readonly categoryCostUsd: {
    readonly input: number;
    readonly cacheRead: number;
    readonly cacheWrite: number;
    readonly output: number;
    readonly unsplit: number;
  };
  readonly hasEstimatedCost: boolean;
  readonly costSource: UsageCostSource;
  readonly unpricedTokens: number;
  readonly unpricedShare: number;
  readonly threadCount: number;
  readonly totalCardCount: number;
  readonly providers: ReadonlyArray<ProviderTokenShare>;
  readonly models: ReadonlyArray<ModelUsageRow>;
  readonly topThreads: ReadonlyArray<TopThreadUsageRow>;
}

const UNPRICED_RESULT: SnapshotCostResult = {
  costUsd: null,
  cacheSavingsUsd: 0,
  costSource: "unpriced",
  categoryCostUsd: null,
};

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

function safeAddFinite(sum: number, delta: number): number {
  if (!Number.isFinite(delta) || delta <= 0) return sum;
  const next = sum + delta;
  return Number.isFinite(next) ? next : sum;
}

export function splitSnapshotTokens(usage: ThreadTokenUsageSnapshot): SnapshotTokenSplit {
  const totalTokens =
    typeof usage.totalProcessedTokens === "number" &&
    Number.isFinite(usage.totalProcessedTokens) &&
    usage.totalProcessedTokens > 0
      ? usage.totalProcessedTokens
      : typeof usage.usedTokens === "number" &&
          Number.isFinite(usage.usedTokens) &&
          usage.usedTokens > 0
        ? usage.usedTokens
        : 0;
  const cachedInputTokens =
    typeof usage.cachedInputTokens === "number" && Number.isFinite(usage.cachedInputTokens)
      ? Math.max(0, usage.cachedInputTokens)
      : 0;
  const rawInputTokens =
    typeof usage.inputTokens === "number" && Number.isFinite(usage.inputTokens)
      ? Math.max(0, usage.inputTokens)
      : 0;
  const uncachedInputTokens =
    rawInputTokens >= cachedInputTokens ? rawInputTokens - cachedInputTokens : rawInputTokens;
  const outputTokens =
    typeof usage.outputTokens === "number" && Number.isFinite(usage.outputTokens)
      ? Math.max(0, usage.outputTokens)
      : 0;
  const reasoningTokens =
    typeof usage.reasoningOutputTokens === "number" && Number.isFinite(usage.reasoningOutputTokens)
      ? Math.max(0, usage.reasoningOutputTokens)
      : 0;
  const hasSplit = rawInputTokens > 0 || cachedInputTokens > 0 || outputTokens > 0;
  return {
    totalTokens,
    uncachedInputTokens,
    cachedInputTokens,
    outputTokens,
    reasoningTokens,
    hasSplit,
  };
}

export function priceSnapshot(
  usage: ThreadTokenUsageSnapshot,
  override?: UsageModelPriceOverride,
): SnapshotCostResult {
  if (override !== undefined) {
    if (
      !isFiniteNonNegative(override.inputCostPerMillionTokens) ||
      !isFiniteNonNegative(override.outputCostPerMillionTokens)
    ) {
      return UNPRICED_RESULT;
    }
    const split = splitSnapshotTokens(usage);
    if (!Number.isFinite(split.totalTokens) || split.totalTokens <= 0) {
      return UNPRICED_RESULT;
    }

    if (!split.hasSplit) {
      // Divide tokens by 1_000_000 before multiplying so very large rates do not prematurely overflow.
      const cost = (split.totalTokens / 1_000_000) * override.inputCostPerMillionTokens;
      if (!Number.isFinite(cost) || cost < 0) return UNPRICED_RESULT;
      return {
        costUsd: cost,
        cacheSavingsUsd: 0,
        costSource: "modelPriced",
        categoryCostUsd: null,
      };
    }

    const inputRate = override.inputCostPerMillionTokens;
    const outputRate = override.outputCostPerMillionTokens;
    const cacheReadRate = isFiniteNonNegative(override.cacheReadCostPerMillionTokens)
      ? override.cacheReadCostPerMillionTokens
      : inputRate;

    // Reasoning tokens are already accounted for inside outputTokens and are never double-charged.
    const inputPart = (split.uncachedInputTokens / 1_000_000) * inputRate;
    const cacheReadPart = (split.cachedInputTokens / 1_000_000) * cacheReadRate;
    const outputPart = (split.outputTokens / 1_000_000) * outputRate;
    if (
      !Number.isFinite(inputPart) ||
      !Number.isFinite(cacheReadPart) ||
      !Number.isFinite(outputPart)
    ) {
      return UNPRICED_RESULT;
    }
    const total = inputPart + cacheReadPart + outputPart;
    if (!Number.isFinite(total) || total < 0) return UNPRICED_RESULT;

    const rawSavings =
      split.cachedInputTokens > 0 && inputRate > cacheReadRate
        ? (split.cachedInputTokens / 1_000_000) * (inputRate - cacheReadRate)
        : 0;
    const cacheSavingsUsd = Number.isFinite(rawSavings) && rawSavings >= 0 ? rawSavings : 0;

    return {
      costUsd: total,
      cacheSavingsUsd,
      costSource: "modelPriced",
      categoryCostUsd: {
        input: inputPart,
        cacheRead: cacheReadPart,
        cacheWrite: 0,
        output: outputPart,
      },
    };
  }

  if (
    usage.cost &&
    typeof usage.cost.currency === "string" &&
    usage.cost.currency.toUpperCase() === "USD" &&
    isFiniteNonNegative(usage.cost.amount)
  ) {
    return {
      costUsd: usage.cost.amount,
      cacheSavingsUsd: 0,
      costSource: "providerReported",
      categoryCostUsd: null,
    };
  }

  return UNPRICED_RESULT;
}

function resolveAggregateCostSource(
  hasCost: boolean,
  costOverflowed: boolean,
  hasEstimatedCost: boolean,
): UsageCostSource {
  if (!hasCost || costOverflowed) return "unpriced";
  return hasEstimatedCost ? "modelPriced" : "providerReported";
}

export function aggregateThreadTokenUsage(
  cards: Readonly<Record<string, ThreadCard>>,
  entries: ReadonlyArray<ServerProviderEntry> | null,
  priceOverrides: Readonly<Record<string, UsageModelPriceOverride>> = {},
  hiddenProviders: ReadonlySet<UsageProviderKind> = new Set(),
): ThreadTokenBreakdown {
  const driverByInstanceId = new Map<string, string>();
  for (const entry of entries ?? []) {
    driverByInstanceId.set(entry.instanceId, entry.driver);
  }

  let totalTokens = 0;
  let totalUncachedInputTokens = 0;
  let totalCachedInputTokens = 0;
  let totalOutputTokens = 0;
  let totalReasoningTokens = 0;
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
  let threadCount = 0;

  const allCards = Object.values(cards);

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
      outputTokens: number;
      reasoningTokens: number;
      costSum: number;
      costOverflowed: boolean;
      hasCost: boolean;
      costEstimated: boolean;
      unpricedTokens: number;
      cacheSavingsUsd: number;
    }
  >();

  const topThreads: TopThreadUsageRow[] = [];

  for (const card of allCards) {
    const usage = card.contextUsage;
    if (!usage) continue;
    const split = splitSnapshotTokens(usage);
    if (!Number.isFinite(split.totalTokens) || split.totalTokens <= 0) continue;

    const instanceId = card.engine.providerInstanceId || card.engine.modelSelection.instanceId;
    const driver = driverByInstanceId.get(instanceId) ?? inferDriverFromInstanceId(instanceId);
    const providerKind = driverToUsageProviderKind(driver);
    if (providerKind !== null && hiddenProviders.has(providerKind)) continue;

    const providerLabel = driverDisplayLabel(driver);
    const model = card.engine.modelSelection.model?.trim() || "Unknown model";

    const override =
      isSafeOverrideKey(model) && Object.hasOwn(priceOverrides, model)
        ? priceOverrides[model]
        : undefined;
    const priced = priceSnapshot(usage, override);
    const costUsd = priced.costUsd;
    const costEstimated = priced.costSource === "modelPriced";

    threadCount += 1;
    totalTokens = safeAddFinite(totalTokens, split.totalTokens);
    totalUncachedInputTokens = safeAddFinite(totalUncachedInputTokens, split.uncachedInputTokens);
    totalCachedInputTokens = safeAddFinite(totalCachedInputTokens, split.cachedInputTokens);
    totalOutputTokens = safeAddFinite(totalOutputTokens, split.outputTokens);
    totalReasoningTokens = safeAddFinite(totalReasoningTokens, split.reasoningTokens);
    totalCacheSavingsUsd = safeAddFinite(totalCacheSavingsUsd, priced.cacheSavingsUsd);

    if (costUsd !== null && Number.isFinite(costUsd)) {
      const nextTotalCost = totalCostSum + costUsd;
      if (Number.isFinite(nextTotalCost)) {
        totalCostSum = nextTotalCost;
      } else {
        totalCostOverflowed = true;
      }
      hasAnyCost = true;
      if (costEstimated) hasEstimatedCost = true;

      if (priced.categoryCostUsd !== null) {
        categoryInput = safeAddFinite(categoryInput, priced.categoryCostUsd.input);
        categoryCacheRead = safeAddFinite(categoryCacheRead, priced.categoryCostUsd.cacheRead);
        categoryCacheWrite = safeAddFinite(categoryCacheWrite, priced.categoryCostUsd.cacheWrite);
        categoryOutput = safeAddFinite(categoryOutput, priced.categoryCostUsd.output);
      } else {
        categoryUnsplit = safeAddFinite(categoryUnsplit, costUsd);
      }
    } else {
      unpricedTokens = safeAddFinite(unpricedTokens, split.totalTokens);
    }

    const driverKey = providerKind ?? driver;
    const prevDriver = byDriver.get(driverKey);
    if (prevDriver) {
      prevDriver.tokens = safeAddFinite(prevDriver.tokens, split.totalTokens);
      prevDriver.threadCount += 1;
      if (costUsd !== null && Number.isFinite(costUsd)) {
        const nextDriverCost = prevDriver.costSum + costUsd;
        if (Number.isFinite(nextDriverCost)) {
          prevDriver.costSum = nextDriverCost;
        } else {
          prevDriver.costOverflowed = true;
        }
        prevDriver.hasCost = true;
        if (costEstimated) prevDriver.hasEstimatedCost = true;
      }
    } else {
      byDriver.set(driverKey, {
        driver,
        providerKind,
        label: providerLabel,
        tokens: split.totalTokens,
        costSum: costUsd ?? 0,
        costOverflowed: false,
        hasCost: costUsd !== null,
        hasEstimatedCost: costEstimated,
        threadCount: 1,
      });
    }

    const modelKey = `${driverKey}::${model}`;
    const prevModel = byModel.get(modelKey);
    if (prevModel) {
      prevModel.threadCount += 1;
      prevModel.totalTokens = safeAddFinite(prevModel.totalTokens, split.totalTokens);
      prevModel.uncachedInputTokens = safeAddFinite(
        prevModel.uncachedInputTokens,
        split.uncachedInputTokens,
      );
      prevModel.cachedInputTokens = safeAddFinite(
        prevModel.cachedInputTokens,
        split.cachedInputTokens,
      );
      prevModel.outputTokens = safeAddFinite(prevModel.outputTokens, split.outputTokens);
      prevModel.reasoningTokens = safeAddFinite(prevModel.reasoningTokens, split.reasoningTokens);
      prevModel.cacheSavingsUsd = safeAddFinite(prevModel.cacheSavingsUsd, priced.cacheSavingsUsd);
      if (costUsd !== null && Number.isFinite(costUsd)) {
        const nextModelCost = prevModel.costSum + costUsd;
        if (Number.isFinite(nextModelCost)) {
          prevModel.costSum = nextModelCost;
        } else {
          prevModel.costOverflowed = true;
        }
        prevModel.hasCost = true;
        if (costEstimated) prevModel.costEstimated = true;
      } else {
        prevModel.unpricedTokens = safeAddFinite(prevModel.unpricedTokens, split.totalTokens);
      }
    } else {
      byModel.set(modelKey, {
        model,
        driver,
        providerKind,
        providerLabel,
        threadCount: 1,
        totalTokens: split.totalTokens,
        uncachedInputTokens: split.uncachedInputTokens,
        cachedInputTokens: split.cachedInputTokens,
        outputTokens: split.outputTokens,
        reasoningTokens: split.reasoningTokens,
        costSum: costUsd ?? 0,
        costOverflowed: false,
        hasCost: costUsd !== null,
        costEstimated,
        unpricedTokens: costUsd === null ? split.totalTokens : 0,
        cacheSavingsUsd: priced.cacheSavingsUsd,
      });
    }

    const usedTokens =
      typeof usage.usedTokens === "number" &&
      Number.isFinite(usage.usedTokens) &&
      usage.usedTokens > 0
        ? usage.usedTokens
        : 0;
    const maxTokens =
      typeof usage.maxTokens === "number" && Number.isFinite(usage.maxTokens) && usage.maxTokens > 0
        ? usage.maxTokens
        : null;
    const contextPercent =
      maxTokens !== null ? Math.min(100, Math.max(0, (usedTokens / maxTokens) * 100)) : null;

    topThreads.push({
      threadId: card.id,
      title: card.title.trim() || "Untitled thread",
      kind: card.kind,
      botId: card.botId,
      driver,
      providerKind,
      providerLabel,
      model,
      totalTokens: split.totalTokens,
      usedTokens,
      maxTokens,
      contextPercent,
      costUsd,
      costSource: priced.costSource,
      costEstimated,
      updatedAt: card.updatedAt,
      archived: card.archivedAt !== null,
    });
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
      const inputTotal = row.uncachedInputTokens + row.cachedInputTokens;
      const cacheRate =
        Number.isFinite(inputTotal) && inputTotal > 0 ? row.cachedInputTokens / inputTotal : null;
      const modelCostUsd =
        row.hasCost && !row.costOverflowed && Number.isFinite(row.costSum) ? row.costSum : null;
      const modelCostSource = resolveAggregateCostSource(
        row.hasCost,
        row.costOverflowed,
        row.costEstimated,
      );
      const modelUnpricedShare =
        row.totalTokens > 0 && Number.isFinite(row.unpricedTokens / row.totalTokens)
          ? row.unpricedTokens / row.totalTokens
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

  topThreads.sort((a, b) => {
    if (b.totalTokens !== a.totalTokens) return b.totalTokens - a.totalTokens;
    const ta = Date.parse(a.updatedAt);
    const tb = Date.parse(b.updatedAt);
    const timeDiff = (Number.isFinite(tb) ? tb : 0) - (Number.isFinite(ta) ? ta : 0);
    if (timeDiff !== 0) return timeDiff;
    return a.threadId.localeCompare(b.threadId);
  });

  const totalInput = totalUncachedInputTokens + totalCachedInputTokens;
  const totalCacheHitRate =
    Number.isFinite(totalInput) && totalInput > 0 ? totalCachedInputTokens / totalInput : null;
  const totalCostUsd =
    hasAnyCost && !totalCostOverflowed && Number.isFinite(totalCostSum) ? totalCostSum : null;
  const costSource = resolveAggregateCostSource(hasAnyCost, totalCostOverflowed, hasEstimatedCost);
  const overallUnpricedShare =
    totalTokens > 0 && Number.isFinite(unpricedTokens / totalTokens)
      ? unpricedTokens / totalTokens
      : 0;

  return {
    totalTokens,
    totalUncachedInputTokens,
    totalCachedInputTokens,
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
    threadCount,
    totalCardCount: allCards.length,
    providers,
    models,
    topThreads,
  };
}

function isRenderableUsageWindow(window: ProviderUsageWindow): boolean {
  return (
    Boolean(window) &&
    typeof window.id === "string" &&
    window.id.trim().length > 0 &&
    typeof window.label === "string" &&
    window.label.trim().length > 0 &&
    typeof window.usedPercent === "number" &&
    Number.isFinite(window.usedPercent)
  );
}

export function availableUsageProviders(
  entries: ReadonlyArray<ServerProviderEntry> | null,
  cards: Readonly<Record<string, ThreadCard>>,
): UsageProviderKind[] {
  const present = new Set<UsageProviderKind>();
  const driverByInstanceId = new Map<string, string>();

  for (const entry of entries ?? []) {
    driverByInstanceId.set(entry.instanceId, entry.driver);
    if (!entry.enabled) continue;
    const kind = driverToUsageProviderKind(entry.driver);
    if (kind === null) continue;
    const matchingUsage =
      entry.usage !== undefined && entry.usage.providerInstanceId === entry.instanceId
        ? entry.usage
        : undefined;
    const hasWindows =
      matchingUsage !== undefined &&
      Array.isArray(matchingUsage.windows) &&
      matchingUsage.windows.some(isRenderableUsageWindow);
    if (
      hasWindows ||
      LIMIT_REPORTING_DRIVERS.has(entry.driver) ||
      (entry.driver === "acpRegistry" && matchingUsage !== undefined)
    ) {
      present.add(kind);
    }
  }

  for (const card of Object.values(cards)) {
    const usage = card.contextUsage;
    if (!usage) continue;
    const split = splitSnapshotTokens(usage);
    if (!Number.isFinite(split.totalTokens) || split.totalTokens <= 0) continue;
    const instanceId = card.engine.providerInstanceId || card.engine.modelSelection.instanceId;
    const driver = driverByInstanceId.get(instanceId) ?? inferDriverFromInstanceId(instanceId);
    const kind = driverToUsageProviderKind(driver);
    if (kind !== null) present.add(kind);
  }

  return PROVIDER_ORDER.filter((kind) => present.has(kind));
}
