import type { ReactNode } from "react";
import { Text, View } from "react-native";
import type { MobileBotHomeItem } from "./MobileBotTaskList";

export const message = (key: string, node: ReactNode): MobileBotHomeItem => ({
  key,
  render: () => node,
});

export function MobileBotWorkIdentity(props: {
  readonly botName: string;
  readonly heroFace: ReactNode;
}) {
  return (
    // The first section header below owns the gap under the name.
    <View className="items-center gap-2 pt-3">
      {props.heroFace}
      <Text accessibilityRole="header" className="text-xl font-semibold text-foreground">
        {props.botName}
      </Text>
    </View>
  );
}
