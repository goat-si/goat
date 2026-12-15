import { Pressable, View } from "react-native";

import { Chip } from "../../components/ui/Chip";
import { useSafeGT } from "../../i18n/safeGT";
import { cn } from "../../lib/cn";
import { MOBILE_CHROME_MAX_FONT_SCALE } from "../../lib/typography";
import { MobileBotSvgIcon } from "../goat-bot/MobileBotSvgChips";

export interface MachinePillProps {
  readonly machineName: string | null;
  readonly onlineCount: number;
  readonly totalCount: number;
  readonly needsYouCount?: number;
  readonly active?: boolean;
  readonly compact?: boolean;
  readonly colorScheme?: "light" | "dark";
  readonly testID?: string;
  readonly onPress: () => void;
}

/**
 * Machine filter chip (`<MachineName> · <online>/<total>`).
 */
export function MachinePill(props: MachinePillProps) {
  const gt = useSafeGT();
  const hasMachines = props.totalCount > 0;
  const label = !hasMachines ? gt("Pair machine") : (props.machineName ?? gt("All machines"));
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
      accessibilityState={{ selected: props.active }}
      onPress={props.onPress}
      className={cn(
        "min-h-[44px] min-w-[44px] justify-center active:opacity-70 android:min-h-[48px] android:min-w-[48px]",
        !props.compact && "shrink",
      )}
    >
      <Chip
        label={countText ? `${label} · ${countText}` : label}
        selected={props.active}
        leadingContent={
          <View className="flex-row items-center gap-1.5">
            <View testID="machine-status-dot" className={cn("size-2 rounded-full", dotClass)} />
            <MobileBotSvgIcon
              name={hasMachines && props.machineName === null && props.totalCount > 1 ? "server" : "laptop"}
              size={14}
              colorClassName={props.active ? "accent-primary-foreground" : "accent-icon-muted"}
              testID="machine-pill-icon"
            />
          </View>
        }
        trailingIcon="chevron.down"
        glass
        colorScheme={props.colorScheme}
        maxFontSizeMultiplier={MOBILE_CHROME_MAX_FONT_SCALE}
      />
    </Pressable>
  );
}
