import type { ServerProviderEntry } from "@goat2/contracts-rs";
import type { ServerProviderUsageWindow, UsageProviderKind } from "@goat/contracts";
import {
  formatResetsIn,
  paceOf,
  paceRemainingPercent,
  remainingPercent,
  type LimitPace,
} from "@goat/shared/usageLimits";
import {
  driverDisplayLabel,
  driverToUsageProviderKind,
  LIMIT_REPORTING_DRIVERS,
  providerOrderRank,
} from "./drivers.ts";
import { mapProviderUsageWindowToV1 } from "./v1Bridge.ts";

const LABEL_SEPARATOR = " \u00b7 ";

const WINDOW_KIND_ORDER: Readonly<Record<ServerProviderUsageWindow["kind"], number>> = {
  session: 0,
  weekly: 1,
  monthly: 2,
  other: 3,
};

const CURSOR_WINDOW_ORDER: readonly string[] = [
  "totalPercentUsed",
  "autoPercentUsed",
  "apiPercentUsed",
];

export interface SplitWindowLabelResult {
  readonly group: string | null;
  readonly label: string;
}

export type QuotaSectionStatus = "exhausted" | "stale" | "live";

export interface QuotaWindowItem {
  readonly id: string;
  readonly kind: ServerProviderUsageWindow["kind"];
  readonly rawLabel: string;
  readonly label: string;
  readonly group: string | null;
  readonly usedPercent: number;
  readonly remainingPercent: number;
  readonly paceRemainingPercent: number | null;
  readonly pace: LimitPace | null;
  readonly resetsAt: string | null;
  readonly resetsIn: string | null;
  readonly exhausted: boolean;
  readonly expired: boolean;
  readonly window: ServerProviderUsageWindow;
}

export interface QuotaWindowGroup {
  readonly heading: string | null;
  readonly windows: ReadonlyArray<QuotaWindowItem>;
}

export interface QuotaSection {
  readonly instanceId: string;
  readonly driver: string;
  readonly providerKind: UsageProviderKind | null;
  readonly driverLabel: string;
  readonly displayName: string | null;
  readonly title: string;
  readonly accountLabel: string | null;
  readonly accountEmail: string | null;
  readonly status: QuotaSectionStatus;
  readonly checkedAt: string | null;
  readonly windows: ReadonlyArray<QuotaWindowItem>;
  readonly groups: ReadonlyArray<QuotaWindowGroup>;
}

export type QuietProviderReason = "unavailable" | "sign_in" | "no_reading";

export interface QuietProvider {
  readonly instanceId: string;
  readonly driver: string;
  readonly providerKind: UsageProviderKind | null;
  readonly driverLabel: string;
  readonly displayName: string | null;
  readonly title: string;
  readonly accountLabel: string | null;
  readonly accountEmail: string | null;
  readonly reason: QuietProviderReason;
  readonly detail: string | null;
  readonly message: string | null;
  readonly installed: boolean;
}

export interface QuotaView {
  readonly sections: ReadonlyArray<QuotaSection>;
  readonly quiet: ReadonlyArray<QuietProvider>;
  readonly reportingCount: number;
  readonly eligibleCount: number;
}

export function splitWindowLabel(label: string): SplitWindowLabelResult {
  const trimmed = label.trim();
  const sepIndex = trimmed.indexOf(LABEL_SEPARATOR);
  if (sepIndex < 0) {
    return { group: null, label: trimmed };
  }
  const group = trimmed.slice(0, sepIndex).trim();
  const rest = trimmed.slice(sepIndex + LABEL_SEPARATOR.length).trim();
  if (group.length === 0 || rest.length === 0) {
    return { group: null, label: trimmed };
  }
  return { group, label: rest };
}

const SIGN_IN_FAILURE_RE =
  /\b(keychain|rejected|expired|revoked|denied|invalid|failed|unauthorized|forbidden|permission|locked|corrupt|error|timed out|timeout)\b/i;

export function conciseDetail(raw: string | undefined, maxLength = 96): string | null {
  if (typeof raw !== "string") return null;
  const normalized = raw.replace(/\s+/g, " ").trim();
  if (normalized.length === 0) return null;
  const chars = Array.from(normalized);
  if (chars.length <= maxLength) return normalized;
  if (maxLength <= 1) return "…";
  return `${chars.slice(0, maxLength - 1).join("").trimEnd()}…`;
}

export function signInDetail(probeMessage: string | undefined): string | null {
  if (typeof probeMessage !== "string") return null;
  const normalized = probeMessage.replace(/\s+/g, " ").trim();
  if (normalized.length === 0) return null;
  return SIGN_IN_FAILURE_RE.test(normalized) ? conciseDetail(normalized) : null;
}

