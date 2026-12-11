import { normalizeProviderAccentColor } from "@goat2/client-runtime/state/provider-instance-display";
import {
  collectLimitAccounts,
  collectLimitPools,
  remainingPercent,
  type LimitAccount,
  type LimitPoolWindow,
  type LimitPresentations,
} from "@goat2/shared/usageLimits";

import type { WidgetTheme } from "./widgetTheme";

interface WidgetLimitAccount {
  name: string;
  color?: string;
  remaining?: number;
}

export interface SubscriptionUsageSnapshot {
  theme?: WidgetTheme;
  url?: string;
  checkedAt: number;
  providers: Array<{
    name: string;
    detail: string;
    windows: Array<{
      kind?: string;
      label: string;
      remaining: number;
      reset: string;
      accounts?: WidgetLimitAccount[];
    }>;
    expiresAt: number;
    totalWindows: number;
  }>;
}

// Snapshots expire after 15 minutes; suspended refresh requires a separate authenticated transport.
const SNAPSHOT_MAX_AGE = 15 * 60_000;
export const WIDGET_REFRESH_INTERVAL = 5 * 60_000;

export function createWidgetRefresher<Id>(refresh: (id: Id) => Promise<unknown>) {
  const attempted = new Map<Id, number>();
  const pending = new Set<Id>();
  return async (connected: readonly Id[], now: number) => {
    await Promise.allSettled(
      connected.map(async (id) => {
        if (pending.has(id) || now - (attempted.get(id) ?? -Infinity) < WIDGET_REFRESH_INTERVAL)
          return;
        attempted.set(id, now);
        pending.add(id);
        try {
          await refresh(id);
        } finally {
          pending.delete(id);
        }
      }),
    );
  };
}

/** When the quota was observed; a pool snapshot's assembly time does not make it fresh. */
const observedAt = (account: LimitAccount) =>
  Date.parse(account.observedAt ?? account.limits.checkedAt);

// A reset at or before its account's observation already happened, so it cannot expire the snapshot.
const isUpcoming = (reset: LimitPoolWindow["resets"][number]) =>
  reset.at > observedAt(reset.member.account);

function widgetAccounts(window: LimitPoolWindow): WidgetLimitAccount[] {
  const names = new Set<string>();
  const rows: WidgetLimitAccount[] = [];
  const byKey = window.columns
    .map((column, displayIndex) => ({ ...column, displayIndex }))
    .sort((left, right) => right.account.key.localeCompare(left.account.key));
  for (const { account, window: reading, displayIndex } of byKey) {
    const [local, domain] = (account.email ?? account.displayName ?? "").split("@");
    const base =
      account.displayName && !account.displayName.includes("@")
        ? account.displayName
        : domain
          ? `${local?.[0] ?? ""}${domain[0]}`.toUpperCase()
          : "Account";
    let name = base;
    for (let suffix = 2; names.has(name); suffix++) name = `${base}${suffix}`;
    names.add(name);
    const color = normalizeProviderAccentColor(account.accentColor);
    rows[displayIndex] = {
      name,
      ...(color ? { color } : {}),
      ...(reading ? { remaining: remainingPercent(reading) } : {}),
    };
  }
  return rows;
}

function subscriptionUsageProps(
  accounts: readonly LimitAccount[],
  now: number,
  configuredDrivers: ReadonlySet<string>,
  maxWindowsPerProvider: number,
  includeAccountBreakdown: boolean,
): SubscriptionUsageSnapshot {
  const pools = collectLimitPools(accounts, now);
  // Excluded accounts (paused, reauth, a routed login) never set freshness or expiry.
  const checked = accounts
    .filter(
      (account) =>
        (account.driver === "codex" || account.driver === "claudeAgent") &&
        account.aggregated !== false,
    )
    .map(observedAt);
  return {
    checkedAt: checked.length > 0 && checked.every(Number.isFinite) ? Math.min(...checked) : 0,
    providers: (["codex", "claudeAgent"] as const)
      .filter(
        (driver) =>
          configuredDrivers.has(driver) || accounts.some((account) => account.driver === driver),
      )
      .map((driver) => {
        const pool = pools.find((candidate) => candidate.driver === driver);
        const name = driver === "codex" ? "Codex" : "Claude";
        if (!pool)
          return {
            name,
            detail: "No limits available",
            windows: [],
            expiresAt: 0,
            totalWindows: 0,
          };
        const checkedAt = Math.min(
          ...pool.accounts.filter((account) => account.aggregated !== false).map(observedAt),
        );
        const expiresAt = Math.min(
          checkedAt + SNAPSHOT_MAX_AGE,
          ...pool.windows.flatMap((window) =>
            window.resets.filter(isUpcoming).map((reset) => reset.at),
          ),
        );
        const fresh = Number.isFinite(expiresAt) && expiresAt > now;
        const sortedWindows = [...pool.windows].sort(
          (a, b) => a.remainingPercent - b.remainingPercent,
        );
        const selectedWindows = [
          ...new Set([
            sortedWindows.find((window) => window.kind === "session"),
            sortedWindows.find((window) => window.kind === "weekly"),
            ...sortedWindows,
          ]),
        ]
          .filter((window) => window !== undefined)
          .slice(0, maxWindowsPerProvider)
          .sort((a, b) => a.remainingPercent - b.remainingPercent);
        return {
          name,
          detail: !fresh
            ? "Open GOAT to refresh"
            : pool.accounts.length > 1
              ? `${pool.accounts.length} accounts · pooled`
              : "Subscription remaining",
          expiresAt: fresh ? expiresAt : 0,
          totalWindows: fresh ? pool.windows.length : 0,
          windows: fresh
            ? selectedWindows.map((window) => ({
                kind: window.kind,
                label: window.label,
                remaining: Math.round(window.remainingPercent),
                reset: window.resets[0]
                  ? `${isUpcoming(window.resets[0]) ? "Next reset" : "Reset"} ${new Date(
                      window.resets[0].at,
                    ).toLocaleString(undefined, {
                      month: "short",
                      day: "numeric",
                      hour: "numeric",
                      minute: "2-digit",
                    })}`
                  : "Reset time unavailable",
                ...(includeAccountBreakdown &&
                window.columns.length > 1 &&
                window.columns.length <= 5
                  ? { accounts: widgetAccounts(window) }
                  : {}),
              }))
            : [],
        };
      }),
  };
}

