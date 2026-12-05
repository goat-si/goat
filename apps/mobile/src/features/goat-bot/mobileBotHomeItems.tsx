import type { ReactNode } from "react";
import { Pressable, ScrollView, Text, View } from "react-native";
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
    <View>
      <View className="items-center gap-2 pt-2 pb-4">
        {props.heroFace}
        <Text accessibilityRole="header" className="text-xl font-semibold text-foreground">
          {props.botName}
        </Text>
      </View>
    </View>
  );
}

export function MobileBotWorkTabs<T extends string>(props: {
  readonly tabs: ReadonlyArray<T>;
  readonly active: T;
  readonly onSelect: (tab: T) => void;
}) {
  return (
    <View className="bg-screen py-2">
      <ScrollView
        horizontal
        showsHorizontalScrollIndicator={false}
        contentContainerClassName="grow justify-center gap-1"
      >
        {props.tabs.map((name) => (
          <Pressable
            key={name}
            accessibilityRole="button"
            accessibilityState={{ selected: props.active === name }}
            onPress={() => props.onSelect(name)}
            className={
              props.active === name
                ? "min-h-[44px] justify-center rounded-full bg-goat-bot-message px-4"
                : "min-h-[44px] justify-center px-4"
            }
          >
            <Text className={props.active === name ? "text-foreground" : "text-foreground-muted"}>
              {name}
            </Text>
          </Pressable>
        ))}
      </ScrollView>
    </View>
  );
}
