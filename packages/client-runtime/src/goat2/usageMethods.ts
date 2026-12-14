import {
  ProviderInstanceId,
  ProviderSetupError,
  USAGE_CONTRACT_VERSION,
  UsageDay,
  UsagePricing,
  UsageReadError,
  UsageSummary,
  WS_METHODS,
  type ServerProviderUpdatedPayload,
  type UsageBucket,
  type UsageCostSource,
  type UsageModelFilter,
  type UsagePricing as UsagePricingType,
  type UsageProviderKind,
  type UsageResolution,
  type UsageSource,
  type UsageSummary as UsageSummaryType,
  type UsageSummaryInput,
} from "@goat2/contracts";
import type {
  FleetMachineUsage,
  ServerProviderEntry,
  ThreadCard,
  UsageLedgerAggregate,
  UsageLedgerBucket,
  UsageLedgerSnapshot,
} from "@goat2/contracts-rs";
import {
  applyFleetUsageFrame,
  createFleetUsageState,
  fleetUsageMachines,
  trimNonEmpty,
  type FleetUsageFrame,
  type FleetUsageState,
} from "@goat2/client";
import { buildSnapshotUsageSummary, ledgerProviderToUsageProviderKind } from "@goat2/usage-model";
import * as Clock from "effect/Clock";
import * as Duration from "effect/Duration";
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";
import * as Schema from "effect/Schema";
import * as Stream from "effect/Stream";
import type { CommandBody, HostFrame } from "./frames.ts";
import { GOAT2_SCOPED_USAGE_LEDGER_METHOD, queryGoat2ScopedUsageLedger } from "./scopedUsageLedger.ts";
import { readCachedGoat2LocalCards } from "./shellMethod.ts";
import {
  Goat2CommandError,
  Goat2ResultUnknownError,
  Goat2SubscriptionError,
  Goat2WireClosedError,
  Goat2WireError,
  type makeGoat2Wire,
} from "./wire.ts";

export type Wire = Effect.Success<ReturnType<typeof makeGoat2Wire>>;

export const DEFAULT_QUERY_USAGE_TIMEOUT_MS = 3_000;
export const DEFAULT_QUERY_USAGE_REFRESH_TIMEOUT_MS = 10_000;
export const DEFAULT_PROVIDERS_TIMEOUT_MS = 3_000;
export const DEFAULT_CARDS_TIMEOUT_MS = 5_000;
export const GOAT2_LEDGER_PRICING_SOURCE = "goat2:usage-ledger";
/** Session method for {@link subscribeGoat2FleetUsage} (goat2Methods, no v1 RPC). */
export const GOAT2_SUBSCRIBE_FLEET_USAGE_METHOD = "goat2.subscribeFleetUsage" as const;

export interface Goat2UsageSummaryOptions {
  readonly queryUsageTimeoutMs?: number;
  readonly queryUsageRefreshTimeoutMs?: number;
  readonly providersTimeoutMs?: number;
  readonly cardsTimeoutMs?: number;
}

export interface Goat2UsageSummaryInput extends Partial<UsageSummaryInput> {
  readonly omitProviders?: boolean;
}

interface RefreshProvidersInput {
  readonly instanceId?: string;
  /** The composer's workspace refresh: the host scans this checkout's commands and skills. */
  readonly cwd?: string;
  readonly refreshModels?: boolean;
  readonly omitProviders?: boolean;
}

const decodeUsageSummary = Schema.decodeUnknownSync(UsageSummary);
const decodeProviderInstanceIdOption = Schema.decodeUnknownOption(ProviderInstanceId);
const FALLBACK_REFRESH_INSTANCE_ID = ProviderInstanceId.make("providers");

const NOOP_USAGE_PRICING: UsagePricingType = Schema.decodeUnknownSync(UsagePricing)({
  status: "unavailable",
  source: "goat2:thread-snapshots",
  fetchedAt: null,
  knownModels: 0,
});


const formatWireErrorDetail = (error: unknown, fallback: string): string => {
  if (error instanceof Goat2SubscriptionError) {
    return trimNonEmpty(error.message) ?? trimNonEmpty(error.code) ?? fallback;
  }
  if (error instanceof Goat2CommandError) {
    return trimNonEmpty(error.message) ?? trimNonEmpty(error.reason) ?? fallback;
  }
  if (error instanceof Goat2WireClosedError || error instanceof Goat2ResultUnknownError) {
    return trimNonEmpty(error.reason) ?? `Connection closed (${error.code})`;
  }
  if (error instanceof Goat2WireError) {
    return trimNonEmpty(error.message) ?? fallback;
  }
  if (error instanceof Error) {
    return trimNonEmpty(error.message) ?? fallback;
  }
  return fallback;
};

/**
 * One-shot snapshot of GOAT 2 `subscribe_providers`, taking the first `providers` frame up to
 * `timeoutMs` and immediately unsubscribing. Refused subscriptions degrade to `[]`; transport
 * errors propagate to the caller.
 */
