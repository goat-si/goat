// Pure data adapters for GOAT 2's Live Usage Dashboard (P6-U #6E):
// 1. Maps W4-1 live ServerProviderEntry.usage across all 7+ providers into GOAT 1 ServerProviderUsageWindow rows.
// 2. Aggregates live hostState.cards[*].contextUsage (ThreadTokenUsageSnapshot) by provider, model, token type, and top threads.
// 3. Reads/writes local custom price overrides under "goat2:usage-price-overrides.v1" and estimates USD cost.
import type {
  ProviderUsageWindow,
  ServerProviderEntry,
  ThreadCard,
  ThreadTokenUsageSnapshot,
} from "@goat2/contracts-rs";
import {
  isProviderDriverKind,
  ProviderDriverKind,
  type ServerProvider,
  type ServerProviderUsageWindow,
  type UsageModelPriceOverride,
  type UsageProviderKind,
} from "@goat/contracts";
import {
  PROVIDER_ORDER,
  PROVIDER_PRESENTATION,
} from "../../../components/usage/usageProviders";
import { tokenTypeSegments } from "../../../components/usage/usageBreakdown";
import type { ShareSegment } from "../../../components/usage/UsageShareBar";
import { providerClients } from "../../../components/settings/providerDriverMeta";

export const PRICE_OVERRIDES_STORAGE_KEY = "goat2:usage-price-overrides.v1";

const DRIVER_TO_USAGE_KIND: ReadonlyMap<string, UsageProviderKind> = new Map<
  string,
  UsageProviderKind
>([
  ["codex", "codex"],
  ["claudeAgent", "claude"],
  ["claude", "claude"],
  ["grok", "grok"],
  ["cursor", "cursor"],
  ["opencode", "opencode"],
  ["antigravity", "antigravity"],
  ["pi", "pi"],
  ["omo", "omo"],
  ["muse", "muse"],
]);

const FORBIDDEN_RECORD_KEYS = new Set(["__proto__", "constructor", "prototype"]);
const FALLBACK_V1_DRIVER: ServerProvider["driver"] = ProviderDriverKind.make("acpRegistry");

export function isSafeOverrideKey(model: string): boolean {
  return model.length > 0 && !FORBIDDEN_RECORD_KEYS.has(model);
}

const VALID_WINDOW_KINDS = new Set<ServerProviderUsageWindow["kind"]>([
  "session",
  "weekly",
  "monthly",
  "other",
]);

export function driverToUsageProviderKind(driver: string): UsageProviderKind | null {
  return DRIVER_TO_USAGE_KIND.get(driver) ?? null;
}

export function inferDriverFromInstanceId(instanceId: string): string {
  const lower = instanceId.toLowerCase();
  if (lower === "codex" || lower.startsWith("codex-") || lower.startsWith("codex:")) return "codex";
  if (lower === "claudeagent" || lower.startsWith("claude")) return "claudeAgent";
  if (lower === "antigravity" || lower.startsWith("antigravity")) return "antigravity";
  if (lower === "cursor" || lower.startsWith("cursor")) return "cursor";
  if (lower === "grok" || lower.startsWith("grok")) return "grok";
  if (lower === "opencode" || lower.startsWith("opencode")) return "opencode";
  if (lower === "pi" || lower.startsWith("pi-") || lower.startsWith("pi:")) return "pi";
  if (lower === "muse" || lower.startsWith("muse")) return "muse";
  if (lower === "omo" || lower.startsWith("omo")) return "omo";
  if (lower.startsWith("acp")) return "acpRegistry";
  return instanceId;
}

export function providerLabelForDriver(driver: string): string {
  const kind = driverToUsageProviderKind(driver);
  if (kind) return PROVIDER_PRESENTATION[kind].label;
  return providerClients.get(driver as ServerProvider["driver"])?.label ?? driver;
}

export function providerColorForDriver(driver: string): string {
  const kind = driverToUsageProviderKind(driver);
  if (kind) return PROVIDER_PRESENTATION[kind].color;
  return "var(--foreground)";
}

export function asV1DriverKind(driver: string): ServerProvider["driver"] {
  const kind = driverToUsageProviderKind(driver);
  if (kind) return PROVIDER_PRESENTATION[kind].driverKind;
  // Also require membership in providerClients (a Map) so Object.prototype keys like "toString" or
  // "constructor" never reach lifted ProviderInstanceIcon's plain-object PROVIDER_ICON_BY_PROVIDER lookup.
  if (isProviderDriverKind(driver) && providerClients.get(driver) !== undefined) {
    return driver;
  }
  return FALLBACK_V1_DRIVER;
}

