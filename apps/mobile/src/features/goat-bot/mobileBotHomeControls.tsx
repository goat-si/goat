import { Platform, Pressable, StyleSheet, Text, View } from "react-native";

import { useSafeGT } from "../../i18n/safeGT";
import { MOBILE_CHROME_MAX_FONT_SCALE } from "../../lib/typography";
import { MobileBotSvgIcon, type MobileBotSvgIconName } from "./MobileBotSvgChips";

/** A section header's action: a 44pt (48dp) target whose words sit on the title's baseline. */
export function MobileBotSectionAction(props: {
  readonly label: string;
  readonly icon?: MobileBotSvgIconName;
  readonly onPress: () => void;
  readonly testID?: string;
}) {
  return (
    <Pressable
      testID={props.testID}
      accessibilityRole="button"
      onPress={props.onPress}
      className="min-h-[44px] min-w-[44px] flex-row items-end justify-end gap-1 pb-2 active:opacity-70 android:min-h-[48px] android:min-w-[48px]"
    >
      {props.icon ? (
        <View className="pb-0.5">
          <MobileBotSvgIcon name={props.icon} size={14} colorClassName="accent-icon" />
        </View>
      ) : null}
      <Text className="text-xs font-medium text-foreground">{props.label}</Text>
    </Pressable>
  );
}

/**
 * A neutral segmented control: a quiet capsule track with one raised pill. Each segment is a full
 * 44pt (48dp) target around its 30pt pill, so the control reads compact and still takes a thumb.
 */
export function MobileBotSegmented<Value extends string>(props: {
  readonly options: ReadonlyArray<{
    readonly value: Value;
    readonly label: string;
    readonly icon?: MobileBotSvgIconName;
  }>;
  readonly selected: Value;
  readonly onSelect: (value: Value) => void;
  readonly className?: string;
}) {
  return (
    <View
      accessibilityRole="tablist"
      className={`min-h-[44px] flex-row items-center android:min-h-[48px] ${props.className ?? ""}`}
    >
      <View
        pointerEvents="none"
        className="absolute bottom-1 left-0 right-0 top-1 rounded-full border-border bg-subtle"
        style={{ borderWidth: StyleSheet.hairlineWidth }}
      />
      {props.options.map((option) => {
        const selected = option.value === props.selected;
        return (
          <Pressable
            key={option.value}
            accessibilityRole="tab"
            accessibilityState={{ selected }}
            onPress={() => props.onSelect(option.value)}
            className="min-h-[44px] min-w-[56px] flex-1 justify-center px-[3px] active:opacity-70 android:min-h-[48px]"
          >
            <View
              className={
                selected
                  ? "min-h-[30px] flex-row items-center justify-center gap-1.5 rounded-full border-input-border bg-grouped-card px-3"
                  : "min-h-[30px] flex-row items-center justify-center gap-1.5 rounded-full px-3"
              }
              style={selected ? { borderWidth: StyleSheet.hairlineWidth } : undefined}
            >
              {option.icon ? (
                <MobileBotSvgIcon
                  name={option.icon}
                  size={14}
                  colorClassName={selected ? "accent-icon" : "accent-icon-muted"}
                />
              ) : null}
              <Text
                numberOfLines={1}
                // Chrome text stops growing at the app's chrome cap, so two segments still fit one row at large sizes.
                maxFontSizeMultiplier={MOBILE_CHROME_MAX_FONT_SCALE}
                className={
                  selected
                    ? "text-sm font-medium text-foreground"
                    : "text-sm font-medium text-foreground-muted"
                }
              >
                {option.label}
              </Text>
            </View>
          </Pressable>
        );
      })}
    </View>
  );
}

/**
 * The sheet's header: the grab bar, then one 44pt row with Close, the Home / Library control and
 * Edit. It stays mounted under a peek or board, where it takes no touch and no assistive focus.
 */
export function MobileBotSheetHeader<Tab extends string>(props: {
  readonly tabs: ReadonlyArray<{ readonly value: Tab; readonly label: string }>;
  readonly active: Tab;
  readonly onSelect: (tab: Tab) => void;
  readonly onClose: () => void;
  /** Opens Edit bot; absent for the main bot or when it cannot be edited. */
  readonly onEdit?: (() => void) | undefined;
  readonly covered: boolean;
}) {
  const gt = useSafeGT();
  return (
    <View
      pointerEvents={props.covered ? "none" : "auto"}
      accessibilityElementsHidden={props.covered}
      importantForAccessibility={props.covered ? "no-hide-descendants" : "auto"}
    >
      {Platform.OS === "ios" ? (
        <View
          accessibilityElementsHidden
          className="mb-1 h-1 w-9 self-center rounded-full bg-border"
        />
      ) : null}
      <View className="min-h-[44px] flex-row items-center gap-2 android:min-h-[48px]">
        <View className="shrink-0 grow items-start">
          <Pressable
            accessibilityRole="button"
            onPress={props.onClose}
            className="min-h-[44px] min-w-[44px] justify-center android:min-h-[48px] android:min-w-[48px]"
          >
            <Text maxFontSizeMultiplier={MOBILE_CHROME_MAX_FONT_SCALE} className="text-foreground">
              {gt("Close")}
            </Text>
          </Pressable>
        </View>
        <MobileBotSegmented
          className="w-[224px] shrink"
          options={props.tabs}
          selected={props.active}
          onSelect={props.onSelect}
        />
        <View className="shrink-0 grow items-end">
          {props.onEdit ? (
            <Pressable
              accessibilityRole="button"
              accessibilityLabel={gt("Edit bot")}
              onPress={props.onEdit}
              className="min-h-[44px] min-w-[44px] items-center justify-center android:min-h-[48px] android:min-w-[48px]"
            >
              <MobileBotSvgIcon name="pencil" size={18} colorClassName="accent-icon-muted" />
            </Pressable>
          ) : (
            <View className="min-w-[44px] android:min-w-[48px]" />
          )}
        </View>
      </View>
    </View>
  );
}