export function buildSubscriptionUsageSnapshot(
  presentations: LimitPresentations,
  url: string,
  maxWindowsPerProvider = 6,
  includeAccountBreakdown = false,
): SubscriptionUsageSnapshot {
  const configuredDrivers = new Set<string>();
  for (const presentation of presentations.values()) {
    const providers = presentation.serverConfig?.providers;
    if (!providers || providers.length === 0) continue;
    for (const provider of providers) {
      // Servers report default-enabled drivers even when their CLI is missing.
      if (
        provider.enabled &&
        provider.installed &&
        provider.usageLimits?.unavailable?.reason !== "unsupported"
      ) {
        configuredDrivers.add(provider.driver);
      }
    }
  }
  return {
    ...subscriptionUsageProps(
      collectLimitAccounts(presentations),
      0,
      configuredDrivers,
      maxWindowsPerProvider,
      includeAccountBreakdown,
    ),
    url,
  };
}

export function subscriptionUsageSnapshotsEqual(
  left: SubscriptionUsageSnapshot,
  right: SubscriptionUsageSnapshot,
): boolean {
  if (left === right) return true;
  if (
    left.checkedAt !== right.checkedAt ||
    left.url !== right.url ||
    left.providers.length !== right.providers.length
  ) {
    return false;
  }
  for (let i = 0; i < left.providers.length; i += 1) {
    const lp = left.providers[i];
    const rp = right.providers[i];
    if (
      lp === undefined ||
      rp === undefined ||
      lp.name !== rp.name ||
      lp.detail !== rp.detail ||
      lp.expiresAt !== rp.expiresAt ||
      lp.totalWindows !== rp.totalWindows ||
      lp.windows.length !== rp.windows.length
    ) {
      return false;
    }
    for (let j = 0; j < lp.windows.length; j += 1) {
      const lw = lp.windows[j];
      const rw = rp.windows[j];
      if (
        lw === undefined ||
        rw === undefined ||
        lw.kind !== rw.kind ||
        lw.label !== rw.label ||
        lw.remaining !== rw.remaining ||
        lw.reset !== rw.reset
      ) {
        return false;
      }
      const la = lw.accounts;
      const ra = rw.accounts;
      if ((la?.length ?? 0) !== (ra?.length ?? 0)) return false;
      if (la && ra) {
        for (let k = 0; k < la.length; k += 1) {
          if (
            la[k]?.name !== ra[k]?.name ||
            la[k]?.color !== ra[k]?.color ||
            la[k]?.remaining !== ra[k]?.remaining
          ) {
            return false;
          }
        }
      }
    }
  }
  return true;
}

export function subscriptionUsageTimeline(snapshot: SubscriptionUsageSnapshot, now: number) {
  const deadlines = [...new Set(snapshot.providers.map((p) => p.expiresAt))]
    .filter((deadline) => deadline > now)
    .sort((a, b) => a - b);
  return [now, ...deadlines].map((date) => ({
    date: new Date(date),
    props: {
      ...snapshot,
      providers: snapshot.providers.map((provider) =>
        provider.windows.length > 0 && provider.expiresAt <= date
          ? { ...provider, detail: "Open GOAT to refresh", windows: [], totalWindows: 0 }
          : provider,
      ),
    },
  }));
}