function validIso(value: string | undefined): string | undefined {
  if (typeof value !== "string") return undefined;
  const trimmed = value.trim();
  if (trimmed.length === 0) return undefined;
  return Number.isFinite(Date.parse(trimmed)) ? trimmed : undefined;
}

function cursorWindowRank(id: string): number {
  const rank = CURSOR_WINDOW_ORDER.indexOf(id);
  return rank < 0 ? CURSOR_WINDOW_ORDER.length : rank;
}

function orderWindowsForDriver(
  driver: string,
  windows: ReadonlyArray<ServerProviderUsageWindow>,
): ServerProviderUsageWindow[] {
  if (driver === "antigravity") {
    return [...windows].sort(
      (left, right) =>
        Number(!left.id.startsWith("gemini-")) - Number(!right.id.startsWith("gemini-")) ||
        left.id
          .replace(/-(5h|weekly|quota)$/, "")
          .localeCompare(right.id.replace(/-(5h|weekly|quota)$/, "")) ||
        WINDOW_KIND_ORDER[left.kind] - WINDOW_KIND_ORDER[right.kind],
    );
  }
  if (driver === "cursor") {
    const hasAuto = windows.some((w) => w.id === "autoPercentUsed");
    const hasApi = windows.some((w) => w.id === "apiPercentUsed");
    const totalWindow = windows.find((w) => w.id === "totalPercentUsed");
    const autoWindow = windows.find((w) => w.id === "autoPercentUsed");
    const hasDuplicateTotal =
      windows.length === 2 &&
      totalWindow !== undefined &&
      autoWindow !== undefined &&
      totalWindow.kind === autoWindow.kind &&
      totalWindow.usedPercent === autoWindow.usedPercent &&
      totalWindow.resetsAt === autoWindow.resetsAt;
    const hideTotal = (hasAuto && hasApi) || hasDuplicateTotal;
    return windows
      .filter((w) => !hideTotal || w.id !== "totalPercentUsed")
      .sort((left, right) => cursorWindowRank(left.id) - cursorWindowRank(right.id));
  }
  return [...windows];
}

function buildSectionTitle(driverLabel: string, displayName: string | null): string {
  if (displayName !== null && displayName.toLowerCase() !== driverLabel.toLowerCase()) {
    return `${driverLabel}${LABEL_SEPARATOR}${displayName}`;
  }
  return driverLabel;
}

function isWindowExpired(window: ServerProviderUsageWindow, now: number): boolean {
  if (window.resetsAt === undefined) return false;
  const parsed = Date.parse(window.resetsAt);
  return Number.isFinite(parsed) && parsed <= now;
}

function isWindowExhaustedNow(window: ServerProviderUsageWindow, expired: boolean): boolean {
  if (expired) return false;
  if (window.exhausted !== undefined) return window.exhausted;
  return window.usedPercent >= 100;
}

/** One window as the Usage page shows it (label split into group and label, pace, reset). */
export function quotaWindowItem(w: ServerProviderUsageWindow, now: number): QuotaWindowItem {
  const split = splitWindowLabel(w.label);
  const expired = isWindowExpired(w, now);
  const exhausted = isWindowExhaustedNow(w, expired);
  return {
    id: w.id,
    kind: w.kind,
    rawLabel: w.label,
    label: split.label,
    group: split.group,
    usedPercent: w.usedPercent,
    remainingPercent: remainingPercent(w),
    paceRemainingPercent: paceRemainingPercent(w, now),
    pace: paceOf(w, now),
    resetsAt: w.resetsAt ?? null,
    resetsIn: formatResetsIn(w, now),
    exhausted,
    expired,
    window: w,
  };
}

/** A GOAT 2 wire window as a Usage page item; null when the window cannot be shown. */
export function quotaWindowItemFromWire(
  raw: Parameters<typeof mapProviderUsageWindowToV1>[0],
  now: number,
): QuotaWindowItem | null {
  const mapped = mapProviderUsageWindowToV1(raw);
  return mapped === null ? null : quotaWindowItem(mapped, now);
}

