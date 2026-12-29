import type { ProviderUsageWindow, ServerProviderEntry } from "@goat2/contracts-rs";
import { type ServerProviderUsageLimits, type ServerProviderUsageWindow } from "@goat2/contracts";
import { shownQuotaWindows } from "@goat2/shared/usageLimits";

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

/** The readable windows of a reading, each id once. */
export function mapUsageWindowsToV1(
  reported: ReadonlyArray<ProviderUsageWindow> | undefined,
): ServerProviderUsageWindow[] {
  const windows: ServerProviderUsageWindow[] = [];
  const seenIds = new Set<string>();
  if (!Array.isArray(reported)) return windows;
  for (const raw of reported) {
    const mapped = mapProviderUsageWindowToV1(raw);
    if (mapped !== null && !seenIds.has(mapped.id)) {
      seenIds.add(mapped.id);
      windows.push(mapped);
    }
  }
  return windows;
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

  const windows = [...shownQuotaWindows(entry.driver, mapUsageWindowsToV1(usage.windows))];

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
