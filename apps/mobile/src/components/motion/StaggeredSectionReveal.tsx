import { useEffect, type ReactNode } from "react";
import type { StyleProp, ViewStyle } from "react-native";
import Animated from "react-native-reanimated";

import {
  MOTION_STAGGER_STEP_MS,
  resolveRevealMotionConfig,
} from "./motionTokens";
import {
  readReanimatedExport,
  resolveEaseOutTimingConfig,
  safeCancelAnimation,
  setSharedValue,
  useSafeAnimatedStyle,
  useSafeSharedValue,
} from "./reanimatedSafe";
import { useMotionReduced } from "./useMotionReduced";

/**
 * Lightweight GPU-composited (`opacity` + `translateY <= 6px`) entrance for stacked non-virtualized
 * sections on detail screens. Stagger delay is capped at `96ms` and collapses to an instant / short
 * opacity-only fade under system Reduce Motion.
 */
export function StaggeredSectionReveal(props: {
  readonly children: ReactNode;
  /** Zero-based section index controlling capped stagger delay. */
  readonly index?: number;
  readonly className?: string;
  readonly style?: StyleProp<ViewStyle>;
  readonly testID?: string;
}) {
  const reducedMotion = useMotionReduced();
  const delayMs = Math.max(0, props.index ?? 0) * MOTION_STAGGER_STEP_MS;
  const motion = resolveRevealMotionConfig({ reducedMotion, delayMs });

  const opacity = useSafeSharedValue(motion.initialOpacity);
  const translateY = useSafeSharedValue(motion.initialTranslateY);

  // oxlint-disable-next-line goat/react-effect-budget -- triggers one-shot UI-thread section entrance and cancels on unmount
  useEffect(() => {
    const timing = resolveEaseOutTimingConfig(motion.durationMs);
    const timingFn = readReanimatedExport("withTiming");
    const delayFn = readReanimatedExport("withDelay");
    const nextOpacity = typeof timingFn === "function" ? timingFn(1, timing) : 1;
    setSharedValue(
      opacity,
      motion.delayMs > 0 && typeof delayFn === "function"
        ? delayFn(motion.delayMs, nextOpacity)
        : nextOpacity,
    );
    if (motion.initialTranslateY !== 0) {
      const nextTranslate = typeof timingFn === "function" ? timingFn(0, timing) : 0;
      setSharedValue(
        translateY,
        motion.delayMs > 0 && typeof delayFn === "function"
          ? delayFn(motion.delayMs, nextTranslate)
          : nextTranslate,
      );
    } else {
      setSharedValue(translateY, 0);
    }
    return () => {
      safeCancelAnimation(opacity);
      safeCancelAnimation(translateY);
    };
  }, [motion.delayMs, motion.durationMs, motion.initialTranslateY, opacity, translateY]);

  const animatedStyle = useSafeAnimatedStyle(() => {
    "worklet";
    return {
      opacity: opacity.value,
      transform: [{ translateY: translateY.value }],
    };
  });

  return (
    <Animated.View testID={props.testID} className={props.className} style={[props.style, animatedStyle]}>
      {props.children}
    </Animated.View>
  );
}
