// Pure view-model for the status-bar usage popover (Spec L4-P2-04) and progressive quota streaming
// (Spec L1-P2-03): preserves EVERY limit window of EVERY saved enabled account across all providers.
import { shownQuotaWindows } from "@goat2/client/antigravity-quota";
import type { ProviderUsageWindow, ServerProviderEntry } from "@goat2/contracts-rs";
import { isProbeChecking, titleParts } from "../providers/view.ts";

export const AUTO_SWITCH_ACCOUNT_OFF_MARKER = "autoSwitchAccountOff";

export type UsageWindowTone = "neutral" | "warning" | "danger";

export interface StatusBarUsageWindow {
  readonly id: string;
  readonly label: string;
  readonly remainingPercent: number;
  readonly tone: UsageWindowTone;
  readonly resetsAt: string | null;
  readonly exhausted: boolean;
}

export interface StatusBarUsageAccount {
  readonly instanceId: string;
  readonly driver: string;
  readonly accountName: string;
  readonly isDefault: boolean;
  readonly probing: boolean;
  readonly stale: boolean;
  readonly unavailable: boolean;
  readonly cooldownUntil: string | null;
  readonly cooldownReason: string | null;
  readonly windows: ReadonlyArray<StatusBarUsageWindow>;
}

export interface StatusBarUsageProviderGroup {
  readonly driver: string;
  readonly providerLabel: string;
  readonly autoSwitchOptedOut: boolean;
  readonly accounts: ReadonlyArray<StatusBarUsageAccount>;
}

export interface StatusBarUsageModel {
  readonly groups: ReadonlyArray<StatusBarUsageProviderGroup>;
  readonly totalAccounts: number;
  readonly totalWindows: number;
  readonly probingCount: number;
  readonly probingAccounts: ReadonlyArray<{
    readonly instanceId: string;
    readonly driver: string;
    readonly label: string;
  }>;
  readonly tightestPercent: number | null;
  readonly tightestTone: UsageWindowTone;
}

function clampPercent(value: number): number {
  if (!Number.isFinite(value)) return 0;
  return Math.max(0, Math.min(100, Math.round(value)));
}

export function usageWindowTone(remainingPercent: number, exhausted: boolean): UsageWindowTone {
  if (exhausted || remainingPercent <= 10) return "danger";
  if (remainingPercent <= 20) return "warning";
  return "neutral";
}

function toWindowItem(window: ProviderUsageWindow, now: number): StatusBarUsageWindow {
  const resetMs = window.resetsAt ? Date.parse(window.resetsAt) : NaN;
  const resetPassed = Number.isFinite(resetMs) && resetMs <= now;
  const used = Number.isFinite(window.usedPercent) ? Math.max(0, Math.min(100, window.usedPercent)) : 0;
  const exhausted = !resetPassed && (window.exhausted === true || used >= 100);
  const remainingPercent = resetPassed ? 100 : exhausted ? 0 : clampPercent(100 - used);
  return {
    id: window.id,
    label: window.label,
    remainingPercent,
    tone: usageWindowTone(remainingPercent, exhausted),
    resetsAt: window.resetsAt ?? null,
    exhausted,
  };
}

/** Whether any enabled or anchor instance of `driver` explicitly opted out of `autoSwitchAccount`. */
export function isProviderAutoSwitchOptedOut(
  entries: ReadonlyArray<ServerProviderEntry>,
  driver: string,
): boolean {
  return entries.some(
    (entry) =>
      entry.driver === driver &&
      (entry.enabled || entry.instanceId === driver) &&
      Array.isArray(entry.config) &&
      entry.config.includes(AUTO_SWITCH_ACCOUNT_OFF_MARKER),
  );
}

/**
 * Builds the complete status-bar usage model showing EVERY limit window of EVERY saved enabled
 * account, alongside progressive probing markers for slow providers still checking.
 */
