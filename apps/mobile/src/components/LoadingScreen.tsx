import { StatusBar, View } from "react-native";
import { useSafeAreaInsets } from "react-native-safe-area-context";
import { useAppearancePreferences } from "../features/settings/appearance/AppearancePreferencesProvider";

import { AppText as Text } from "./ui/AppText";
import { ThreadListSkeleton } from "./ui/ShimmerSkeleton";

export function LoadingScreen(props: {
  readonly message: string;
  readonly embedded?: boolean;
  readonly messagePlacement?: "above-spinner" | "below-spinner";
}) {
  const { themeAppearance: colorScheme } = useAppearancePreferences();
  const insets = useSafeAreaInsets();
  const messagePlacement = props.messagePlacement ?? "below-spinner";

  return (
    <View
      className={props.embedded ? "flex-1" : "flex-1 bg-screen"}
      style={{ paddingTop: props.embedded ? 0 : insets.top }}
    >
      <StatusBar barStyle={colorScheme === "dark" ? "light-content" : "dark-content"} />
      <View className="flex-1 justify-center gap-4 px-2">
        {messagePlacement === "above-spinner" ? (
          <Text className="px-4 font-goat-medium text-sm text-foreground-muted">
            {props.message}
          </Text>
        ) : null}
        <ThreadListSkeleton rows={4} label={props.message} />
        {messagePlacement === "below-spinner" ? (
          <Text className="px-4 font-goat-medium text-sm text-foreground-muted">
            {props.message}
          </Text>
        ) : null}
      </View>
    </View>
  );
}
