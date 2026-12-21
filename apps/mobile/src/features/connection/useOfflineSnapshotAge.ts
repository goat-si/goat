import type { EnvironmentId } from "@goat2/contracts";
import { useAtomValue } from "@effect/atom-react";
import { useEffect, useState } from "react";

import { useSafeGT, type SafeGTFn } from "../../i18n/safeGT";
import { useOptionalScreenActive as useScreenActive } from "../../lib/routeFocusContext";
import { environmentShell } from "../../state/shell";

export function localizedOfflineSnapshotAgeLabel(
  capturedAt: string | null,
  nowMs: number,
  gt: SafeGTFn,
): string | null {
  if (capturedAt === null) return null;
  const capturedMs = Date.parse(capturedAt);
  if (!Number.isFinite(capturedMs)) return null;
  const minutes = Math.max(0, Math.floor((nowMs - capturedMs) / 60_000));
  if (minutes < 1) return gt("last state just now");
  if (minutes < 60) return gt("last state {count} min ago", { count: minutes });
  const hours = Math.floor(minutes / 60);
  if (hours < 48) return gt("last state {count} h ago", { count: hours });
  return gt("last state {count} d ago", { count: Math.floor(hours / 24) });
}

/**
 * "last state N min ago" for an environment whose cached threads are shown (`hidden` false), when
 * they carry their capture time. Ticks once a minute only while it is shown.
 */
export function useOfflineSnapshotAge(
  environmentId: EnvironmentId,
  hidden: boolean,
): string | null {
  const gt = useSafeGT();
  const capturedAt = useAtomValue(environmentShell.offlineSnapshotAge(environmentId));
  const [nowMs, setNowMs] = useState(() => Date.now());
  const visible = !hidden && capturedAt !== null;
  const appActive = useScreenActive();
  useEffect(() => {
    if (!visible || !appActive) return;
    // Refresh right away when the label appears, then once a minute while it stays.
    const first = setTimeout(() => setNowMs(Date.now()), 0);
    const timer = setInterval(() => setNowMs(Date.now()), 60_000);
    return () => {
      clearTimeout(first);
      clearInterval(timer);
    };
  }, [visible, appActive]);
  return visible ? localizedOfflineSnapshotAgeLabel(capturedAt, nowMs, gt) : null;
}