export function readProvidersSnapshot(
  wire: Wire,
  timeoutMs = DEFAULT_PROVIDERS_TIMEOUT_MS,
): Effect.Effect<ReadonlyArray<ServerProviderEntry>, Goat2WireClosedError | Goat2WireError> {
  return wire.subscribe({ type: "subscribe_providers" }).pipe(
    Stream.filter(
      (frame): frame is Extract<HostFrame, { type: "providers" }> => frame.type === "providers",
    ),
    Stream.take(1),
    Stream.runHead,
    Effect.timeoutOption(Duration.millis(timeoutMs)),
    Effect.map((timed) => {
      const raw =
        Option.isSome(timed) && Option.isSome(timed.value) ? timed.value.value.providers : [];
      if (!Array.isArray(raw)) return [];
      return raw.filter(
        (entry): entry is ServerProviderEntry =>
          Boolean(
            entry &&
              typeof entry === "object" &&
              typeof entry.instanceId === "string" &&
              entry.instanceId.trim().length > 0 &&
              entry.probe &&
              typeof entry.probe === "object",
          ),
      );
    }),
    Effect.catchIf(
      (error): error is Goat2SubscriptionError => error instanceof Goat2SubscriptionError,
      (error) =>
        Effect.logWarning("GOAT 2 providers subscription refused during usage summary read", {
          code: error.code,
          message: error.message,
        }).pipe(Effect.as([] as ReadonlyArray<ServerProviderEntry>)),
    ),
  );
}

export interface LocalCardsSnapshot {
  readonly cards: Readonly<Record<string, ThreadCard>>;
  readonly timedOut: boolean;
}

/**
 * One-shot fold of local GOAT 2 thread cards from `subscribe_cards` until `cards_caught_up`
 * (or `timeoutMs`), then immediately unsubscribing.
 */
export function readLocalCardsSnapshot(
  wire: Wire,
  timeoutMs = DEFAULT_CARDS_TIMEOUT_MS,
): Effect.Effect<
  LocalCardsSnapshot,
  Goat2WireClosedError | Goat2WireError | Goat2SubscriptionError
> {
  return Effect.gen(function* () {
    const cards = new Map<string, ThreadCard>();
    const consume = wire.subscribe({ type: "subscribe_cards", after: null }).pipe(
      Stream.takeUntil((frame) => frame.type === "cards_caught_up"),
      Stream.runForEach((frame) =>
        Effect.sync(() => {
          if (frame.type === "cards_reset") {
            if (!frame.machine) cards.clear();
          } else if (frame.type === "card_changed") {
            if (frame.card.machine) return;
            const previous = cards.get(frame.card.id);
            if (previous && previous.cardSeq > frame.card.cardSeq) return;
            cards.set(frame.card.id, frame.card);
          } else if (frame.type === "card_removed") {
            if (!frame.machine) cards.delete(frame.threadId);
          }
        }),
      ),
    );
    const completed = yield* consume.pipe(Effect.timeoutOption(Duration.millis(timeoutMs)));
    return { cards: Object.fromEntries(cards), timedOut: Option.isNone(completed) };
  });
}

function toNonNegativeInt(value: number): number {
  if (!Number.isFinite(value) || value <= 0) return 0;
  const rounded = Math.round(value);
  return Number.isSafeInteger(rounded) ? rounded : Number.MAX_SAFE_INTEGER;
}

