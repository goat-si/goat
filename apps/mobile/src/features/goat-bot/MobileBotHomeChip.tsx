import type { ReactNode } from "react";
import { Pressable, View } from "react-native";

import { SymbolView } from "../../components/ui/AppSymbol";
import { AppText } from "../../components/ui/AppText";
import { useSafeGT } from "../../i18n/safeGT";
import { MOBILE_CHROME_MAX_FONT_SCALE } from "../../lib/typography";

/**
 * Android hides the native header, so the bot's top bar holds Back, the bot name chip (Home),
 * compact `+` New chat beside it, and trailing Reopen/Find actions on ONE horizontal line.
 * Touch targets stay >= 48dp on Android.
 */
export function MobileBotHomeChip(props: {
  readonly botName: string;
  readonly face?: ReactNode;
  readonly onOpen: () => void;
  readonly onBack?: (() => void) | undefined;
  readonly onNewChat?: (() => void) | undefined;
  readonly newChatDisabled?: boolean | undefined;
  /** Trailing actions at the bar's end (Reopen closed chat, Find in chat). */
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
          className="min-h-[48px] min-w-[48px] shrink-0 items-center justify-center rounded-full active:opacity-70"
        >
          <SymbolView name="chevron.left" size={20} tintColorClassName="accent-icon" />
        </Pressable>
      ) : null}
      <Pressable
        accessibilityRole="button"
        accessibilityLabel={props.botName}
        accessibilityHint={`Opens ${props.botName}'s home`}
        onPress={props.onOpen}
        className={
          props.onBack
            ? "min-h-[48px] min-w-0 shrink justify-center"
            : "min-h-[48px] min-w-0 shrink justify-center pl-2"
        }
      >
        <View className="min-w-0 flex-row items-center gap-1.5 rounded-full bg-goat-bot-message py-1 pl-1 pr-3">
          <View accessibilityElementsHidden importantForAccessibility="no-hide-descendants">
            {props.face}
          </View>
          <AppText
            numberOfLines={1}
            maxFontSizeMultiplier={MOBILE_CHROME_MAX_FONT_SCALE}
            className="min-w-0 max-w-[180px] shrink font-semibold text-foreground"
          >
            {props.botName}
          </AppText>
          <SymbolView name="chevron.down" size={11} tintColorClassName="accent-icon-muted" />
        </View>
      </Pressable>
      {props.onNewChat ? (
        <Pressable
          testID="goat-bot-chat-new"
          accessibilityRole="button"
          accessibilityLabel={gt("New chat")}
          disabled={props.newChatDisabled}
          onPress={props.onNewChat}
          className="min-h-[48px] min-w-[48px] shrink-0 items-center justify-center active:opacity-70"
          style={{ opacity: props.newChatDisabled ? 0.5 : 1 }}
        >
          <View className="h-9 w-9 items-center justify-center rounded-full bg-goat-bot-message">
            <SymbolView name="plus" size={16} tintColorClassName="accent-icon" />
          </View>
        </Pressable>
      ) : null}
      {props.trailing ? <View className="ml-auto shrink-0">{props.trailing}</View> : null}
    </View>
  );
}
