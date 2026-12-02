import { Pressable, View } from "react-native";

import { SymbolView } from "../../components/ui/AppSymbol";
import { AppText as Text } from "../../components/ui/AppText";
import { useSafeGT } from "../../i18n/safeGT";
import { cn } from "../../lib/cn";

export interface MachinePillProps {
  readonly machineName: string | null;
  readonly onlineCount: number;
  readonly totalCount: number;
  readonly needsYouCount?: number;
  readonly active?: boolean;
  readonly compact?: boolean;
  readonly testID?: string;
  readonly onPress: () => void;
}

/**
 * Thumb-zone 30-machine selector pill (`<MachineName> · <online>/<total>`).
 * Uses neutral chrome with semantic status dot and tabular-nums counters.
 */
export function MachinePill(props: MachinePillProps) {
  const gt = useSafeGT();
  const hasMachines = props.totalCount > 0;
  const label = !hasMachines
    ? gt("Pair machine")
    : (props.machineName ?? gt("All machines"));
  const countText = hasMachines ? `${props.onlineCount}/${props.totalCount}` : null;
  const needsYou = (props.needsYouCount ?? 0) > 0;
  const dotClass = !hasMachines
    ? "bg-icon-muted"
    : needsYou
      ? "bg-attention"
      : props.onlineCount > 0
        ? "bg-status-online"
        : "bg-icon-muted";

  const accessibilityLabel = countText
    ? gt("{label}, {online} of {total} online", {
        label,
        online: props.onlineCount,
        total: props.totalCount,
      })
    : label;

  return (
    <Pressable
      testID={props.testID ?? "machine-pill"}
      accessibilityRole="button"
      accessibilityLabel={accessibilityLabel}
      onPress={props.onPress}
      className={cn(
        "flex-row items-center gap-1.5 rounded-full border border-border bg-grouped-card active:opacity-80",
        props.compact ? "min-h-[34px] px-2.5 py-1" : "min-h-[38px] px-3 py-1.5",
        props.active ? "border-foreground/30 bg-card" : undefined,
      )}
    >
      <View className={cn("size-2 rounded-full", dotClass)} />
      <Text
        numberOfLines={1}
        className="max-w-[136px] shrink font-goat-medium text-xs text-foreground"
      >
        {label}
      </Text>
      {countText ? (
        <>
          <Text className="text-xs text-foreground-muted">·</Text>
          <Text tabular className="font-goat-medium text-xs text-foreground-muted">
            {countText}
          </Text>
        </>
      ) : null}
      <SymbolView
        name="chevron.down"
        size={11}
        tintColorClassName="accent-icon-muted"
        type="monochrome"
      />
    </Pressable>
  );
}
