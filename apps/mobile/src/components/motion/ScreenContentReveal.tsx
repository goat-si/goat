import { useEffect, useRef, useState, type ReactNode } from "react";
import { View, type StyleProp, type ViewStyle } from "react-native";
import Animated from "react-native-reanimated";

import { resolveRevealMotionConfig } from "./motionTokens";
import { MotionShimmerActiveContext } from "./PerceivedLatencySkeleton";
import {
  readReanimatedExport,
  resolveEaseOutTimingConfig,
  safeCancelAnimation,
  setSharedValue,
  useSafeAnimatedStyle,
  useSafeSharedValue,
} from "./reanimatedSafe";
import { useMotionReduced } from "./useMotionReduced";

const OVERLAY_FILL_STYLE: ViewStyle = {
  position: "absolute",
  top: 0,
  right: 0,
  bottom: 0,
  left: 0,
};

export interface ScreenContentRevealProps {
  readonly children: ReactNode;
  /** When true, displays `skeleton` while hiding unready content. */
  readonly loading?: boolean;
  /** Matched-geometry passive skeleton rendered while `loading` is true. */
  readonly skeleton?: ReactNode;
  /**
   * When true, animates content on initial mount even if `loading` starts false.
   * Defaults to `false` so cached screens paint at full opacity on frame 0 with zero delay.
   */
  readonly revealOnMount?: boolean;
  /** Restricts motion to opacity only (translateY = 0), e.g. over keyboard-anchored screens. */
  readonly opacityOnly?: boolean;
  /**
   * Keeps the passive skeleton mounted briefly as a fading non-interactive overlay during the
   * `loading: true -> false` handoff. Set `false` if the fallback holds interactive inputs.
   */
  readonly retainSkeletonOverlay?: boolean;
  /** Optional key that replays a subtle reveal when switching logical content in place. */
  readonly contentKey?: string | null;
  readonly className?: string;
  readonly style?: StyleProp<ViewStyle>;
  readonly testID?: string;
}

/**
 * GPU-composited (`opacity` + `translateY <= 8px`) content reveal and passive skeleton crossfade.
 *
 * - Cached/ready mounts (`loading === false`, `revealOnMount === false`) paint immediately at
 *   `opacity: 1, translateY: 0` with zero animation delay or extra timers.
 * - Loading -> ready transitions immediately cancel shimmer loops inside any exiting skeleton via
 *   `MotionShimmerActiveContext`, crossfade live content in (`180ms` ease-out, `90ms` opacity-only
 *   under Reduce Motion), and unmount the exiting overlay cleanly on completion.
 */
