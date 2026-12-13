import { Platform, Pressable, View } from "react-native";

import { SymbolView } from "../../components/ui/AppSymbol";
import { useSafeGT } from "../../i18n/safeGT";
import { NativeStackScreenOptions } from "../../native/StackHeader";
import { openConversationFind } from "./conversationFindStore";

export interface BotHeaderReopenAction {
  readonly disabled: boolean;
  readonly onPress: () => void;
}

/**
 * Right-side native header actions in the Bot chat (iOS): compact Reopen closed chat (only when a
 * closed chat exists) beside Find in chat. Android shows `BotFindChipButton` in the same top bar.
 */
export function BotFindHeaderButton(props: {
  readonly findKey: string | null;
  readonly reopenChat?: BotHeaderReopenAction | null | undefined;
}) {
  const gt = useSafeGT();
  const { findKey, reopenChat = null } = props;
  if (Platform.OS !== "ios") return null;
  const findLabel = gt("Find in chat");
  const reopenLabel = gt("Reopen closed chat");
  const reopenDisabled = Boolean(reopenChat?.disabled);
  return (
    <NativeStackScreenOptions
      options={{
        unstable_headerRightItems: () => [
          ...(reopenChat
            ? [
                {
                  accessibilityLabel: reopenLabel,
                  disabled: reopenDisabled,
                  icon: { name: "arrow.counterclockwise", type: "sfSymbol" as const },
                  identifier: "goat-bot-chat-reopen",
                  label: reopenLabel,
                  onPress: reopenChat.onPress,
                  type: "button" as const,
                },
              ]
            : []),
          ...(findKey !== null
            ? [
                {
                  accessibilityLabel: findLabel,
                  icon: { name: "magnifyingglass", type: "sfSymbol" as const },
                  identifier: "goat-bot-find",
                  label: findLabel,
                  onPress: () => openConversationFind(findKey),
                  type: "button" as const,
                },
              ]
            : []),
        ],
      }}
      optionsVersion={`${findKey ?? ""}:${findLabel}:${reopenChat ? "reopen" : "none"}:${reopenDisabled ? "busy" : "idle"}:${reopenLabel}`}
    />
  );
}

/** Android's Bot top bar has no native header: trailing 48dp Reopen (when available) + Find actions. */
export function BotFindChipButton(props: {
  readonly findKey: string | null;
  readonly reopenChat?: BotHeaderReopenAction | null | undefined;
}) {
  const gt = useSafeGT();
  const { findKey, reopenChat = null } = props;
  if (findKey === null && reopenChat === null) return null;
  return (
    <View className="flex-row items-center">
      {reopenChat ? (
        <Pressable
          testID="goat-bot-chat-reopen"
          accessibilityRole="button"
          accessibilityLabel={gt("Reopen closed chat")}
          disabled={reopenChat.disabled}
          onPress={reopenChat.onPress}
          className="min-h-[48px] min-w-[48px] items-center justify-center rounded-full active:opacity-70"
          style={{ opacity: reopenChat.disabled ? 0.5 : 1 }}
        >
          <SymbolView name="arrow.counterclockwise" size={18} tintColorClassName="accent-icon" />
        </Pressable>
      ) : null}
      {findKey !== null ? (
        <Pressable
          testID="goat-bot-find"
          accessibilityRole="button"
          accessibilityLabel={gt("Find in chat")}
          onPress={() => openConversationFind(findKey)}
          className="min-h-[48px] min-w-[48px] items-center justify-center rounded-full active:opacity-70"
        >
          <SymbolView name="magnifyingglass" size={20} tintColorClassName="accent-icon" />
        </Pressable>
      ) : null}
    </View>
  );
}
