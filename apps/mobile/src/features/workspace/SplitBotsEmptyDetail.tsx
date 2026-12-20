import { View } from "react-native";

import { SymbolView } from "../../components/ui/AppSymbol";
import { AppText as Text } from "../../components/ui/AppText";
import { useSafeGT } from "../../i18n/safeGT";

/** Empty detail pane shown beside the unfolded Android Bots sidebar before a bot is selected. */
export function SplitBotsEmptyDetail() {
  const gt = useSafeGT();
  return (
    <View className="flex-1 items-center justify-center bg-screen px-10">
      <View className="max-w-[360px] items-center gap-3">
        <SymbolView
          name="sidebar.left"
          size={34}
          tintColorClassName="accent-icon-subtle"
          type="hierarchical"
        />
        <Text className="text-center text-xl font-goat-semibold">{gt("Select a bot")}</Text>
        <Text className="text-center text-base text-foreground-muted">
          {gt("Choose a bot from the sidebar.")}
        </Text>
      </View>
    </View>
  );
}
