// Pure thread-details quota resolver: isolates each thread's right-panel Usage limits capsule & popover
// to that thread's exact (machine, providerInstanceId) account — never falling back to a primary/default
// instance or to the local host when viewing a remote Pen 2 peer thread.
import { ProviderInstanceId, type ServerProviderUsageWindow, type UsageLimitSourceSnapshots } from "@goat2/contracts";
import type { ServerProviderEntry, ThreadCard } from "@goat2/contracts-rs";
import type { FleetUsageFeed } from "@goat2/client";
import { shownQuotaWindows, summaryQuotaWindows } from "@goat2/client/antigravity-quota";
import { mapUsageWindowsToV1, providerUsageToV1Limits } from "@goat2/usage-model";
import { resolveThreadDetailsLimits } from "../components/chat/ThreadDetailsUsage.logic";
import { pickTightestQuotaWindow, shortQuotaWindowLabel, type QuotaWindowMetric } from "../components/chat/ThreadDetailsTelemetry";
import type { PortProviderState } from "../providers/hostProviderPort.ts";
import { tryToServerProvider } from "../providerPort";
import { remainingPercent } from "./remainingPercent.ts";

const EMPTY_USAGE_SOURCES: UsageLimitSourceSnapshots = [];

export interface ResolvedThreadDetailsQuota {
  readonly windows: readonly QuotaWindowMetric[];
  /** The window the one-line capsule names: the tightest one, for Antigravity the tightest Gemini week. */
  readonly summary: QuotaWindowMetric | null;
  readonly accountLabel: string | null;
}

const EMPTY_QUOTA: ResolvedThreadDetailsQuota = { windows: [], summary: null, accountLabel: null };

function nonBlank(value: string | null | undefined): string | null {
  const trimmed = typeof value === "string" ? value.trim() : "";
  return trimmed.length > 0 ? trimmed : null;
}

function threadInstanceIdOf(card: ThreadCard): string | null {
  return nonBlank(card.engine.providerInstanceId) ?? nonBlank(card.engine.modelSelection.instanceId);
}

function mapV1WindowsToMetrics(windows: readonly ServerProviderUsageWindow[]): readonly QuotaWindowMetric[] {
  return windows.map((window) => ({
    id: window.id,
    label: window.label,
    shortLabel: shortQuotaWindowLabel(window.label),
    remaining: remainingPercent(window),
    resetsAt: window.resetsAt ?? null,
  }));
}

function summaryOf(
  driver: string,
  windows: ReadonlyArray<{ readonly id: string; readonly kind: string; readonly label: string }>,
  metrics: readonly QuotaWindowMetric[],
): QuotaWindowMetric | null {
  const ids = new Set(summaryQuotaWindows(driver, windows).map((window) => window.id));
  return pickTightestQuotaWindow(metrics.filter((metric) => ids.has(metric.id)));
}

export function resolveThreadDetailsQuota(input: {
  readonly card: ThreadCard;
  readonly entries: ReadonlyArray<ServerProviderEntry> | null;
  readonly feed: PortProviderState | null;
  readonly fleetUsage: FleetUsageFeed;
  readonly now: number;
}): ResolvedThreadDetailsQuota {
  const { card, entries, feed, fleetUsage, now } = input;
  const instanceId = threadInstanceIdOf(card);
  if (instanceId === null) return EMPTY_QUOTA;

  const remoteMachine = card.machine;
  if (remoteMachine != null) {
    // Remote Pen 2 peer thread: NEVER read local host providers; read strictly from the remote
    // machine's own subscribe_fleet_usage row and exact providerInstanceId.
    if (fleetUsage.supported === false || fleetUsage.refusal !== null) return EMPTY_QUOTA;
    const machineRow = fleetUsage.machines.find((row) => row.machine.nodeId === remoteMachine.nodeId);
    if (!machineRow || machineRow.state !== "online") return EMPTY_QUOTA;
    const reading = machineRow.providers.find((provider) => provider.instanceId === instanceId);
    if (!reading) return EMPTY_QUOTA;
    if (reading.usage.providerInstanceId !== reading.instanceId) return EMPTY_QUOTA;
    if (reading.usage.status !== undefined) return EMPTY_QUOTA;

    const v1Windows = shownQuotaWindows(reading.driver, mapUsageWindowsToV1(reading.usage.windows));
    if (v1Windows.length === 0) return EMPTY_QUOTA;

    const machineName = nonBlank(remoteMachine.name) ?? remoteMachine.nodeId;
    const sameDriverCount = machineRow.providers.filter((provider) => provider.driver === reading.driver).length;
    // Privacy-safe account label: displayName -> host-masked usage.accountLabel -> non-default instanceId.
    const accountPart =
      nonBlank(reading.displayName) ??
      nonBlank(reading.usage.accountLabel) ??
      (sameDriverCount > 1 || reading.instanceId !== reading.driver ? reading.instanceId : null);
    const accountLabel = accountPart ? `${machineName} · ${accountPart}` : machineName;
    const windows = mapV1WindowsToMetrics(v1Windows);
    return { windows, summary: summaryOf(reading.driver, v1Windows, windows), accountLabel };
  }

  // Local thread: require a live local provider feed and an exact instanceId match.
  if (feed?.status !== "live" || entries === null) return EMPTY_QUOTA;
  const entry = entries.find((item) => item.instanceId === instanceId);
  if (!entry) return EMPTY_QUOTA;
  if (entry.usage === undefined || entry.usage.providerInstanceId !== entry.instanceId) return EMPTY_QUOTA;
  if (entry.usage.status !== undefined) return EMPTY_QUOTA;

  const provider = tryToServerProvider(entry);
  if (provider === null) return EMPTY_QUOTA;
  const usageLimits = providerUsageToV1Limits(entry);
  if (usageLimits === null) return EMPTY_QUOTA;

  // Pass ONLY this exact instance's entry so cross-account merging or fallback is structurally impossible.
  const resolved = resolveThreadDetailsLimits(
    ProviderInstanceId.make(entry.instanceId),
    card.engine.modelSelection.model,
    [{ ...provider, usageLimits }],
    EMPTY_USAGE_SOURCES,
    now,
  );
  if (!resolved) return EMPTY_QUOTA;

  const windows: readonly QuotaWindowMetric[] =
    resolved.kind === "pool"
      ? resolved.windows.map((window) => ({
          id: window.id,
          label: window.label,
          shortLabel: shortQuotaWindowLabel(window.label),
          remaining: window.remainingPercent,
          resetsAt: window.resets[0]?.member.window.resetsAt ?? null,
        }))
      : mapV1WindowsToMetrics(resolved.limits.windows);
  if (windows.length === 0) return EMPTY_QUOTA;

  const sameDriverCount = entries.filter((item) => item.driver === entry.driver).length;
  const showAccount = sameDriverCount > 1 || entry.instanceId !== entry.driver;
  // Privacy-safe account label: the chosen name, host-masked account name, usage label, then instance id.
  const accountLabel = showAccount
    ? (nonBlank(entry.displayName) ?? nonBlank(entry.accountName) ?? nonBlank(entry.usage.accountLabel) ?? entry.instanceId)
    : null;
  const shown = resolved.kind === "pool" ? resolved.windows : resolved.limits.windows;
  return { windows, summary: summaryOf(entry.driver, shown, windows), accountLabel };
}