function safeAddInt(sum: number, delta: number): number {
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

function resolveUsageTimeZone(raw: string | undefined): {
  readonly timeZone: string;
  readonly formatter: Intl.DateTimeFormat;
} {
  const candidate = raw?.trim() || "UTC";
  try {
    return {
      timeZone: candidate,
      formatter: new Intl.DateTimeFormat("en-US", {
        timeZone: candidate,
        year: "numeric",
        month: "2-digit",
        day: "2-digit",
      }),
    };
  } catch {
    return {
      timeZone: "UTC",
      formatter: new Intl.DateTimeFormat("en-US", {
        timeZone: "UTC",
        year: "numeric",
        month: "2-digit",
        day: "2-digit",
      }),
    };
  }
}

function formatDayInZone(timestampMs: number, formatter: Intl.DateTimeFormat): UsageDay {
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

const ISO_DAY_PATTERN = /^\d{4}-\d{2}-\d{2}$/;

function selectLedgerWindowBucket(
  snapshot: UsageLedgerSnapshot,
  sinceDay: string | undefined,
  untilDay: string | undefined,
  todayDay: string,
  resolution: UsageResolution | undefined,
): { readonly bucket: UsageLedgerBucket; readonly exactRangeMatch: boolean } {
  if (sinceDay === undefined && untilDay === undefined) {
    return { bucket: snapshot.all, exactRangeMatch: resolution !== "hour" };
  }
  if (
    sinceDay !== undefined &&
    untilDay !== undefined &&
    ISO_DAY_PATTERN.test(sinceDay) &&
    ISO_DAY_PATTERN.test(untilDay) &&
    untilDay >= todayDay
  ) {
    const startMs = Date.parse(`${sinceDay}T00:00:00Z`);
    const endMs = Date.parse(`${untilDay}T00:00:00Z`);
    if (Number.isFinite(startMs) && Number.isFinite(endMs) && endMs >= startMs) {
      const spanDays = Math.floor((endMs - startMs) / 86_400_000) + 1;
      const endsToday = untilDay === todayDay && resolution !== "hour";
      if (sinceDay === todayDay && spanDays <= 1) {
        return { bucket: snapshot.today, exactRangeMatch: endsToday && spanDays === 1 };
      }
      if (spanDays <= 7) {
        return { bucket: snapshot.week7d, exactRangeMatch: endsToday && spanDays === 7 };
      }
      if (spanDays <= 30) {
        return { bucket: snapshot.month30d, exactRangeMatch: endsToday && spanDays === 30 };
      }
      if (spanDays <= 90 && snapshot.quarter90d !== undefined) {
        return { bucket: snapshot.quarter90d, exactRangeMatch: endsToday && spanDays === 90 };
      }
    }
  }
  return { bucket: snapshot.all, exactRangeMatch: false };
}

/**
 * True when the request reaches back past the oldest day row the host kept (it sends at most 731) and some
 * provider's day rows add up to less than its all-time total: the days then leave older usage out.
 */
function ledgerDaysMissOlderUsage(bucket: UsageLedgerBucket, sinceDay: string | undefined): boolean {
  if (bucket.byDay.length === 0) return false;
  let oldest: string | undefined;
  const dayTokens = new Map<string, number>();
  for (const row of bucket.byDay) {
    if (oldest === undefined || row.day < oldest) oldest = row.day;
    dayTokens.set(row.provider, (dayTokens.get(row.provider) ?? 0) + toNonNegativeInt(row.aggregate.totalTokens));
  }
  if (oldest !== undefined && sinceDay !== undefined && sinceDay > oldest) return false;
  return bucket.byProvider.some(
    (row) => toNonNegativeInt(row.aggregate.totalTokens) > (dayTokens.get(row.provider) ?? 0),
  );
}

function ledgerCostSource(agg: UsageLedgerAggregate): UsageCostSource {
  if (agg.eventCount > 0 && agg.unpricedEventCount >= agg.eventCount) return "unpriced";
  if (agg.reportedCostUsd !== undefined && Number.isFinite(agg.reportedCostUsd)) {
    return "providerReported";
  }
  if (agg.pricedEventCount > 0 || agg.effectiveCostUsd > 0) return "modelPriced";
  return "unpriced";
}

const UNSUPPORTED_QUERY_USAGE_CODES = new Set([
  "not_available",
  "not_authorized",
  "permission_denied",
  "forbidden",
  "unsupported",
  "unknown_frame",
  "invalid_request",
]);

function isQueryUsageUnsupportedError(error: Goat2CommandError): boolean {
  return (
    UNSUPPORTED_QUERY_USAGE_CODES.has(error.code) || UNSUPPORTED_QUERY_USAGE_CODES.has(error.reason)
  );
}

function matchesModelFilter(
  provider: UsageProviderKind,
  model: string,
  filter: UsageModelFilter | undefined,
): boolean {
  if (!filter) return true;
  const matchesSelector = (selector: {
    readonly provider?: string | undefined;
    readonly model: string;
  }) =>
    (selector.provider === undefined || selector.provider === provider) && selector.model === model;
  if (filter.include && filter.include.length > 0 && !filter.include.some(matchesSelector)) {
    return false;
  }
  if (filter.exclude && filter.exclude.length > 0 && filter.exclude.some(matchesSelector)) {
    return false;
  }
  return true;
}

/**
 * Projects a GOAT 2 host `UsageLedgerSnapshot` (returned by `query_usage`) into a v1
 * `UsageSummary` without re-streaming `subscribe_cards` or `subscribe_providers`.
 *
 * Host `bySession` is capped at `MAX_WIRE_SESSIONS = 50` per window; we only use `bySession`
 * when it is provably complete (`sum(eventCount) === totals.eventCount`, `sum(totalTokens) ===
 * totals.totalTokens`, single-model, and single-day). Otherwise we project strictly from in-range
 * `byDay` rows and, for exact windows, separate period model totals, so totals never under-report >50
 * sessions or leak tokens from outside `[sinceDay, untilDay]`.
 */
export function buildUsageSummaryFromLedgerSnapshot(input: {
  readonly snapshot: UsageLedgerSnapshot;
  readonly hostId: string;
  readonly now: number;
  readonly timeZone?: string;
  readonly sinceDay?: string;
  readonly untilDay?: string;
  readonly resolution?: UsageResolution;
  readonly modelFilter?: UsageModelFilter;
  readonly partialMessage?: string;
}): UsageSummaryType {
  const { timeZone, formatter } = resolveUsageTimeZone(input.timeZone);
  const fallbackDay = formatDayInZone(input.now, formatter);
  const { bucket, exactRangeMatch } = selectLedgerWindowBucket(
    input.snapshot,
    input.sinceDay,
    input.untilDay,
    fallbackDay,
    input.resolution,
  );
  const inRange = (day: string): boolean => {
    if (input.sinceDay !== undefined && day < input.sinceDay) return false;
    if (input.untilDay !== undefined && day > input.untilDay) return false;
    return true;
  };

  interface Acc {
    readonly day: UsageDay;
    readonly provider: UsageProviderKind;
    readonly model: string;
    uncachedInputTokens: number;
    cachedInputTokens: number;
    cacheCreationTokens: number;
    outputTokens: number;
    reasoningTokens: number;
    costUsd: number;
    records: number;
    unpricedRecords: number;
    unpricedTokens: number;
    sessions: number;
    hasProviderReported: boolean;
    hasModelPriced: boolean;
  }

  const accByKey = new Map<string, Acc>();
  const periodAccByKey = new Map<string, Acc>();
  let missingDailyBreakdown = false;
  const distinctModels = new Set<string>();
  const sessionsByProvider = new Map<UsageProviderKind, number>();

  const addRow = (
    day: UsageDay,
    provider: UsageProviderKind,
    model: string,
    agg: UsageLedgerAggregate,
    sessions: number,
    destination = accByKey,
  ) => {
    const tokenTotal =
      toNonNegativeInt(agg.inputTokens) +
      toNonNegativeInt(agg.cacheReadTokens) +
      toNonNegativeInt(agg.cacheWriteTokens) +
      toNonNegativeInt(agg.outputTokens);
    if (tokenTotal <= 0 && agg.eventCount <= 0) return;
    distinctModels.add(model);
    const key = `${day}\u0000${provider}\u0000${model}`;
    let acc = destination.get(key);
    if (acc === undefined) {
      acc = {
        day,
        provider,
        model,
        uncachedInputTokens: 0,
        cachedInputTokens: 0,
        cacheCreationTokens: 0,
        outputTokens: 0,
        reasoningTokens: 0,
        costUsd: 0,
        records: 0,
        unpricedRecords: 0,
        unpricedTokens: 0,
        sessions: 0,
        hasProviderReported: false,
        hasModelPriced: false,
      };
      destination.set(key, acc);
    }
    acc.uncachedInputTokens = safeAddInt(acc.uncachedInputTokens, agg.inputTokens);
    acc.cachedInputTokens = safeAddInt(acc.cachedInputTokens, agg.cacheReadTokens);
    acc.cacheCreationTokens = safeAddInt(acc.cacheCreationTokens, agg.cacheWriteTokens);
    acc.outputTokens = safeAddInt(acc.outputTokens, agg.outputTokens);
    acc.reasoningTokens = safeAddInt(acc.reasoningTokens, agg.reasoningTokens);
    acc.costUsd = safeAddFinite(acc.costUsd, agg.effectiveCostUsd);
    acc.records = safeAddInt(acc.records, agg.eventCount);
    acc.unpricedRecords = safeAddInt(acc.unpricedRecords, agg.unpricedEventCount);
    const source = ledgerCostSource(agg);
    if (source === "unpriced") {
      acc.unpricedTokens = safeAddInt(acc.unpricedTokens, tokenTotal);
    } else if (source === "providerReported") {
      acc.hasProviderReported = true;
    } else {
      acc.hasModelPriced = true;
    }
    acc.sessions = safeAddInt(acc.sessions, sessions);
  };

  let sessionEventSum = 0;
  let sessionTokenSum = 0;
  let sessionsAreCompleteAndExact = bucket.bySession.length > 0;
  for (const session of bucket.bySession) {
    sessionEventSum += toNonNegativeInt(session.aggregate.eventCount);
    sessionTokenSum += toNonNegativeInt(session.aggregate.totalTokens);
    const provider = ledgerProviderToUsageProviderKind(session.provider);
    if (provider !== null) {
      sessionsByProvider.set(provider, (sessionsByProvider.get(provider) ?? 0) + 1);
    }
    if (
      session.models.length !== 1 ||
      session.firstSeen === undefined ||
      session.lastSeen === undefined
    ) {
      sessionsAreCompleteAndExact = false;
    } else {
      const firstMs = Date.parse(session.firstSeen);
      const lastMs = Date.parse(session.lastSeen);
      if (
        !Number.isFinite(firstMs) ||
        !Number.isFinite(lastMs) ||
        formatDayInZone(firstMs, formatter) !== formatDayInZone(lastMs, formatter)
      ) {
        sessionsAreCompleteAndExact = false;
      }
    }
  }
  if (
    sessionEventSum !== toNonNegativeInt(bucket.totals.eventCount) ||
    sessionTokenSum !== toNonNegativeInt(bucket.totals.totalTokens)
  ) {
    sessionsAreCompleteAndExact = false;
  }

  if (sessionsAreCompleteAndExact) {
    for (const session of bucket.bySession) {
      const provider = ledgerProviderToUsageProviderKind(session.provider);
      if (provider === null) continue;
      const tsRaw = session.lastSeen ?? session.firstSeen ?? input.snapshot.generatedAt;
      const parsedMs = Date.parse(tsRaw);
      const day = Number.isFinite(parsedMs) ? formatDayInZone(parsedMs, formatter) : fallbackDay;
      if (!inRange(day)) continue;
      const model = session.models[0]?.trim() || "Unknown model";
      if (!matchesModelFilter(provider, model, input.modelFilter)) continue;
      addRow(day, provider, model, session.aggregate, 1);
    }
  } else {
    const providers = new Set<UsageProviderKind>();
    for (const row of bucket.byProvider) {
      const kind = ledgerProviderToUsageProviderKind(row.provider);
      if (kind !== null) providers.add(kind);
    }
    for (const provider of providers) {
      const modelRows = bucket.byModel.filter(
        (row) => ledgerProviderToUsageProviderKind(row.provider) === provider,
      );
      const allProviderDayRows = bucket.byDay.filter(
        (row) =>
          ledgerProviderToUsageProviderKind(row.provider) === provider &&
          ISO_DAY_PATTERN.test(row.day),
      );
      const dayRows = allProviderDayRows
        .filter((row) => inRange(row.day))
        .sort((a, b) => a.day.localeCompare(b.day));
      const providerSessions = sessionsByProvider.get(provider) ?? 1;
      if (dayRows.length === 0) {
        // Never leak usage from outside [sinceDay, untilDay] when no in-range day rows exist.
        // Only emit bucket model rows when the caller requested an unbounded range and the host
        // omitted day rows completely.
        if (
          input.sinceDay === undefined &&
          input.untilDay === undefined &&
          allProviderDayRows.length === 0 &&
          modelRows.length > 0
        ) {
          missingDailyBreakdown = true;
          let assignedSessions = false;
          for (const modelRow of modelRows) {
            const modelName = modelRow.model.trim() || "Unknown model";
            if (!matchesModelFilter(provider, modelName, input.modelFilter)) continue;
            addRow(
              fallbackDay,
              provider,
              modelName,
              modelRow.aggregate,
              assignedSessions ? 0 : providerSessions,
              periodAccByKey,
            );
            assignedSessions = true;
          }
        }
        continue;
      }
      if (modelRows.length === 1) {
        // Single-model provider: host `byDay` gives exact per-day breakdown with zero invention.
        const onlyModel = modelRows[0]!.model.trim() || "Unknown model";
        if (!matchesModelFilter(provider, onlyModel, input.modelFilter)) continue;
        for (let i = 0; i < dayRows.length; i++) {
          const dayRow = dayRows[i]!;
          addRow(
            UsageDay.make(dayRow.day),
            provider,
            onlyModel,
            dayRow.aggregate,
            i === 0 ? providerSessions : 0,
          );
        }
      } else if (modelRows.length > 1) {
        const providerAllDaysInRange = dayRows.length === allProviderDayRows.length;
        const modelTokenSum = modelRows.reduce(
          (sum, row) => sum + toNonNegativeInt(row.aggregate.totalTokens),
          0,
        );
        const dayTokenSum = dayRows.reduce(
          (sum, row) => sum + toNonNegativeInt(row.aggregate.totalTokens),
          0,
        );
        const hasPeriodModels =
          exactRangeMatch && providerAllDaysInRange && modelTokenSum === dayTokenSum;
        const allModelsSelected = modelRows.every((row) =>
          matchesModelFilter(provider, row.model.trim() || "Unknown model", input.modelFilter),
        );
        if (hasPeriodModels) {
          // Model totals cover the period, not any particular day.
          let assignedSessions = false;
          for (const modelRow of modelRows) {
            const modelName = modelRow.model.trim() || "Unknown model";
            if (!matchesModelFilter(provider, modelName, input.modelFilter)) continue;
            addRow(
              fallbackDay,
              provider,
              modelName,
              modelRow.aggregate,
              assignedSessions ? 0 : providerSessions,
              periodAccByKey,
            );
            assignedSessions = true;
          }
        }
        if (!allModelsSelected) {
          missingDailyBreakdown = true;
          continue;
        }
        // The host has provider/day totals but no day/model intersection.
        for (let i = 0; i < dayRows.length; i++) {
          const dayRow = dayRows[i]!;
          addRow(
            UsageDay.make(dayRow.day),
            provider,
            "All models",
            dayRow.aggregate,
            i === 0 ? providerSessions : 0,
          );
        }
      } else {
        if (!matchesModelFilter(provider, "Unknown model", input.modelFilter)) continue;
        for (let i = 0; i < dayRows.length; i++) {
          const dayRow = dayRows[i]!;
          addRow(
            UsageDay.make(dayRow.day),
            provider,
            "Unknown model",
            dayRow.aggregate,
            i === 0 ? providerSessions : 0,
          );
        }
      }
    }
  }

  const toBuckets = (accumulators: Map<string, Acc>): UsageBucket[] =>
    [...accumulators.values()]
      .sort(
        (a, b) =>
          a.day.localeCompare(b.day) ||
          a.provider.localeCompare(b.provider) ||
          a.model.localeCompare(b.model),
      )
      .map((acc) => {
        const costSource: UsageCostSource =
          acc.records > 0 && acc.unpricedRecords >= acc.records
            ? "unpriced"
            : acc.hasProviderReported
              ? "providerReported"
              : acc.hasModelPriced
                ? "modelPriced"
                : "unpriced";
        return {
          day: acc.day,
          provider: acc.provider,
          model: acc.model,
          sourcePath: `goat2:usage-ledger/${acc.provider}`,
          totals: {
            uncachedInputTokens: acc.uncachedInputTokens,
            cachedInputTokens: acc.cachedInputTokens,
            cacheCreationTokens: acc.cacheCreationTokens,
            outputTokens: acc.outputTokens,
            reasoningTokens: acc.reasoningTokens,
          },
          costUsd: acc.costUsd,
          cacheSavingsUsd: 0,
          costSource,
          records: acc.records,
          unpricedRecords: acc.unpricedRecords,
          unpricedTokens: acc.unpricedTokens,
          sessions: acc.sessions,
        };
      });
  const buckets = toBuckets(accByKey);
  const periodModels = toBuckets(periodAccByKey).map(({ day: _day, ...model }) => model);

  const hourlyPartialMessage =
    input.resolution === "hour"
      ? "Hourly breakdown is not yet available from the host usage ledger; showing daily totals for this range."
      : undefined;
  let effectivePartialMessage =
    input.partialMessage !== undefined && hourlyPartialMessage !== undefined
      ? `${input.partialMessage} ${hourlyPartialMessage}`
      : (input.partialMessage ?? hourlyPartialMessage);
  if (bucket === input.snapshot.all && ledgerDaysMissOlderUsage(bucket, input.sinceDay)) {
    const message =
      "This host keeps daily rows for its latest 731 days, so older usage is not in these totals.";
    effectivePartialMessage = effectivePartialMessage
      ? `${effectivePartialMessage} ${message}`
      : message;
  }
  if (missingDailyBreakdown) {
    const message =
      "Daily breakdown for this usage is not available from the host usage ledger.";
    effectivePartialMessage = effectivePartialMessage
      ? `${effectivePartialMessage} ${message}`
      : message;
  }

  const sources: UsageSource[] = [];
  const seenSourceProviders = new Set<UsageProviderKind>();
  for (const row of bucket.byProvider) {
    const provider = ledgerProviderToUsageProviderKind(row.provider);
    if (provider === null || seenSourceProviders.has(provider)) continue;
    seenSourceProviders.add(provider);
    const distinctSessions =
      sessionsByProvider.get(provider) ?? (row.aggregate.eventCount > 0 ? 1 : 0);
    sources.push({
      fingerprint: {
        hostId: input.hostId,
        provider,
        resolvedHomePath: `goat2:usage-ledger/${provider}`,
        volumeId: "",
      },
      status: effectivePartialMessage !== undefined ? "partial" : "ok",
      scannedFiles: distinctSessions,
      skippedFiles: 0,
      malformedRecords: 0,
      distinctSessions,
      message: effectivePartialMessage ?? null,
    });
  }

  const firstBucket = buckets[0];
  const lastBucket = buckets[buckets.length - 1];
  const sinceDay =
    firstBucket !== undefined
      ? firstBucket.day
      : input.sinceDay !== undefined && ISO_DAY_PATTERN.test(input.sinceDay)
        ? UsageDay.make(input.sinceDay)
        : fallbackDay;
  const untilDay =
    lastBucket !== undefined
      ? lastBucket.day
      : input.untilDay !== undefined && ISO_DAY_PATTERN.test(input.untilDay)
        ? UsageDay.make(input.untilDay)
        : fallbackDay;
  const fetchedAt = Number.isFinite(Date.parse(input.snapshot.generatedAt))
    ? input.snapshot.generatedAt
    : new Date(input.now).toISOString();

  return decodeUsageSummary({
    contractVersion: USAGE_CONTRACT_VERSION,
    readAt: new Date(input.now).toISOString(),
    timeZone,
    sinceDay,
    untilDay,
    buckets,
    ...(periodModels.length > 0 ? { periodModels } : {}),
    sources,
    pricing: {
      status: "cached",
      source: GOAT2_LEDGER_PRICING_SOURCE,
      fetchedAt,
      knownModels: distinctModels.size,
    },
    scanDurationMs: 0,
    ...(input.modelFilter !== undefined ? { modelFilter: input.modelFilter } : {}),
  });
}

type QueryUsageLedgerOutcome =
  | { readonly kind: "snapshot"; readonly snapshot: UsageLedgerSnapshot }
  | { readonly kind: "unsupported" }
  | { readonly kind: "timedOut" };

/**
 * Fast path: queries the host's cached `UsageLedgerService` via `query_usage`.
 * Explicitly distinguishes unsupported/denied (older host -> safe to fall back) from a timeout
 * (supported host still scanning -> re-query cached ledger instead of switching data models).
 */
export function queryGoat2UsageLedgerSnapshot(
  wire: Wire,
  options: { readonly refresh?: boolean; readonly timeoutMs?: number } = {},
): Effect.Effect<
  QueryUsageLedgerOutcome,
  Goat2WireClosedError | Goat2WireError | Goat2CommandError
> {
  const timeoutMs = options.timeoutMs ?? DEFAULT_QUERY_USAGE_TIMEOUT_MS;
  return wire
    .queryUsage(options.refresh !== undefined ? { refresh: options.refresh } : undefined)
    .pipe(
      Effect.timeoutOption(Duration.millis(timeoutMs)),
      Effect.map((timed): QueryUsageLedgerOutcome => {
        if (Option.isNone(timed)) return { kind: "timedOut" };
        if (timed.value === null) return { kind: "unsupported" };
        return { kind: "snapshot", snapshot: timed.value };
      }),
      Effect.catchIf(
        (error): error is Goat2CommandError =>
          error instanceof Goat2CommandError && isQueryUsageUnsupportedError(error),
        () => Effect.succeed<QueryUsageLedgerOutcome>({ kind: "unsupported" }),
      ),
    );
}

/**
 * Implements v1 `server.getUsageSummary` over GOAT 2:
 * 1. Fast path: queries the host's in-memory Rust `UsageLedgerService` via `query_usage`
 *    (zero `subscribe_cards { after: null }` or `subscribe_providers` storms). If a forced
 *    refresh times out, re-queries the cached ledger (`refresh: false`) instead of switching
 *    data sources.
 * 2. Fallback (older hosts that explicitly lack or refuse `query_usage`): reuses already-synced
 *    local cards from the live shell cursor store if present, otherwise runs bounded one-shot
 *    `subscribe_providers` + `subscribe_cards` snapshots.
 */
export function getGoat2UsageSummary(
  wire: Wire,
  input: unknown,
  options: Goat2UsageSummaryOptions = {},
): Effect.Effect<UsageSummaryType, UsageReadError> {
  const typedInput =
    input && typeof input === "object" ? (input as Goat2UsageSummaryInput) : undefined;
  const wantRefresh = typedInput?.awaitRefresh === true;
  const omitProviders = typedInput?.omitProviders === true;
  const cachedTimeoutMs = options.queryUsageTimeoutMs ?? DEFAULT_QUERY_USAGE_TIMEOUT_MS;
  const refreshTimeoutMs =
    options.queryUsageRefreshTimeoutMs ?? DEFAULT_QUERY_USAGE_REFRESH_TIMEOUT_MS;
  const providersTimeoutMs = options.providersTimeoutMs ?? DEFAULT_PROVIDERS_TIMEOUT_MS;
  const cardsTimeoutMs = options.cardsTimeoutMs ?? DEFAULT_CARDS_TIMEOUT_MS;

  return Effect.gen(function* () {
    const hello = yield* wire.hello;
    const initialOutcome = yield* queryGoat2UsageLedgerSnapshot(wire, {
      refresh: wantRefresh,
      timeoutMs: wantRefresh ? refreshTimeoutMs : cachedTimeoutMs,
    });

    const decodeLedger = (snapshot: UsageLedgerSnapshot, partialMessage?: string) =>
      Effect.gen(function* () {
        const now = yield* Clock.currentTimeMillis;
        return yield* Effect.try({
          try: () =>
            buildUsageSummaryFromLedgerSnapshot({
              snapshot,
              hostId: hello.environmentId,
              now,
              ...(typedInput?.timeZone !== undefined ? { timeZone: typedInput.timeZone } : {}),
              ...(typedInput?.sinceDay !== undefined
                ? { sinceDay: String(typedInput.sinceDay) }
                : {}),
              ...(typedInput?.untilDay !== undefined
                ? { untilDay: String(typedInput.untilDay) }
                : {}),
              ...(typedInput?.resolution !== undefined
                ? { resolution: typedInput.resolution }
                : {}),
              ...(typedInput?.modelFilter !== undefined
                ? { modelFilter: typedInput.modelFilter }
                : {}),
              ...(partialMessage !== undefined ? { partialMessage } : {}),
            }),
          catch: (cause) =>
            new UsageReadError({
              reason: "scanFailed",
              detail: formatWireErrorDetail(cause, "Could not decode GOAT 2 usage ledger summary."),
              cause,
            }),
        });
      });

    if (initialOutcome.kind === "snapshot") {
      return yield* decodeLedger(initialOutcome.snapshot);
    }

    if (initialOutcome.kind === "timedOut") {
      if (wantRefresh) {
        // Re-query the cached ledger rather than jumping to the card/provider data model.
        const cachedOutcome = yield* queryGoat2UsageLedgerSnapshot(wire, {
          refresh: false,
          timeoutMs: cachedTimeoutMs,
        });
        if (cachedOutcome.kind === "snapshot") {
          return yield* decodeLedger(
            cachedOutcome.snapshot,
            "Usage refresh timed out; showing cached ledger totals.",
          );
        }
      }
      return yield* Effect.fail(
        new UsageReadError({
          reason: "scanFailed",
          detail: "Timed out waiting for host usage ledger.",
        }),
      );
    }

    // Host explicitly does not support `query_usage`: fall back to cached shell cards or streams.
    // Honors `omitProviders: true` by skipping `subscribe_providers` on the fallback path.
    const cachedCards = readCachedGoat2LocalCards(hello.environmentId);
    const readProviders = (timeoutMs: number) =>
      omitProviders
        ? Effect.succeed<ReadonlyArray<ServerProviderEntry>>([])
        : readProvidersSnapshot(wire, timeoutMs);
    const [entries, cardsSnapshot] =
      cachedCards !== null
        ? yield* Effect.all(
            [
              readProviders(Math.min(providersTimeoutMs, 1_500)),
              Effect.succeed<LocalCardsSnapshot>({ cards: cachedCards, timedOut: false }),
            ],
            { concurrency: "unbounded" },
          )
        : yield* Effect.all(
            [readProviders(providersTimeoutMs), readLocalCardsSnapshot(wire, cardsTimeoutMs)],
            { concurrency: "unbounded" },
          );
    const now = yield* Clock.currentTimeMillis;
    const builtSummary = buildSnapshotUsageSummary({
      cards: cardsSnapshot.cards,
      entries,
      now,
      hostId: hello.environmentId,
      ...(typedInput?.timeZone !== undefined ? { timeZone: typedInput.timeZone } : {}),
    });
    const rawSummary = cardsSnapshot.timedOut
      ? {
          ...builtSummary,
          sources: builtSummary.sources.map((source) => ({
            ...source,
            status: "partial" as const,
            message: "Timed out waiting for all threads; totals may be incomplete.",
          })),
        }
      : builtSummary;
    return yield* Effect.try({
      try: () => decodeUsageSummary(rawSummary),
      catch: (cause) =>
        new UsageReadError({
          reason: "scanFailed",
          detail: formatWireErrorDetail(cause, "Could not decode GOAT 2 usage summary."),
          cause,
        }),
    });
  }).pipe(
    Effect.mapError((error) =>
      error instanceof UsageReadError
        ? error
        : new UsageReadError({
            reason: "scanFailed",
            detail: formatWireErrorDetail(error, "Could not read GOAT 2 usage summary."),
            cause: error,
          }),
    ),
  );
}

/**
 * Implements v1 `server.refreshProviders` by forwarding `refresh_providers` to the GOAT 2 host.
 * Updated providers arrive asynchronously via `subscribe_providers` -> `providerStatuses`.
 */
export function refreshGoat2Providers(
  wire: Wire,
  input: unknown,
): Effect.Effect<ServerProviderUpdatedPayload, ProviderSetupError> {
  const raw = input && typeof input === "object" ? (input as RefreshProvidersInput) : undefined;
  const instanceId = trimNonEmpty(raw?.instanceId);
  const cwd = trimNonEmpty(raw?.cwd);
  const refreshModels = typeof raw?.refreshModels === "boolean" ? raw.refreshModels : undefined;
  const errorInstanceId = Option.getOrElse(
    decodeProviderInstanceIdOption(instanceId),
    () => FALLBACK_REFRESH_INSTANCE_ID,
  );
  const body: CommandBody = {
    type: "refresh_providers",
    ...(instanceId !== undefined ? { instanceId } : {}),
    ...(cwd !== undefined ? { cwd } : {}),
    ...(refreshModels !== undefined ? { refreshModels } : {}),
  };

  return wire.command(body).pipe(
    Effect.as<ServerProviderUpdatedPayload>({ providers: [] }),
    Effect.mapError(
      (error) =>
        new ProviderSetupError({
          instanceId: errorInstanceId,
          operation: "refresh",
          detail: formatWireErrorDetail(error, "Could not refresh GOAT 2 providers."),
          cause: error,
        }),
    ),
  );
}

/**
 * Implements v1 `server.refreshUsageRates` as a safe no-op for GOAT 2 thread-snapshot usage.
 */
export function refreshGoat2UsageRates(): Effect.Effect<UsagePricingType, never> {
  return Effect.succeed(NOOP_USAGE_PRICING);
}

export const registerGoat2UsageMethods = () => ({
  [WS_METHODS.serverGetUsageSummary]: (wire: Wire, input: unknown) =>
    getGoat2UsageSummary(wire, input),
  [WS_METHODS.serverRefreshProviders]: (wire: Wire, input: unknown) =>
    refreshGoat2Providers(wire, input),
  [WS_METHODS.serverRefreshUsageRates]: () => refreshGoat2UsageRates(),
  [GOAT2_SUBSCRIBE_FLEET_USAGE_METHOD]: (wire: Wire) => Stream.unwrap(Effect.gen(function* () {
    if (wire.fleetUsage() === null) {
      yield* wire.probe.pipe(Effect.timeoutOption(Duration.seconds(5)));
    }
    return wire.fleetUsage() === true ? subscribeGoat2FleetUsage(wire) : Stream.empty;
  })),
  [GOAT2_SCOPED_USAGE_LEDGER_METHOD]: (wire: Wire, input: unknown) => queryGoat2ScopedUsageLedger(wire, input),
});

/** Every machine's provider limits after one applied fleet usage frame. */
export interface Goat2FleetUsageUpdate {
  /** seq of the last applied frame of the current subscription. */
  readonly seq: number;
  /** Machines with readings, sorted by node id; an offline machine keeps its last readings, state and lastSeenAt. */
  readonly machines: ReadonlyArray<FleetMachineUsage>;
}

const isFleetUsageFrame = (frame: HostFrame): frame is FleetUsageFrame =>
  frame.type === "fleet_usage" || frame.type === "fleet_usage_delta";

/** Marks the frame that left the fold waiting for a new snapshot. */
const FLEET_USAGE_RESYNC = Symbol("fleetUsageResync");

/**
 * Follows the host's `subscribe_fleet_usage` (lane goat2_p6_fleet_usage): one update per `fleet_usage` snapshot and per
 * applied `fleet_usage_delta`, folded with @goat2/client's fleetUsage reducer. Duplicate deltas emit nothing. On a seq
 * gap the subscription ends and a new one starts; the readings stay as they were until its snapshot. Serve it only
 * when `wire.fleetUsage()` is true: a host without the feed refuses it (Goat2SubscriptionError).
 */
export function subscribeGoat2FleetUsage(
  wire: Wire,
): Stream.Stream<Goat2FleetUsageUpdate, Goat2SubscriptionError | Goat2WireClosedError | Goat2WireError> {
  return Stream.suspend(() => {
    let state: FleetUsageState = createFleetUsageState();
    const once = (): Stream.Stream<
      Goat2FleetUsageUpdate,
      Goat2SubscriptionError | Goat2WireClosedError | Goat2WireError
    > =>
      wire.subscribe({ type: "subscribe_fleet_usage" }).pipe(
        Stream.filter(isFleetUsageFrame),
        // Each update is taken when its frame is folded: frames that arrive together come as one chunk.
        Stream.map((frame): Goat2FleetUsageUpdate | typeof FLEET_USAGE_RESYNC | null => {
          const next = applyFleetUsageFrame(state, frame);
          if (next === state) return null;
          state = next;
          if (next.needsResync) return FLEET_USAGE_RESYNC;
          return { seq: next.seq, machines: fleetUsageMachines(next) };
        }),
        // Ending the stream unsubscribes; the resync below subscribes again.
        Stream.takeUntil((update) => update === FLEET_USAGE_RESYNC),
        Stream.filter((update): update is Goat2FleetUsageUpdate => update !== null && update !== FLEET_USAGE_RESYNC),
      );
    const follow = (): Stream.Stream<
      Goat2FleetUsageUpdate,
      Goat2SubscriptionError | Goat2WireClosedError | Goat2WireError
    > => Stream.concat(once(), Stream.suspend(() => (state.needsResync ? follow() : Stream.empty)));
    return follow();
  });
}