export function ScreenContentReveal(props: ScreenContentRevealProps) {
  const loading = props.loading ?? false;
  const revealOnMount = props.revealOnMount ?? false;
  const retainSkeletonOverlay = props.retainSkeletonOverlay ?? true;
  const reducedMotion = useMotionReduced();
  const motion = resolveRevealMotionConfig({
    reducedMotion,
    opacityOnly: props.opacityOnly,
  });

  const shouldAnimateInitial = !loading && revealOnMount;
  const contentOpacity = useSafeSharedValue(shouldAnimateInitial ? motion.initialOpacity : 1);
  const contentTranslateY = useSafeSharedValue(shouldAnimateInitial ? motion.initialTranslateY : 0);
  const overlayOpacity = useSafeSharedValue(0);

  const [exitingSkeleton, setExitingSkeleton] = useState<ReactNode>(null);
  const previousLoadingRef = useRef(loading);
  const previousContentKeyRef = useRef(props.contentKey);
  const latestSkeletonRef = useRef<ReactNode>(null);
  const revealGenerationRef = useRef(0);
  const mountedRef = useRef(true);

  // oxlint-disable-next-line goat/react-effect-budget -- tracks mount lifecycle and cancels UI-thread animations on unmount
  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      safeCancelAnimation(contentOpacity);
      safeCancelAnimation(contentTranslateY);
      safeCancelAnimation(overlayOpacity);
    };
  }, [contentOpacity, contentTranslateY, overlayOpacity]);

  // oxlint-disable-next-line goat/react-effect-budget -- coordinates UI-thread reveal and skeleton crossfade teardown on loading/key transitions
  useEffect(() => {
    const wasLoading = previousLoadingRef.current;
    const keyChanged =
      props.contentKey !== undefined && props.contentKey !== previousContentKeyRef.current;
    previousLoadingRef.current = loading;
    previousContentKeyRef.current = props.contentKey;

    if (loading) {
      if (props.skeleton !== undefined && props.skeleton !== null) {
        latestSkeletonRef.current = props.skeleton;
      }
      revealGenerationRef.current += 1;
      safeCancelAnimation(contentOpacity);
      safeCancelAnimation(contentTranslateY);
      safeCancelAnimation(overlayOpacity);
      setExitingSkeleton(null);
      return;
    }

    const shouldReveal = wasLoading || (revealOnMount && revealGenerationRef.current === 0) || keyChanged;
    if (!shouldReveal) {
      setSharedValue(contentOpacity, 1);
      setSharedValue(contentTranslateY, 0);
      return;
    }

    const generation = revealGenerationRef.current + 1;
    revealGenerationRef.current = generation;

    safeCancelAnimation(contentOpacity);
    safeCancelAnimation(contentTranslateY);
    safeCancelAnimation(overlayOpacity);

    const enterTiming = resolveEaseOutTimingConfig(motion.durationMs);
    const exitTiming = resolveEaseOutTimingConfig(motion.exitDurationMs);
    const timingFn = readReanimatedExport("withTiming");
    const runOnJsFn = readReanimatedExport("runOnJS");

    setSharedValue(contentOpacity, motion.initialOpacity);
    setSharedValue(contentTranslateY, motion.initialTranslateY);
    setSharedValue(contentOpacity, typeof timingFn === "function" ? timingFn(1, enterTiming) : 1);
    if (motion.initialTranslateY !== 0) {
      setSharedValue(
        contentTranslateY,
        typeof timingFn === "function" ? timingFn(0, enterTiming) : 0,
      );
    } else {
      setSharedValue(contentTranslateY, 0);
    }

    const clearOverlay = (targetGeneration: number) => {
      if (mountedRef.current && revealGenerationRef.current === targetGeneration) {
        setExitingSkeleton(null);
      }
    };

    if (wasLoading && retainSkeletonOverlay && latestSkeletonRef.current != null) {
      setExitingSkeleton(latestSkeletonRef.current);
      setSharedValue(overlayOpacity, 1);
      if (typeof timingFn === "function" && typeof runOnJsFn === "function") {
        setSharedValue(
          overlayOpacity,
          timingFn(0, exitTiming, (finished) => {
            "worklet";
            if (finished) {
              runOnJsFn(clearOverlay)(generation);
            }
          }),
        );
      } else {
        setSharedValue(overlayOpacity, 0);
        clearOverlay(generation);
      }
    } else {
      setExitingSkeleton(null);
      setSharedValue(overlayOpacity, 0);
    }
  }, [
    contentOpacity,
    contentTranslateY,
    loading,
    motion.durationMs,
    motion.exitDurationMs,
    motion.initialOpacity,
    motion.initialTranslateY,
    overlayOpacity,
    props.contentKey,
    props.skeleton,
    retainSkeletonOverlay,
    revealOnMount,
  ]);

  const opacityOnly = props.opacityOnly === true;
  const contentAnimatedStyle = useSafeAnimatedStyle(() => {
    "worklet";
    if (opacityOnly) {
      return { opacity: contentOpacity.value };
    }
    return {
      opacity: contentOpacity.value,
      transform: [{ translateY: contentTranslateY.value }],
    };
  });

  const overlayAnimatedStyle = useSafeAnimatedStyle(() => {
    "worklet";
    return { opacity: overlayOpacity.value };
  });

  if (loading) {
    return (
      <View testID={props.testID} className={props.className ?? "flex-1"} style={props.style}>
        {props.skeleton ?? null}
      </View>
    );
  }

  return (
    <View testID={props.testID} className={props.className ?? "flex-1"} style={props.style}>
      <Animated.View style={[{ flex: 1 }, contentAnimatedStyle]}>{props.children}</Animated.View>
      {exitingSkeleton !== null ? (
        <MotionShimmerActiveContext value={false}>
          <Animated.View
            pointerEvents="none"
            accessibilityElementsHidden
            importantForAccessibility="no-hide-descendants"
            style={[OVERLAY_FILL_STYLE, overlayAnimatedStyle]}
          >
            {exitingSkeleton}
          </Animated.View>
        </MotionShimmerActiveContext>
      ) : null}
    </View>
  );
}
