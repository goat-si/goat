import { useEffect, useState } from "react";
import { View, type LayoutChangeEvent } from "react-native";
import Animated, {
  cancelAnimation,
  Easing,
  ReduceMotion,
  useAnimatedStyle,
  useSharedValue,
  withRepeat,
  withTiming,
} from "react-native-reanimated";

import { useReduceMotionEnabled } from "../../lib/appState";
import { useResumeSafeAnimationActive } from "../../state/use-resume-safe-animation";

const SWEEP_DURATION_MS = 1100;
const SWEEP_FADE_MS = 160;
const SWEEP_HEIGHT = 2.5;
const SWEEP_MIN_BAR_WIDTH = 48;
const SWEEP_BAR_FRACTION = 0.36;

/**
 * Zero-shift horizontal indeterminate loading sweep anchored at the bottom edge of the cached chat
 * feed (immediately above the composer). Replaces the layout-shifting top connecting banner so
 * cached messages stay completely still while connecting, reconnecting, or catching up.
 */
export function GoatBotConnectionSweep(props: {
  readonly label: string;
  readonly inView?: boolean;
}) {
  const appActive = useResumeSafeAnimationActive();
  const reducedMotion = useReduceMotionEnabled();
  const [measured, setMeasured] = useState(false);
  const trackWidth = useSharedValue(0);
  const opacity = useSharedValue(reducedMotion ? 1 : 0);
  const progress = useSharedValue(0);
  const animate = appActive && !reducedMotion && props.inView !== false && measured;
  const animateShared = useSharedValue(animate ? 1 : 0);

  // oxlint-disable-next-line goat/react-effect-budget -- Smoothly fades the horizontal loading sweep into view.
  useEffect(() => {
    if (reducedMotion) {
      opacity.set(1);
      return;
    }
    opacity.set(withTiming(1, { duration: SWEEP_FADE_MS, reduceMotion: ReduceMotion.System }));
    return () => {
      cancelAnimation(opacity);
    };
  }, [opacity, reducedMotion]);

  // oxlint-disable-next-line goat/react-effect-budget -- Drives the UI-thread horizontal loading sweep while visible.
  useEffect(() => {
    animateShared.set(animate ? 1 : 0);
    if (!animate) {
      cancelAnimation(progress);
      progress.set(0.5);
      return;
    }
    progress.set(0);
    progress.set(
      withRepeat(
        withTiming(1, {
          duration: SWEEP_DURATION_MS,
          easing: Easing.inOut(Easing.cubic),
          reduceMotion: ReduceMotion.System,
        }),
        -1,
        false,
      ),
    );
    return () => {
      cancelAnimation(progress);
    };
  }, [animate, animateShared, progress]);

  const trackStyle = useAnimatedStyle(() => ({
    opacity: opacity.value,
  }));

  const barStyle = useAnimatedStyle(() => {
    const width = trackWidth.value;
    if (width <= 0) {
      return { width: SWEEP_MIN_BAR_WIDTH, opacity: 0.75, transform: [{ translateX: 0 }] };
    }
    const barWidth = Math.max(SWEEP_MIN_BAR_WIDTH, Math.round(width * SWEEP_BAR_FRACTION));
    if (animateShared.value === 0) {
      return {
        width: barWidth,
        opacity: 0.65,
        transform: [{ translateX: Math.round((width - barWidth) / 2) }],
      };
    }
    const travel = width + barWidth;
    return {
      width: barWidth,
      opacity: 0.85,
      transform: [{ translateX: -barWidth + progress.value * travel }],
    };
  });

  const handleLayout = (event: LayoutChangeEvent) => {
    const nextWidth = Math.round(event.nativeEvent.layout.width);
    if (nextWidth > 0 && nextWidth !== trackWidth.value) {
      trackWidth.set(nextWidth);
      if (!measured) setMeasured(true);
    }
  };

  return (
    <View
      testID="goat-bot-connection-sweep"
      accessible
      accessibilityRole="progressbar"
      accessibilityLabel={props.label}
      accessibilityLiveRegion="polite"
      pointerEvents="none"
      onLayout={handleLayout}
      style={{
        position: "absolute",
        left: 16,
        right: 16,
        bottom: 0,
        height: SWEEP_HEIGHT,
        zIndex: 10,
      }}
    >
      <Animated.View
        className="w-full overflow-hidden rounded-full bg-border/35"
        style={[{ height: SWEEP_HEIGHT }, trackStyle]}
      >
        <Animated.View
          className="rounded-full bg-foreground-muted/75"
          style={[{ height: SWEEP_HEIGHT }, barStyle]}
        />
      </Animated.View>
    </View>
  );
}
