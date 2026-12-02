import { StyleSheet, View } from "react-native";
import Animated, { type SharedValue, useAnimatedStyle } from "react-native-reanimated";

import { AppActivityIndicator } from "../../components/ui/AppActivityIndicator";
import { AppText as Text } from "../../components/ui/AppText";
import { feedLoadingOverlayLabel } from "./thread-feed-landing";
import type { ThreadContentPresentation } from "./threadContentPresentation";

/**
 * Fills the area between the header and the composer, following the composer's keyboard lift,
 * and clips text taller than that area rather than drawing it under the composer or header.
 */
export function ThreadFeedPlaceholder(props: {
  readonly bottomInset: number;
  readonly detail: string;
  readonly contentSideInsets?: { readonly left: number; readonly right: number };
  readonly horizontalPadding: number;
  readonly keyboardLift?: SharedValue<number>;
  readonly loading?: boolean;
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
            <AppActivityIndicator size="small" colorClassName="accent-icon-muted" />
          ) : null}
          <Text
            className={
              props.loading
                ? "text-center font-goat-medium text-sm text-foreground-secondary"
                : "text-center font-goat-bold text-lg text-foreground"
            }
          >
            {props.title}
          </Text>
          {props.detail.length > 0 ? (
            <Text className="text-center text-sm leading-normal text-foreground-secondary">
              {props.detail}
            </Text>
          ) : null}
        </View>
      </View>
    </Animated.View>
  );
}

export function ThreadFeedStatusOverlay(props: {
  readonly presentationKind: ThreadContentPresentation["kind"];
  readonly queuedCount: number;
  readonly settling: boolean;
  readonly empty: boolean;
  readonly contentLeftInset: number;
  readonly contentRightInset: number;
  readonly topInset: number;
  readonly bottomInset: number;
  readonly keyboardLift?: SharedValue<number>;
  readonly horizontalPadding: number;
}) {
  const loadingLabel = feedLoadingOverlayLabel({
    presentationKind: props.presentationKind,
    queuedCount: props.queuedCount,
    settling: props.settling,
  });
  if (loadingLabel !== null) {
    return (
      <View
        pointerEvents="none"
        style={[
          StyleSheet.absoluteFill,
          { left: props.contentLeftInset, right: props.contentRightInset },
        ]}
      >
        <ThreadFeedPlaceholder
          loading
          title={loadingLabel}
          detail=""
          topInset={props.topInset}
          bottomInset={props.bottomInset}
          keyboardLift={props.keyboardLift}
          horizontalPadding={props.horizontalPadding}
        />
      </View>
    );
  }
  if (!props.empty || props.presentationKind !== "ready") return null;
  return (
    <View
      pointerEvents="none"
      style={[
        StyleSheet.absoluteFill,
        { left: props.contentLeftInset, right: props.contentRightInset },
      ]}
    >
      <ThreadFeedPlaceholder
        title="No conversation yet"
        detail="Ask the agent to inspect the repo, run a command, or continue the active thread."
        topInset={props.topInset}
        bottomInset={props.bottomInset}
        keyboardLift={props.keyboardLift}
        horizontalPadding={props.horizontalPadding}
      />
    </View>
  );
}
