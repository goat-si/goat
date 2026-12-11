import type { ReactNode } from "react";
import { useLayoutEffect } from "react";
import { Platform, type ViewStyle } from "react-native";
import Animated, {
  ReduceMotion,
  useAnimatedStyle,
  useSharedValue,
  withTiming,
} from "react-native-reanimated";

import { GlassSurface } from "../../components/ui/GlassSurface";
import { useUniwindTheme } from "../../lib/useUniwindTheme";
import { COMPOSER_LAYOUT_TRANSITION, COMPOSER_TRANSITION_DURATION_MS } from "./composerTransitions";

// The composer's glass pill, shared by a coding thread's composer and a bot chat's.
const AnimatedGlassSurface = Animated.createAnimatedComponent(GlassSurface);
export function ComposerSurface(props: {
  readonly children: ReactNode;
  readonly style: ViewStyle;
  readonly animateLayout?: boolean;
}) {
  const colors = useUniwindTheme();
  const targetBorderRadius =
    typeof props.style.borderRadius === "number" ? props.style.borderRadius : 0;
  const animatedBorderRadius = useSharedValue(targetBorderRadius);
  const shouldAnimate = props.animateLayout !== false && Platform.OS !== "android";
  useLayoutEffect(() => {
    animatedBorderRadius.set(
      shouldAnimate
        ? withTiming(targetBorderRadius, {
            duration: COMPOSER_TRANSITION_DURATION_MS,
            reduceMotion: ReduceMotion.System,
          })
        : targetBorderRadius,
    );
  }, [animatedBorderRadius, shouldAnimate, targetBorderRadius]);
  const borderCurve = props.style.borderCurve;
  const animatedShapeStyle = useAnimatedStyle(() => ({
    borderRadius: animatedBorderRadius.value,
    ...(borderCurve ? { borderCurve } : {}),
  }));
  const layoutTransition = shouldAnimate ? COMPOSER_LAYOUT_TRANSITION : undefined;

  // Animate every native frame or glass and content jump to final height inside the clip.
  return (
    <Animated.View
      className={
        Platform.OS === "android" ? undefined : "shadow-[0_6px_28px] shadow-adaptive-black-a15-a35"
      }
      layout={layoutTransition}
      style={[
        animatedShapeStyle,
        {
          overflow: "hidden",
          ...(Platform.OS === "android" ? { elevation: 2 } : undefined),
        },
      ]}
    >
      <AnimatedGlassSurface
        chrome="none"
        fallbackColor={colors["--color-composer-surface"]}
        fallbackClassName="border border-composer-border"
        glassEffectStyle="regular"
        pointerEvents="none"
        tintColor="transparent"
        layout={layoutTransition}
        style={[{ position: "absolute", inset: 0 }, animatedShapeStyle]}
      >
        {null}
      </AnimatedGlassSurface>
      <Animated.View
        collapsable={false}
        layout={layoutTransition}
        style={[props.style, animatedShapeStyle]}
      >
        {props.children}
      </Animated.View>
    </Animated.View>
  );
}
