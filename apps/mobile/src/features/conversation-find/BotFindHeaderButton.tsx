import { Platform, Pressable } from "react-native";

import { SymbolView } from "../../components/ui/AppSymbol";
import { useSafeGT } from "../../i18n/safeGT";
import { NativeStackScreenOptions } from "../../native/StackHeader";
import { openConversationFind } from "./conversationFindStore";

/** "Find in chat" in the Bot chat's native header (iOS); Android shows `BotFindChipButton` beside the chip. */
export function BotFindHeaderButton(props: { readonly findKey: string | null }) {
  const gt = useSafeGT();
  const { findKey } = props;
  if (Platform.OS !== "ios" || findKey === null) return null;
  const label = gt("Find in chat");
  return (
    <NativeStackScreenOptions
      options={{
        unstable_headerRightItems: () => [
          {
            accessibilityLabel: label,
            icon: { name: "magnifyingglass", type: "sfSymbol" as const },
            identifier: "goat-bot-find",
            label,
            onPress: () => openConversationFind(findKey),
            type: "button" as const,
          },
        ],
      }}
      optionsVersion={`${findKey}:${label}`}
    />
  );
}

/** Android's Bot top bar has no native header: the same action as a 48dp button after the chip. */
export function BotFindChipButton(props: { readonly findKey: string | null }) {
  const gt = useSafeGT();
  const { findKey } = props;
  if (findKey === null) return null;
  return (
    <Pressable
      testID="goat-bot-find"
      accessibilityRole="button"
      accessibilityLabel={gt("Find in chat")}
      onPress={() => openConversationFind(findKey)}
      className="min-h-[48px] min-w-[48px] items-center justify-center rounded-full active:opacity-70"
    >
      <SymbolView name="magnifyingglass" size={20} tintColorClassName="accent-icon" />
    </Pressable>
  );
}