function validIso(value: string | undefined): string | undefined {
  if (typeof value !== "string" || value.trim().length === 0) return undefined;
  return Number.isFinite(Date.parse(value)) ? value : undefined;
}

function clampPercent(value: number): number {
  return Math.min(100, Math.max(0, value));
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
      ? Math.round(window.windowDurationMins)
      : undefined;
  const modelIds =
    Array.isArray(window.modelIds) && window.modelIds.length > 0
      ? window.modelIds.filter((item): item is string => typeof item === "string" && item.trim().length > 0)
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

export type ProviderUsageCardStatus =
  | "ready"
  | "exhausted"
  | "stale"
  | "unavailable"
  | "unauthenticated"
  | "no_reading"
  | "disabled";

export interface ProviderUsageCardModel {
  readonly instanceId: string;
  readonly driver: string;
  readonly v1Driver: ServerProvider["driver"];
  readonly providerKind: UsageProviderKind | null;
  readonly driverLabel: string;
  readonly displayName: string | null;
  readonly accountLabel: string | null;
  readonly accountEmail: string | null;
  readonly status: ProviderUsageCardStatus;
  readonly windows: ReadonlyArray<ServerProviderUsageWindow>;
  readonly checkedAt: string | null;
  readonly statusMessage: string | null;
  readonly enabled: boolean;
  readonly installed: boolean;
}

function isWindowExhaustedNow(window: ServerProviderUsageWindow, now: number): boolean {
  if (window.resetsAt && Date.parse(window.resetsAt) <= now) return false;
  if (window.exhausted !== undefined) return window.exhausted;
  return window.usedPercent >= 100;
}

export function mapProviderEntryToUsageCard(
  entry: ServerProviderEntry,
  now: number,
): ProviderUsageCardModel {
  const providerKind = driverToUsageProviderKind(entry.driver);
  const driverLabel = providerLabelForDriver(entry.driver);
  const displayName = entry.displayName?.trim() ? entry.displayName.trim() : null;
  const accountLabel = entry.probe.auth.label?.trim() ? entry.probe.auth.label.trim() : null;
  const accountEmail = entry.probe.auth.email?.trim() ? entry.probe.auth.email.trim() : null;

  const usage =
    entry.usage && entry.usage.providerInstanceId === entry.instanceId ? entry.usage : undefined;
  const checkedAt = validIso(usage?.checkedAt) ?? null;
  const windows: ServerProviderUsageWindow[] = [];
  const seenIds = new Set<string>();
  if (usage && Array.isArray(usage.windows)) {
    for (const raw of usage.windows) {
      const mapped = mapProviderUsageWindowToV1(raw);
      if (mapped && !seenIds.has(mapped.id)) {
        seenIds.add(mapped.id);
        windows.push(mapped);
      }
    }
  }

  let status: ProviderUsageCardStatus;
  let statusMessage: string | null = null;

  if (!entry.enabled && windows.length === 0) {
    status = "disabled";
    statusMessage = "Provider is disabled in Settings.";
  } else if (usage?.status === "unavailable") {
    status = "unavailable";
    statusMessage = "Usage limits unavailable from this provider.";
  } else if (windows.length > 0) {
    const anyExhausted = windows.some((w) => isWindowExhaustedNow(w, now));
    const allExpired =
      windows.every((w) => w.resetsAt !== undefined && Date.parse(w.resetsAt) <= now);
    if (anyExhausted) {
      status = "exhausted";
      statusMessage = "One or more rate-limit windows are exhausted.";
    } else if (usage?.status === "stale" || allExpired) {
      status = "stale";
      statusMessage = "Last reported reading may be out of date.";
    } else {
      status = "ready";
    }
  } else if (entry.probe.auth.status === "unauthenticated") {
    status = "unauthenticated";
    statusMessage = entry.probe.message ?? "Sign in to view live rate limits.";
  } else {
    status = "no_reading";
    statusMessage =
      entry.probe.installed
        ? "No rate-limit reading reported yet. Refresh or run a turn to populate."
        : (entry.probe.message ?? "Provider CLI is not installed.");
  }

  return {
    instanceId: entry.instanceId,
    driver: entry.driver,
    v1Driver: asV1DriverKind(entry.driver),
    providerKind,
    driverLabel,
    displayName,
    accountLabel,
    accountEmail,
    status,
    windows,
    checkedAt,
    statusMessage,
    enabled: entry.enabled,
    installed: entry.probe.installed,
  };
}

function providerOrderRank(driver: string): number {
  const kind = driverToUsageProviderKind(driver);
  if (kind) {
    const idx = PROVIDER_ORDER.indexOf(kind);
    if (idx >= 0) return idx;
  }
  return PROVIDER_ORDER.length + 1;
}

export function buildProviderUsageCards(
  entries: ReadonlyArray<ServerProviderEntry>,
  now: number,
  hiddenProviders: ReadonlySet<UsageProviderKind> = new Set(),
): ProviderUsageCardModel[] {
  return entries
    .filter((entry) => {
      // Show every enabled provider OR any provider that carries a live usage snapshot.
      const hasUsage = entry.usage !== undefined && entry.usage.providerInstanceId === entry.instanceId;
      if (!entry.enabled && !hasUsage) return false;
      const kind = driverToUsageProviderKind(entry.driver);
      if (kind && hiddenProviders.has(kind)) return false;
      return true;
    })
    .map((entry) => mapProviderEntryToUsageCard(entry, now))
    .sort((a, b) => {
      const aHasWindows = a.windows.length > 0 ? 0 : 1;
      const bHasWindows = b.windows.length > 0 ? 0 : 1;
      if (aHasWindows !== bHasWindows) return aHasWindows - bHasWindows;
      const rankDiff = providerOrderRank(a.driver) - providerOrderRank(b.driver);
      if (rankDiff !== 0) return rankDiff;
      return (a.displayName ?? a.instanceId).localeCompare(b.displayName ?? b.instanceId);
    });
}

// ---------------------------------------------------------------------------
// Local Custom Price Overrides (localStorage "goat2:usage-price-overrides.v1")
// ---------------------------------------------------------------------------

function isFiniteNonNegative(value: unknown): value is number {
  return typeof value === "number" && Number.isFinite(value) && value >= 0;
}

export function readLocalPriceOverrides(): Record<string, UsageModelPriceOverride> {
  if (typeof window === "undefined") return {};
  try {
    const raw = window.localStorage.getItem(PRICE_OVERRIDES_STORAGE_KEY);
    if (!raw) return {};
    const parsed: unknown = JSON.parse(raw);
    if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) return {};
    const out: Record<string, UsageModelPriceOverride> = {};
    for (const [model, value] of Object.entries(parsed as Record<string, unknown>)) {
      const trimmed = model.trim();
      if (!isSafeOverrideKey(trimmed) || !value || typeof value !== "object" || Array.isArray(value)) {
        continue;
      }
      const rec = value as Record<string, unknown>;
      if (
        !isFiniteNonNegative(rec.inputCostPerMillionTokens) ||
        !isFiniteNonNegative(rec.outputCostPerMillionTokens)
      ) {
        continue;
      }
      const entry: UsageModelPriceOverride = {
        inputCostPerMillionTokens: rec.inputCostPerMillionTokens,
        outputCostPerMillionTokens: rec.outputCostPerMillionTokens,
        ...(isFiniteNonNegative(rec.cacheReadCostPerMillionTokens)
          ? { cacheReadCostPerMillionTokens: rec.cacheReadCostPerMillionTokens }
          : {}),
        ...(isFiniteNonNegative(rec.cacheWriteCostPerMillionTokens)
          ? { cacheWriteCostPerMillionTokens: rec.cacheWriteCostPerMillionTokens }
          : {}),
      };
      Object.defineProperty(out, trimmed, {
        value: entry,
        enumerable: true,
        writable: true,
        configurable: true,
      });
    }
    return out;
  } catch {
    return {};
  }
}

