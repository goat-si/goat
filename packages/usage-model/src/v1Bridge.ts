import type {
  ProviderUsageWindow,
  ServerProviderEntry,
  ThreadCard,
} from "@goat2/contracts-rs";
import {
  USAGE_CONTRACT_VERSION,
  UsageDay,
  type ServerProviderUsageLimits,
  type ServerProviderUsageWindow,
  type UsageBucket,
  type UsageCategoryCost,
  type UsageCostSource,
  type UsageModelPriceOverride,
  type UsageProviderKind,
  type UsageSource,
  type UsageSummary,
} from "@goat2/contracts";
import {
  driverToUsageProviderKind,
  inferDriverFromInstanceId,
  PROVIDER_ORDER,
} from "./drivers.ts";
import { isSafeOverrideKey } from "./priceOverrides.ts";
import { priceSnapshot, splitSnapshotTokens } from "./tokens.ts";

const VALID_WINDOW_KINDS: ReadonlySet<ServerProviderUsageWindow["kind"]> = new Set([
  "session",
  "weekly",
  "monthly",
  "other",
]);

function validIso(value: string | undefined): string | undefined {
  if (typeof value !== "string") return undefined;
  const trimmed = value.trim();
  if (trimmed.length === 0) return undefined;
  return Number.isFinite(Date.parse(trimmed)) ? trimmed : undefined;
}

function clampPercent(value: number): number {
  return Math.min(100, Math.max(0, value));
}

function toNonNegativeInt(value: number): number {
  if (!Number.isFinite(value) || value <= 0) return 0;
  const rounded = Math.round(value);
  return Number.isSafeInteger(rounded) ? rounded : Number.MAX_SAFE_INTEGER;
}

function safeAddNonNegativeInt(sum: number, delta: number): number {
  const safeDelta = toNonNegativeInt(delta);
  if (safeDelta === 0) return sum;
  const next = sum + safeDelta;
  return Number.isSafeInteger(next) ? next : Number.MAX_SAFE_INTEGER;
}

function safeAddFinite(sum: number, delta: number): number {
  if (!Number.isFinite(delta) || delta <= 0) return sum;
  const next = sum + delta;
  return Number.isFinite(next) ? next : sum;
}

export function mapProviderUsageWindowToV1(
  window: ProviderUsageWindow,
): ServerProviderUsageWindow | null {
  if (!window || typeof window.id !== "string" || typeof window.label !== "string") return null;
  const id = window.id.trim();
  const label = window.label.trim();
  if (id.length === 0 || label.length === 0) return null;
  if (typeof window.usedPercent !== "number" || !Number.isFinite(window.usedPercent)) return null;

  const kind: ServerProviderUsageWindow["kind"] = VALID_WINDOW_KINDS.has(
    window.kind as ServerProviderUsageWindow["kind"],
  )
    ? (window.kind as ServerProviderUsageWindow["kind"])
    : "other";
  const resetsAt = validIso(window.resetsAt);
  const observedAt = validIso(window.observedAt);
  const windowDurationMins =
    typeof window.windowDurationMins === "number" &&
    Number.isFinite(window.windowDurationMins) &&
    window.windowDurationMins >= 0
      ? toNonNegativeInt(window.windowDurationMins)
      : undefined;
  const modelIds =
    Array.isArray(window.modelIds) && window.modelIds.length > 0
      ? window.modelIds
          .filter((item): item is string => typeof item === "string" && item.trim().length > 0)
          .map((item) => item.trim())
      : undefined;

  return {
    id,
    kind,
    label,
    usedPercent: clampPercent(window.usedPercent),
    ...(modelIds && modelIds.length > 0 ? { modelIds } : {}),
    ...(resetsAt !== undefined ? { resetsAt } : {}),
    ...(windowDurationMins !== undefined ? { windowDurationMins } : {}),
    ...(typeof window.exhausted === "boolean" ? { exhausted: window.exhausted } : {}),
    ...(observedAt !== undefined ? { observedAt } : {}),
  };
}

