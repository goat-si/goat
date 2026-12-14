import type { ServerProviderUsageWindow } from "@goat2/contracts";
import { formatDuration, remainingPercent } from "@goat2/shared/usageLimits";
import { View } from "react-native";

import { AppText as Text } from "../../components/ui/AppText";
import { useSafeGT } from "../../i18n/safeGT";

// Probe email may be raw. Match the host's first-character mask even for an older host.
export function maskedAccount(email: string): string {
  const parts = /^([^@\s])[^@\s]*@([^@\s]+)$/u.exec(email);
  return parts ? `${parts[1]}•••@${parts[2]}` : "••••••@••••••";
}

export function UsageQuotaRow({
  label,
  window,
  now,
  color,
}: {
  readonly label: string;
  readonly window: ServerProviderUsageWindow;
  readonly now: number;
  readonly color: string;
}) {
  const gt = useSafeGT();
  const remaining = remainingPercent(window);
  const delay = window.resetsAt ? Date.parse(window.resetsAt) - now : NaN;
  const reset = Number.isFinite(delay)
    ? `↻ ${delay <= 0 ? "0m" : delay < 60_000 ? "<1m" : formatDuration(delay)}`
    : null;
  return (
    <View className="gap-1.5">
      <View className="flex-row flex-wrap items-baseline justify-between gap-x-2 gap-y-1">
        <Text numberOfLines={1} className="max-w-full text-xs text-foreground-muted">
          {label}
        </Text>
        <View className="ml-auto flex-row items-baseline gap-2">
          <Text numberOfLines={1} className="text-xs font-goat-medium tabular-nums text-foreground">
            {gt("{percent}% left", { percent: remaining })}
          </Text>
          {reset ? (
            <Text numberOfLines={1} className="text-xs tabular-nums text-foreground-muted">
              {reset}
            </Text>
          ) : null}
        </View>
      </View>
      <View className="h-1 w-full overflow-hidden rounded-full bg-subtle">
        <View
          className="h-full rounded-full"
          style={{ width: `${remaining}%`, backgroundColor: color }}
        />
      </View>
    </View>
  );
}
