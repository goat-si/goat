import { Pressable, View } from "react-native";

import { SymbolView } from "../../components/ui/AppSymbol";
import { AppText as Text } from "../../components/ui/AppText";
import { useSafeGT } from "../../i18n/safeGT";
import { cn } from "../../lib/cn";

export interface PendingRequestPagerBarProps {
  readonly index: number;
  readonly count: number;
  readonly label: string;
  readonly onPrev?: () => void;
  readonly onNext?: () => void;
  readonly testIDPrefix?: string;
}

/**
 * Quiet monochrome `1 / N` request pager rendered directly above a pending approval
 * or user-input card so multiple queued requests page in place with zero sheet flicker.
 */
export function PendingRequestPagerBar(props: PendingRequestPagerBarProps) {
  const gt = useSafeGT();
  if (props.count <= 1) return null;

  const currentPosition = Math.min(props.count, Math.max(1, props.index + 1));
  const atStart = currentPosition <= 1;
  const atEnd = currentPosition >= props.count;
  const prefix = props.testIDPrefix ?? "pending-request-pager";

  return (
    <View
      testID={prefix}
      className="flex-row items-center justify-between rounded-2xl border border-border bg-card px-3 py-1"
    >
      <Text className="font-goat-medium text-xs text-foreground-muted">
        {props.label}
      </Text>
      <View className="flex-row items-center gap-1">
        <Pressable
          testID={`${prefix}-prev`}
          accessibilityRole="button"
          accessibilityLabel={gt("Previous request")}
          accessibilityState={{ disabled: atStart }}
          disabled={atStart}
          hitSlop={6}
          onPress={props.onPrev}
          className={cn(
            "min-h-[36px] min-w-[36px] items-center justify-center rounded-xl active:opacity-70",
            atStart ? "opacity-35" : undefined,
          )}
        >
          <SymbolView
            name="chevron.left"
            size={13}
            tintColorClassName="accent-foreground"
          />
        </Pressable>
        <Text
          testID={`${prefix}-counter`}
          tabular
          className="min-w-[44px] text-center font-goat-semibold text-xs text-foreground"
        >
          {gt("{position} / {total}", {
            position: currentPosition,
            total: props.count,
          })}
        </Text>
        <Pressable
          testID={`${prefix}-next`}
          accessibilityRole="button"
          accessibilityLabel={gt("Next request")}
          accessibilityState={{ disabled: atEnd }}
          disabled={atEnd}
          hitSlop={6}
          onPress={props.onNext}
          className={cn(
            "min-h-[36px] min-w-[36px] items-center justify-center rounded-xl active:opacity-70",
            atEnd ? "opacity-35" : undefined,
          )}
        >
          <SymbolView
            name="chevron.right"
            size={13}
            tintColorClassName="accent-foreground"
          />
        </Pressable>
      </View>
    </View>
  );
}