export function writeLocalPriceOverrides(
  overrides: Readonly<Record<string, UsageModelPriceOverride>>,
): boolean {
  if (typeof window === "undefined") return false;
  try {
    const safe: Record<string, UsageModelPriceOverride> = {};
    for (const [model, value] of Object.entries(overrides)) {
      const trimmed = model.trim();
      if (!isSafeOverrideKey(trimmed)) continue;
      Object.defineProperty(safe, trimmed, {
        value,
        enumerable: true,
        writable: true,
        configurable: true,
      });
    }
    window.localStorage.setItem(PRICE_OVERRIDES_STORAGE_KEY, JSON.stringify(safe));
    return true;
  } catch {
    return false;
  }
}

function splitSnapshotTokens(usage: ThreadTokenUsageSnapshot) {
  const totalTokens =
    typeof usage.totalProcessedTokens === "number" &&
    Number.isFinite(usage.totalProcessedTokens) &&
    usage.totalProcessedTokens > 0
      ? usage.totalProcessedTokens
      : Number.isFinite(usage.usedTokens) && usage.usedTokens > 0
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

function safeAddFinite(sum: number, delta: number): number {
  if (!Number.isFinite(delta) || delta <= 0) return sum;
  const next = sum + delta;
  return Number.isFinite(next) ? next : sum;
}

export function estimateCostFromOverride(
  usage: ThreadTokenUsageSnapshot,
  override: UsageModelPriceOverride,
): number | null {
  if (
    !isFiniteNonNegative(override.inputCostPerMillionTokens) ||
    !isFiniteNonNegative(override.outputCostPerMillionTokens)
  ) {
    return null;
  }
  const split = splitSnapshotTokens(usage);
  if (!Number.isFinite(split.totalTokens) || split.totalTokens <= 0) return null;
  if (!split.hasSplit) {
    // Only total tokens reported: apply input rate as conservative baseline estimate.
    // Divide by 1_000_000 before multiplying so large scientific-notation rates don't prematurely overflow.
    const cost = (split.totalTokens / 1_000_000) * override.inputCostPerMillionTokens;
    return Number.isFinite(cost) && cost >= 0 ? cost : null;
  }
  const cacheReadRate = isFiniteNonNegative(override.cacheReadCostPerMillionTokens)
    ? override.cacheReadCostPerMillionTokens
    : override.inputCostPerMillionTokens;
  const inputPart = (split.uncachedInputTokens / 1_000_000) * override.inputCostPerMillionTokens;
  const cachePart = (split.cachedInputTokens / 1_000_000) * cacheReadRate;
  const outputPart = (split.outputTokens / 1_000_000) * override.outputCostPerMillionTokens;
  if (!Number.isFinite(inputPart) || !Number.isFinite(cachePart) || !Number.isFinite(outputPart)) {
    return null;
  }
  const total = inputPart + cachePart + outputPart;
  return Number.isFinite(total) && total >= 0 ? total : null;
}

// ---------------------------------------------------------------------------
// Active Thread Token Aggregation (hostState.cards[*].contextUsage)
// ---------------------------------------------------------------------------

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
  readonly cacheHitRate: number | null;
  readonly costUsd: number | null;
  readonly costEstimated: boolean;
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
  readonly hasEstimatedCost: boolean;
  readonly threadCount: number;
  readonly totalCardCount: number;
  readonly providerSegments: ReadonlyArray<ShareSegment>;
  readonly tokenTypeSegments: ReadonlyArray<ShareSegment>;
  readonly models: ReadonlyArray<ModelUsageRow>;
  readonly topThreads: ReadonlyArray<TopThreadUsageRow>;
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
  let hasAnyCost = false;
  let hasEstimatedCost = false;
  let threadCount = 0;

  const allCards = Object.values(cards);
  const byDriver = new Map<string, { driver: string; label: string; color: string; tokens: number }>();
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
      costSum: number;
      costOverflowed: boolean;
      hasCost: boolean;
      costEstimated: boolean;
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
    if (providerKind && hiddenProviders.has(providerKind)) continue;

    const providerLabel = providerLabelForDriver(driver);
    const model = card.engine.modelSelection.model?.trim() || "Unknown model";

    const override =
      isSafeOverrideKey(model) && Object.hasOwn(priceOverrides, model)
        ? priceOverrides[model]
        : undefined;
    let costUsd: number | null = null;
    let costEstimated = false;
    if (override) {
      const est = estimateCostFromOverride(usage, override);
      if (est !== null) {
        costUsd = est;
        costEstimated = true;
      }
    } else if (
      usage.cost &&
      usage.cost.currency.toUpperCase() === "USD" &&
      Number.isFinite(usage.cost.amount) &&
      usage.cost.amount >= 0
    ) {
      costUsd = usage.cost.amount;
    }

    threadCount += 1;
    totalTokens = safeAddFinite(totalTokens, split.totalTokens);
    totalUncachedInputTokens = safeAddFinite(totalUncachedInputTokens, split.uncachedInputTokens);
    totalCachedInputTokens = safeAddFinite(totalCachedInputTokens, split.cachedInputTokens);
    totalOutputTokens = safeAddFinite(totalOutputTokens, split.outputTokens);
    totalReasoningTokens = safeAddFinite(totalReasoningTokens, split.reasoningTokens);
    if (costUsd !== null && Number.isFinite(costUsd)) {
      const nextTotalCost = totalCostSum + costUsd;
      if (Number.isFinite(nextTotalCost)) {
        totalCostSum = nextTotalCost;
      } else {
        totalCostOverflowed = true;
      }
      hasAnyCost = true;
      if (costEstimated) hasEstimatedCost = true;
    }

    const driverKey = providerKind ?? driver;
    const prevDriver = byDriver.get(driverKey);
    if (prevDriver) {
      prevDriver.tokens = safeAddFinite(prevDriver.tokens, split.totalTokens);
    } else {
      byDriver.set(driverKey, {
        driver,
        label: providerLabel,
        color: providerColorForDriver(driver),
        tokens: split.totalTokens,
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
      if (costUsd !== null && Number.isFinite(costUsd)) {
        const nextModelCost = prevModel.costSum + costUsd;
        if (Number.isFinite(nextModelCost)) {
          prevModel.costSum = nextModelCost;
        } else {
          prevModel.costOverflowed = true;
        }
        prevModel.hasCost = true;
        if (costEstimated) prevModel.costEstimated = true;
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
        costSum: costUsd ?? 0,
        costOverflowed: false,
        hasCost: costUsd !== null,
        costEstimated,
      });
    }

    const usedTokens = Number.isFinite(usage.usedTokens) && usage.usedTokens > 0 ? usage.usedTokens : 0;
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
      costEstimated,
      updatedAt: card.updatedAt,
      archived: card.archivedAt !== null,
    });
  }

  const providerSegments: ShareSegment[] = [...byDriver.values()]
    .filter((item) => Number.isFinite(item.tokens) && item.tokens > 0)
    .sort((a, b) => b.tokens - a.tokens || providerOrderRank(a.driver) - providerOrderRank(b.driver))
    .map((item) => ({
      label: item.label,
      value: item.tokens,
      color: item.color,
    }));

  const splitTokenSegments = tokenTypeSegments({
    uncachedInputTokens: totalUncachedInputTokens,
    cachedInputTokens: totalCachedInputTokens,
    cacheCreationTokens: 0,
    outputTokens: totalOutputTokens,
  });

  const models: ModelUsageRow[] = [...byModel.entries()]
    .map(([key, row]) => {
      const inputTotal = row.uncachedInputTokens + row.cachedInputTokens;
      const cacheRate =
        Number.isFinite(inputTotal) && inputTotal > 0 ? row.cachedInputTokens / inputTotal : null;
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
        cacheHitRate: cacheRate !== null && Number.isFinite(cacheRate) ? cacheRate : null,
        costUsd:
          row.hasCost && !row.costOverflowed && Number.isFinite(row.costSum) ? row.costSum : null,
        costEstimated: row.costEstimated,
      };
    })
    .sort((a, b) => b.totalTokens - a.totalTokens || a.model.localeCompare(b.model));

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

  return {
    totalTokens,
    totalUncachedInputTokens,
    totalCachedInputTokens,
    totalOutputTokens,
    totalReasoningTokens,
    cacheHitRate:
      totalCacheHitRate !== null && Number.isFinite(totalCacheHitRate) ? totalCacheHitRate : null,
    totalCostUsd:
      hasAnyCost && !totalCostOverflowed && Number.isFinite(totalCostSum) ? totalCostSum : null,
    hasEstimatedCost,
    threadCount,
    totalCardCount: allCards.length,
    providerSegments,
    tokenTypeSegments: splitTokenSegments,
    models,
    topThreads,
  };
}

export function availableUsageProviders(
  entries: ReadonlyArray<ServerProviderEntry> | null,
  cards: Readonly<Record<string, ThreadCard>>,
): UsageProviderKind[] {
  const present = new Set<UsageProviderKind>();
  for (const entry of entries ?? []) {
    const hasUsage = entry.usage !== undefined && entry.usage.providerInstanceId === entry.instanceId;
    if (!entry.enabled && !hasUsage) continue;
    const kind = driverToUsageProviderKind(entry.driver);
    if (kind) present.add(kind);
  }
  const driverByInstanceId = new Map<string, string>();
  for (const entry of entries ?? []) {
    driverByInstanceId.set(entry.instanceId, entry.driver);
  }
  for (const card of Object.values(cards)) {
    if (!card.contextUsage) continue;
    const instanceId = card.engine.providerInstanceId || card.engine.modelSelection.instanceId;
    const driver = driverByInstanceId.get(instanceId) ?? inferDriverFromInstanceId(instanceId);
    const kind = driverToUsageProviderKind(driver);
    if (kind) present.add(kind);
  }
  return PROVIDER_ORDER.filter((kind) => present.has(kind));
}