export function buildStatusBarUsageModel(
  entries: ReadonlyArray<ServerProviderEntry> | null,
  now: number,
  driverDefaultAccounts?: Readonly<Record<string, string>> | null,
): StatusBarUsageModel {
  if (entries === null || entries.length === 0) {
    return {
      groups: [],
      totalAccounts: 0,
      totalWindows: 0,
      probingCount: 0,
      probingAccounts: [],
      tightestPercent: null,
      tightestTone: "neutral",
    };
  }

  const byGroup = new Map<string, ServerProviderEntry[]>();
  const groupOrder: string[] = [];
  for (const entry of entries) {
    if (!entry.enabled) continue;
    if (!entry.probe.installed && !isProbeChecking(entry.probe)) continue;
    const groupKey = entry.driver === "acpRegistry" ? entry.instanceId : entry.driver;
    const list = byGroup.get(groupKey);
    if (list) {
      list.push(entry);
    } else {
      byGroup.set(groupKey, [entry]);
      groupOrder.push(groupKey);
    }
  }

  const groups: StatusBarUsageProviderGroup[] = [];
  const probingAccounts: Array<{ readonly instanceId: string; readonly driver: string; readonly label: string }> = [];
  let totalAccounts = 0;
  let totalWindows = 0;
  let tightestPercent: number | null = null;
  let tightestTone: UsageWindowTone = "neutral";

  for (const groupKey of groupOrder) {
    const providerEntries = byGroup.get(groupKey) ?? [];
    const firstEntry = providerEntries[0];
    if (!firstEntry) continue;
    const driver = firstEntry.driver;
    const firstParts = titleParts(firstEntry);
    const providerLabel = firstParts.name;
    const accounts: StatusBarUsageAccount[] = [];

    for (let index = 0; index < providerEntries.length; index += 1) {
      const entry = providerEntries[index];
      if (!entry) continue;
      const parts = titleParts(entry);
      const probing = isProbeChecking(entry.probe);
      const accountName =
        parts.account ??
        entry.displayName ??
        entry.accountName ??
        entry.usage?.accountLabel ??
        entry.instanceId;

      if (probing) {
        probingAccounts.push({
          instanceId: entry.instanceId,
          driver: entry.driver,
          label: providerEntries.length > 1 ? `${providerLabel} · ${accountName}` : providerLabel,
        });
      }

      const rawWindows = Array.isArray(entry.usage?.windows) ? entry.usage.windows : [];
      const windows = shownQuotaWindows(entry.driver, rawWindows).map((w) => toWindowItem(w, now));
      const stale = entry.usage?.status === "stale";
      const unavailable = entry.usage?.status === "unavailable";
      const cooldownUntil = entry.accountHealth?.cooldownUntil ?? null;
      const cooldownReason = entry.accountHealth?.closedReason ?? null;

      if (!stale && !unavailable) {
        for (const w of windows) {
          if (tightestPercent === null || w.remainingPercent < tightestPercent) {
            tightestPercent = w.remainingPercent;
            tightestTone = w.tone;
          }
        }
      }

      const configuredDefault = driverDefaultAccounts?.[driver];
      const isDefault = configuredDefault ? configuredDefault === entry.instanceId : index === 0;

      // Include every saved enabled account that has windows, is probing, or has cooldown/health
      // info, or when a provider has multiple saved accounts.
      if (windows.length > 0 || probing || providerEntries.length > 1 || cooldownUntil !== null) {
        accounts.push({
          instanceId: entry.instanceId,
          driver: entry.driver,
          accountName,
          isDefault,
          probing,
          stale,
          unavailable,
          cooldownUntil,
          cooldownReason,
          windows,
        });
        totalAccounts += 1;
        totalWindows += windows.length;
      }
    }

    if (accounts.length > 0) {
      groups.push({
        driver,
        providerLabel,
        autoSwitchOptedOut: isProviderAutoSwitchOptedOut(entries, driver),
        accounts,
      });
    }
  }

  return {
    groups,
    totalAccounts,
    totalWindows,
    probingCount: probingAccounts.length,
    probingAccounts,
    tightestPercent,
    tightestTone,
  };
}