export function providerUsageToV1Limits(
  entry: ServerProviderEntry,
): ServerProviderUsageLimits | null {
  const usage =
    entry.usage !== undefined && entry.usage.providerInstanceId === entry.instanceId
      ? entry.usage
      : undefined;
  if (usage === undefined) return null;

  const checkedAt = validIso(usage.checkedAt) ?? validIso(entry.probe.checkedAt);
  if (checkedAt === undefined) return null;

  const windows: ServerProviderUsageWindow[] = [];
  const seenIds = new Set<string>();
  if (Array.isArray(usage.windows)) {
    for (const raw of usage.windows) {
      const mapped = mapProviderUsageWindowToV1(raw);
      if (mapped !== null && !seenIds.has(mapped.id)) {
        seenIds.add(mapped.id);
        windows.push(mapped);
      }
    }
  }

  const statusDetail = typeof usage.statusDetail === "string" ? usage.statusDetail.trim() : "";

  return {
    checkedAt,
    windows,
    ...(usage.status === "unavailable"
      ? {
          unavailable: {
            reason: "probeFailed" as const,
            ...(statusDetail.length > 0 ? { message: statusDetail } : {}),
          },
        }
      : {}),
  };
}

export interface BuildSnapshotUsageSummaryInput {
  readonly cards: Readonly<Record<string, ThreadCard>>;
  readonly entries?: ReadonlyArray<ServerProviderEntry> | null;
  readonly priceOverrides?: Readonly<Record<string, UsageModelPriceOverride>>;
  readonly hiddenProviders?: ReadonlySet<UsageProviderKind>;
  readonly now: number;
  readonly hostId?: string;
  readonly timeZone?: string;
}

function resolveTimeZone(raw: string | undefined): {
  readonly timeZone: string;
  readonly formatter: Intl.DateTimeFormat;
} {
  const candidate = raw?.trim() || "UTC";
  try {
    const formatter = new Intl.DateTimeFormat("en-US", {
      timeZone: candidate,
      year: "numeric",
      month: "2-digit",
      day: "2-digit",
    });
    return { timeZone: candidate, formatter };
  } catch {
    const formatter = new Intl.DateTimeFormat("en-US", {
      timeZone: "UTC",
      year: "numeric",
      month: "2-digit",
      day: "2-digit",
    });
    return { timeZone: "UTC", formatter };
  }
}

function formatDay(timestampMs: number, formatter: Intl.DateTimeFormat): UsageDay {
  const date = new Date(Number.isFinite(timestampMs) ? timestampMs : 0);
  const parts = formatter.formatToParts(date);
  let year = "1970";
  let month = "01";
  let day = "01";
  for (const part of parts) {
    if (part.type === "year") year = part.value.padStart(4, "0");
    else if (part.type === "month") month = part.value.padStart(2, "0");
    else if (part.type === "day") day = part.value.padStart(2, "0");
  }
  return UsageDay.make(`${year}-${month}-${day}`);
}

interface BucketAccumulator {
  readonly day: UsageDay;
  readonly provider: UsageProviderKind;
  readonly model: string;
  readonly sourcePath: string;
  uncachedInputTokens: number;
  cachedInputTokens: number;
  outputTokens: number;
  reasoningTokens: number;
  costUsd: number;
  costOverflowed: boolean;
  cacheSavingsUsd: number;
  hasCategoryCost: boolean;
  categoryInput: number;
  categoryCacheRead: number;
  categoryCacheWrite: number;
  categoryOutput: number;
  hasModelPriced: boolean;
  hasProviderReported: boolean;
  records: number;
  unpricedRecords: number;
  unpricedTokens: number;
  readonly threadIds: Set<string>;
}

