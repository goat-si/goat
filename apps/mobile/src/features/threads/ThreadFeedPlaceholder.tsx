import { View } from "react-native";
import Animated, { type SharedValue, useAnimatedStyle } from "react-native-reanimated";

import { AppActivityIndicator } from "../../components/ui/AppActivityIndicator";
import { PerceivedLatencySkeleton } from "../../components/motion/PerceivedLatencySkeleton";
import { AppText as Text } from "../../components/ui/AppText";
import { Button } from "../../components/ui/Button";

/**
 * Fills the area between the header and the composer, following the composer's keyboard lift,
 * and clips text taller than that area rather than drawing it under the composer or header.
 */
export function ThreadFeedPlaceholder(props: {
  readonly actionLabel?: string;
  readonly bottomInset: number;
  readonly detail: string;
  readonly contentSideInsets?: { readonly left: number; readonly right: number };
  readonly horizontalPadding: number;
  readonly keyboardLift?: SharedValue<number>;
  readonly loading?: boolean;
  readonly onAction?: () => void;
  readonly title: string;
  readonly topInset: number;
}) {
  const { bottomInset, keyboardLift } = props;
  const areaStyle = useAnimatedStyle(() => ({
    paddingBottom: bottomInset + (keyboardLift?.value ?? 0),
  }));
  return (
    <Animated.View
      style={[
        {
          flex: 1,
          flexGrow: 1,
          paddingTop: props.topInset,
          marginLeft: props.contentSideInsets?.left,
          marginRight: props.contentSideInsets?.right,
          paddingHorizontal: props.horizontalPadding + 24,
        },
        areaStyle,
      ]}
    >
      <View className="flex-1 items-center justify-center overflow-hidden">
        <View className="max-w-[320px] items-center gap-2">
          {props.loading ? (
            <View className="mb-1 w-full items-center gap-2">
              <PerceivedLatencySkeleton variant="conversation-compact" />
              <AppActivityIndicator
                size="small"
                accessibilityRole="progressbar"
                accessibilityLabel={props.title}
              />
            </View>
          ) : null}
          <Text className="text-center font-goat-bold text-lg text-foreground">{props.title}</Text>
          <Text className="text-center text-sm leading-normal text-foreground-secondary">
            {props.detail}
          </Text>
          {props.actionLabel && props.onAction ? (
            <View className="mt-3">
              <Button label={props.actionLabel} onPress={props.onAction} tone="secondary" />
            </View>
          ) : null}
        </View>
      </View>
    </Animated.View>
  );
}
