import type { HostPressureLevel } from "@goat2/contracts";

const RANK: Readonly<Record<HostPressureLevel, number>> = { ok: 0, elevated: 1, critical: 2 };

/** Persist the level across reloads and record drops so only a fresh rise triggers another warning. */
export function diskPressureNotice(
  announced: HostPressureLevel | null,
  level: HostPressureLevel,
): { readonly notify: boolean; readonly announce: HostPressureLevel } {
  return { notify: RANK[level] > RANK[announced ?? "ok"], announce: level };
}

/** A rise stays pending until a visible page or desktop notification actually shows the warning. */
export const announcedAfter = (
  notice: { readonly notify: boolean; readonly announce: HostPressureLevel },
  delivered: boolean,
): HostPressureLevel | null => (notice.notify && !delivered ? null : notice.announce);

export const diskPressureStorageKey = (environmentId: string) =>
  "goat:disk-pressure-announced:" + environmentId;

export const parseAnnouncedLevel = (value: string | null): HostPressureLevel | null =>
  value === "ok" || value === "elevated" || value === "critical" ? value : null;