export function buildSnapshotUsageSummary(input: BuildSnapshotUsageSummaryInput): UsageSummary {
  const safeNow = Number.isFinite(input.now) ? input.now : 0;
  const { timeZone, formatter } = resolveTimeZone(input.timeZone);
  const hostId = input.hostId?.trim() || "goat2-local";
  const priceOverrides = input.priceOverrides ?? {};
  const hiddenProviders = input.hiddenProviders ?? new Set<UsageProviderKind>();

  const driverByInstanceId = new Map<string, string>();
  for (const entry of input.entries ?? []) {
    driverByInstanceId.set(entry.instanceId, entry.driver);
  }

  const fallbackDay = formatDay(safeNow, formatter);
  const bucketMap = new Map<string, BucketAccumulator>();
  const providerSessions = new Map<UsageProviderKind, Set<string>>();

  for (const card of Object.values(input.cards)) {
    const usage = card.contextUsage;
    if (!usage) continue;
    const split = splitSnapshotTokens(usage);
    if (!Number.isFinite(split.totalTokens) || split.totalTokens <= 0) continue;

    const instanceId = card.engine.providerInstanceId || card.engine.modelSelection.instanceId;
    const driver = driverByInstanceId.get(instanceId) ?? inferDriverFromInstanceId(instanceId);
    const provider = driverToUsageProviderKind(driver);
    if (provider === null || hiddenProviders.has(provider)) continue;

    const model = card.engine.modelSelection.model?.trim() || "Unknown model";
    const parsedUpdatedAt = Date.parse(card.updatedAt);
    const day = Number.isFinite(parsedUpdatedAt)
      ? formatDay(parsedUpdatedAt, formatter)
      : fallbackDay;
    const sourcePath = `goat2:thread-snapshots/${provider}`;

    const override =
      isSafeOverrideKey(model) && Object.hasOwn(priceOverrides, model)
        ? priceOverrides[model]
        : undefined;
    const priced = priceSnapshot(usage, override);

    const cardUncached = split.hasSplit
      ? toNonNegativeInt(split.uncachedInputTokens)
      : toNonNegativeInt(split.totalTokens);
    const cardCached = split.hasSplit ? toNonNegativeInt(split.cachedInputTokens) : 0;
    const cardOutput = split.hasSplit ? toNonNegativeInt(split.outputTokens) : 0;
    const cardReasoning = toNonNegativeInt(split.reasoningTokens);
    const cardBucketTokens = safeAddNonNegativeInt(
      safeAddNonNegativeInt(cardUncached, cardCached),
      cardOutput,
    );

    const key = `${day}\u0000${provider}\u0000${model}`;
    let acc = bucketMap.get(key);
    if (acc === undefined) {
      acc = {
        day,
        provider,
        model,
        sourcePath,
        uncachedInputTokens: 0,
        cachedInputTokens: 0,
        outputTokens: 0,
        reasoningTokens: 0,
        costUsd: 0,
        costOverflowed: false,
        cacheSavingsUsd: 0,
        hasCategoryCost: false,
        categoryInput: 0,
        categoryCacheRead: 0,
        categoryCacheWrite: 0,
        categoryOutput: 0,
        hasModelPriced: false,
        hasProviderReported: false,
        records: 0,
        unpricedRecords: 0,
        unpricedTokens: 0,
        threadIds: new Set<string>(),
      };
      bucketMap.set(key, acc);
    }

    acc.uncachedInputTokens = safeAddNonNegativeInt(acc.uncachedInputTokens, cardUncached);
    acc.cachedInputTokens = safeAddNonNegativeInt(acc.cachedInputTokens, cardCached);
    acc.outputTokens = safeAddNonNegativeInt(acc.outputTokens, cardOutput);
    acc.reasoningTokens = safeAddNonNegativeInt(acc.reasoningTokens, cardReasoning);
    acc.records = safeAddNonNegativeInt(acc.records, 1);
    acc.threadIds.add(card.id);

    if (priced.costUsd !== null && Number.isFinite(priced.costUsd)) {
      const nextCost = acc.costUsd + priced.costUsd;
      if (Number.isFinite(nextCost)) {
        acc.costUsd = nextCost;
      } else {
        acc.costOverflowed = true;
      }
      acc.cacheSavingsUsd = safeAddFinite(acc.cacheSavingsUsd, priced.cacheSavingsUsd);
      if (priced.costSource === "modelPriced") acc.hasModelPriced = true;
      else if (priced.costSource === "providerReported") acc.hasProviderReported = true;

      if (priced.categoryCostUsd !== null) {
        acc.hasCategoryCost = true;
        acc.categoryInput = safeAddFinite(acc.categoryInput, priced.categoryCostUsd.input);
        acc.categoryCacheRead = safeAddFinite(
          acc.categoryCacheRead,
          priced.categoryCostUsd.cacheRead,
        );
        acc.categoryCacheWrite = safeAddFinite(
          acc.categoryCacheWrite,
          priced.categoryCostUsd.cacheWrite,
        );
        acc.categoryOutput = safeAddFinite(acc.categoryOutput, priced.categoryCostUsd.output);
      }
    } else {
      acc.unpricedRecords = safeAddNonNegativeInt(acc.unpricedRecords, 1);
      acc.unpricedTokens = safeAddNonNegativeInt(acc.unpricedTokens, cardBucketTokens);
    }

    let sessions = providerSessions.get(provider);
    if (sessions === undefined) {
      sessions = new Set<string>();
      providerSessions.set(provider, sessions);
    }
    sessions.add(card.id);
  }

  const buckets: UsageBucket[] = [...bucketMap.values()]
    .sort(
      (a, b) =>
        a.day.localeCompare(b.day) ||
        a.provider.localeCompare(b.provider) ||
        a.model.localeCompare(b.model),
    )
    .map((acc) => {
      const costSource: UsageCostSource =
        acc.costOverflowed || acc.unpricedRecords >= acc.records
          ? "unpriced"
          : acc.hasModelPriced
            ? "modelPriced"
            : acc.hasProviderReported
              ? "providerReported"
              : "unpriced";
      const categoryCostUsd: UsageCategoryCost | undefined =
        acc.hasCategoryCost && !acc.costOverflowed
          ? {
              input: acc.categoryInput,
              cacheRead: acc.categoryCacheRead,
              cacheWrite: acc.categoryCacheWrite,
              output: acc.categoryOutput,
            }
          : undefined;

      const totalBucketTokens = safeAddNonNegativeInt(
        safeAddNonNegativeInt(acc.uncachedInputTokens, acc.cachedInputTokens),
        acc.outputTokens,
      );

      return {
        day: acc.day,
        provider: acc.provider,
        model: acc.model,
        sourcePath: acc.sourcePath,
        totals: {
          uncachedInputTokens: acc.uncachedInputTokens,
          cachedInputTokens: acc.cachedInputTokens,
          cacheCreationTokens: 0,
          outputTokens: acc.outputTokens,
          reasoningTokens: acc.reasoningTokens,
        },
        costUsd: acc.costOverflowed ? 0 : acc.costUsd,
        cacheSavingsUsd: acc.costOverflowed ? 0 : acc.cacheSavingsUsd,
        ...(categoryCostUsd !== undefined ? { categoryCostUsd } : {}),
        costSource,
        records: acc.records,
        unpricedRecords: acc.costOverflowed ? acc.records : acc.unpricedRecords,
        unpricedTokens: acc.costOverflowed ? totalBucketTokens : acc.unpricedTokens,
        sessions: acc.threadIds.size,
      };
    });

  const sources: UsageSource[] = PROVIDER_ORDER.filter((provider) =>
    providerSessions.has(provider),
  ).map((provider) => {
    const distinctCount = providerSessions.get(provider)?.size ?? 0;
    return {
      fingerprint: {
        hostId,
        provider,
        resolvedHomePath: `goat2:thread-snapshots/${provider}`,
        volumeId: "",
      },
      status: "ok",
      scannedFiles: distinctCount,
      skippedFiles: 0,
      malformedRecords: 0,
      distinctSessions: distinctCount,
      message: null,
    };
  });

  const firstBucket = buckets[0];
  const lastBucket = buckets[buckets.length - 1];
  const sinceDay = firstBucket !== undefined ? firstBucket.day : fallbackDay;
  const untilDay = lastBucket !== undefined ? lastBucket.day : fallbackDay;

  return {
    contractVersion: USAGE_CONTRACT_VERSION,
    readAt: new Date(safeNow).toISOString(),
    timeZone,
    sinceDay,
    untilDay,
    buckets,
    sources,
    pricing: {
      status: "unavailable",
      source: "goat2:thread-snapshots",
      fetchedAt: null,
      knownModels: 0,
    },
    scanDurationMs: 0,
  };
}
