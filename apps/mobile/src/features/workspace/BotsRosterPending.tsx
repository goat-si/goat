import { View } from "react-native";

import { AppText as Text } from "../../components/ui/AppText";
import { useSafeGT } from "../../i18n/safeGT";

/** Preserve the shape of the last visible page without holding any profile or action. */
export function BotsRosterPending({ pinned, rows }: { pinned: number; rows: number }) {
  const gt = useSafeGT();
  return (
    <View testID="bots-roster-pending">
      <View accessibilityElementsHidden importantForAccessibility="no-hide-descendants">
        <View className="mb-5 flex-row flex-wrap items-start justify-around gap-y-4 px-4 pt-3">
          {Array.from({ length: pinned }, (_, slot) => (
            <View key={slot} testID="bots-pending-tile" className="w-[31%] min-w-[96px] max-w-[112px] items-center gap-3">
              <View className="size-[66px] rounded-full bg-subtle-strong" />
              <View className="h-3 w-14 rounded-full bg-subtle" />
              {slot > 0 ? <View className="mt-1 h-6 w-16 rounded-full bg-subtle" /> : null}
            </View>
          ))}
        </View>
        {rows > 0 ? <View className="mb-2 ml-5 h-3 w-12 rounded-full bg-subtle" /> : null}
        {Array.from({ length: rows }, (_, row) => (
          <View key={row} testID="bots-pending-row" className="min-h-[64px] flex-row items-center gap-3.5 px-5">
            <View className="size-[34px] rounded-full bg-subtle-strong" />
            <View className="flex-1 gap-2">
              <View className="h-3 w-1/3 rounded-full bg-subtle-strong" />
              <View className="h-3 w-2/3 rounded-full bg-subtle" />
            </View>
          </View>
        ))}
      </View>
      <Text accessibilityLiveRegion="polite" className="px-5 py-2 text-center text-[13px] text-foreground-muted">
        {gt("Syncing your bots and recent activity.")}
      </Text>
    </View>
  );
}
