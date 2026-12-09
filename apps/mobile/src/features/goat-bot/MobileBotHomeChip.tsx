import type { ReactNode } from "react";
import { Pressable, View } from "react-native";

import { SymbolView } from "../../components/ui/AppSymbol";
import { AppText } from "../../components/ui/AppText";
import { useSafeGT } from "../../i18n/safeGT";

/**
 * Android hides the native header, so the bot's top bar holds an optional Back control beside
 * the chip that opens the bot's home. Touch targets stay >= 48dp on Android.
 */
export function MobileBotHomeChip(props: {
  readonly botName: string;
  readonly face?: ReactNode;
  readonly onOpen: () => void;
  readonly onBack?: (() => void) | undefined;
  /** An action at the bar's end (Find in chat). */
  readonly trailing?: ReactNode;
}) {
  const gt = useSafeGT();
  return (
    <View className="flex-row items-center gap-1 px-2">
      {props.onBack ? (
        <Pressable
          testID="goat-bot-android-back"
          accessibilityRole="button"
          accessibilityLabel={gt("Back")}
          onPress={props.onBack}
          className="min-h-[48px] min-w-[48px] items-center justify-center rounded-full active:opacity-70"
        >
          <SymbolView name="chevron.left" size={20} tintColorClassName="accent-icon" />
        </Pressable>
      ) : null}
      <Pressable
        accessibilityRole="button"
        accessibilityLabel={props.botName}
        accessibilityHint={`Opens ${props.botName}'s home`}
        onPress={props.onOpen}
        className={props.onBack ? "min-h-[48px] justify-center" : "min-h-[48px] justify-center pl-2"}
      >
        <View className="flex-row items-center gap-1.5 rounded-full bg-goat-bot-message py-1 pl-1 pr-3">
          <View accessibilityElementsHidden importantForAccessibility="no-hide-descendants">
            {props.face}
          </View>
          <AppText numberOfLines={1} className="max-w-[200px] font-semibold text-foreground">
            {props.botName}
          </AppText>
          <SymbolView name="chevron.down" size={11} tintColorClassName="accent-icon-muted" />
        </View>
      </Pressable>
      {props.trailing ? <View className="ml-auto">{props.trailing}</View> : null}
    </View>
  );
}
