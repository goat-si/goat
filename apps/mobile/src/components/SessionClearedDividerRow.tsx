import { View } from "react-native";

import { SymbolView } from "./ui/AppSymbol";
import { AppText as Text } from "./ui/AppText";
import { useSafeGT } from "../i18n/safeGT";

export function isSessionClearedEntryId(id: string): boolean {
  return id.startsWith("session_cleared:");
}

export function SessionClearedDividerRow(props: { readonly entryId: string }) {
  const gt = useSafeGT();
  const isBotReset = props.entryId.startsWith("session_cleared:bot_session_reset:");
  const label = isBotReset ? gt("Bot session reset") : gt("Context cleared");
  return (
    <View
      accessible
      accessibilityRole="text"
      accessibilityLabel={label}
      className="my-2.5 flex-row items-center gap-3 px-2 py-1"
    >
      <View className="h-[1px] flex-1 bg-border-subtle" />
      <View className="flex-row items-center gap-1.5">
        <SymbolView
          name="arrow.clockwise"
          size={12}
          weight="medium"
          tintColorClassName="accent-foreground-muted"
          type="monochrome"
        />
        <Text className="text-xs font-medium text-foreground-muted" numberOfLines={1}>
          {label}
        </Text>
      </View>
      <View className="h-[1px] flex-1 bg-border-subtle" />
    </View>
  );
}