export function buildQuotaView(
  entries: ReadonlyArray<ServerProviderEntry>,
  now: number,
  hiddenProviders: ReadonlySet<UsageProviderKind> = new Set(),
): QuotaView {
  const sections: QuotaSection[] = [];
  const quiet: QuietProvider[] = [];

  for (const entry of entries) {
    if (!entry.enabled) continue;
    const providerKind = driverToUsageProviderKind(entry.driver);
    if (providerKind !== null && hiddenProviders.has(providerKind)) continue;

    const driverLabel = driverDisplayLabel(entry.driver);
    const displayName = entry.displayName?.trim() ? entry.displayName.trim() : null;
    const title = buildSectionTitle(driverLabel, displayName);
    const accountLabel = entry.probe.auth.label?.trim() ? entry.probe.auth.label.trim() : null;
    const accountEmail = entry.probe.auth.email?.trim() ? entry.probe.auth.email.trim() : null;

    const usage =
      entry.usage !== undefined && entry.usage.providerInstanceId === entry.instanceId
        ? entry.usage
        : undefined;
    const checkedAt = validIso(usage?.checkedAt) ?? null;

    const mappedWindows: ServerProviderUsageWindow[] = [];
    const seenIds = new Set<string>();
    if (usage !== undefined && Array.isArray(usage.windows)) {
      for (const raw of usage.windows) {
        const mapped = mapProviderUsageWindowToV1(raw);
        if (mapped !== null && !seenIds.has(mapped.id)) {
          seenIds.add(mapped.id);
          mappedWindows.push(mapped);
        }
      }
    }

    if (mappedWindows.length > 0) {
      const ordered = orderWindowsForDriver(entry.driver, mappedWindows);
      const items: QuotaWindowItem[] = ordered.map((w) => quotaWindowItem(w, now));

      const groupMap = new Map<string | null, QuotaWindowItem[]>();
      for (const item of items) {
        const existing = groupMap.get(item.group);
        if (existing !== undefined) {
          existing.push(item);
        } else {
          groupMap.set(item.group, [item]);
        }
      }
      const groups: QuotaWindowGroup[] = [...groupMap.entries()].map(
        ([heading, groupWindows]) => ({
          heading,
          windows: groupWindows,
        }),
      );

      const anyExhausted = items.some((item) => item.exhausted);
      const allExpired = items.every((item) => item.expired);
      const status: QuotaSectionStatus = anyExhausted
        ? "exhausted"
        : usage?.status === "stale" || allExpired
          ? "stale"
          : "live";

      sections.push({
        instanceId: entry.instanceId,
        driver: entry.driver,
        providerKind,
        driverLabel,
        displayName,
        title,
        accountLabel,
        accountEmail,
        status,
        checkedAt,
        windows: items,
        groups,
      });
      continue;
    }

    const isEligibleQuiet =
      LIMIT_REPORTING_DRIVERS.has(entry.driver) ||
      (entry.driver === "acpRegistry" && usage !== undefined);
    if (!isEligibleQuiet) continue;

    let reason: QuietProviderReason;
    let detail: string | null;
    let message: string | null;
    if (usage?.status === "unavailable") {
      reason = "unavailable";
      const raw = usage.statusDetail?.trim() || entry.probe.message?.trim() || "";
      detail = conciseDetail(raw);
      message = raw || "Usage limits unavailable from this provider.";
    } else if (entry.probe.auth.status === "unauthenticated") {
      reason = "sign_in";
      const probeMsg = entry.probe.message?.trim() || "";
      detail = signInDetail(probeMsg);
      message = probeMsg || "Sign in to view live rate limits.";
    } else {
      reason = "no_reading";
      if (!entry.probe.installed) {
        detail = "CLI not installed";
        message = entry.probe.message?.trim() || "Provider CLI is not installed.";
      } else if (entry.probe.auth.endpoint?.trim()) {
        const endpoint = entry.probe.auth.endpoint.trim();
        detail = conciseDetail(`custom endpoint ${endpoint}`);
        message = `Native quota skipped for custom endpoint (${endpoint}).`;
      } else if (entry.probe.auth.status === "unknown") {
        const probeMsg = entry.probe.message?.trim() || "";
        detail = probeMsg ? conciseDetail(probeMsg) : "sign-in not confirmed";
        message = probeMsg || "Sign in or check provider status to see limits.";
      } else {
        detail = null;
        message = "No rate-limit reading reported yet.";
      }
    }

    quiet.push({
      instanceId: entry.instanceId,
      driver: entry.driver,
      providerKind,
      driverLabel,
      displayName,
      title,
      accountLabel,
      accountEmail,
      reason,
      detail,
      message,
      installed: entry.probe.installed,
    });
  }

  sections.sort(
    (a, b) =>
      (a.status === "exhausted" ? 0 : 1) - (b.status === "exhausted" ? 0 : 1) ||
      providerOrderRank(a.driver) - providerOrderRank(b.driver) ||
      a.title.localeCompare(b.title) ||
      a.instanceId.localeCompare(b.instanceId),
  );

  quiet.sort(
    (a, b) =>
      providerOrderRank(a.driver) - providerOrderRank(b.driver) ||
      a.title.localeCompare(b.title) ||
      a.instanceId.localeCompare(b.instanceId),
  );

  return {
    sections,
    quiet,
    reportingCount: sections.length,
    eligibleCount: sections.length + quiet.length,
  };
}
