import { createContext, use, useEffect } from "react";
import { View, type StyleProp, type ViewStyle } from "react-native";
import Animated from "react-native-reanimated";

import { useOptionalScreenActive as useScreenActive } from "../../lib/routeFocusContext";
import { useResumeSafeAnimationActive } from "../../state/use-resume-safe-animation";
import { cn } from "../../lib/cn";
import {
  MOTION_SHIMMER_HALF_CYCLE_MS,
  MOTION_SHIMMER_MAX_OPACITY,
  MOTION_SHIMMER_MIN_OPACITY,
  MOTION_SHIMMER_STATIC_OPACITY,
} from "./motionTokens";
import {
  readReanimatedExport,
  resolvePulseTimingConfig,
  safeCancelAnimation,
  setSharedValue,
  useSafeAnimatedStyle,
  useSafeSharedValue,
} from "./reanimatedSafe";
import { useMotionReduced } from "./useMotionReduced";

/**
 * Ancestor control for disabling UI-thread shimmer loops immediately when content resolves
 * (for example, while an exiting skeleton overlay fades out).
 */
export const MotionShimmerActiveContext = createContext(true);

/**
 * Single GPU-composited shimmer bar driven strictly on the Reanimated UI thread via `opacity`.
 * Automatically cancels its repeat animation when inactive, backgrounded, unmounted, or under
 * system Reduce Motion.
 */
export function MotionShimmerBar(props: {
  readonly className?: string;
  readonly style?: StyleProp<ViewStyle>;
  readonly animated?: boolean;
}) {
  const reducedMotion = useMotionReduced();
  const screenActive = useScreenActive();
  const resumeSafe = useResumeSafeAnimationActive();
  const ancestorActive = use(MotionShimmerActiveContext);
  const shouldAnimate =
    (props.animated ?? true) && !reducedMotion && screenActive && resumeSafe && ancestorActive;
  const opacity = useSafeSharedValue(
    shouldAnimate ? MOTION_SHIMMER_MIN_OPACITY : MOTION_SHIMMER_STATIC_OPACITY,
  );

  // oxlint-disable-next-line goat/react-effect-budget -- starts and cancels UI-thread opacity pulse cleanly on state/unmount changes
  useEffect(() => {
    if (!shouldAnimate) {
      safeCancelAnimation(opacity);
      setSharedValue(opacity, MOTION_SHIMMER_STATIC_OPACITY);
      return;
    }
    const pulseConfig = resolvePulseTimingConfig(MOTION_SHIMMER_HALF_CYCLE_MS);
    const repeatFn = readReanimatedExport("withRepeat");
    const sequenceFn = readReanimatedExport("withSequence");
    const timingFn = readReanimatedExport("withTiming");
    setSharedValue(opacity, MOTION_SHIMMER_MIN_OPACITY);
    if (
      typeof repeatFn === "function" &&
      typeof sequenceFn === "function" &&
      typeof timingFn === "function"
    ) {
      setSharedValue(
        opacity,
        repeatFn(
          sequenceFn(
            timingFn(MOTION_SHIMMER_MAX_OPACITY, pulseConfig),
            timingFn(MOTION_SHIMMER_MIN_OPACITY, pulseConfig),
          ),
          -1,
          false,
        ),
      );
    }
    return () => {
      safeCancelAnimation(opacity);
    };
  }, [opacity, shouldAnimate]);

  const animatedStyle = useSafeAnimatedStyle(() => {
    "worklet";
    return { opacity: opacity.value };
  });

  if (!shouldAnimate) {
    const extraStyle =
      props.style && !Array.isArray(props.style) && typeof props.style === "object"
        ? props.style
        : undefined;
    return (
      <View
        accessibilityElementsHidden
        importantForAccessibility="no-hide-descendants"
        className={cn("rounded-md bg-grouped-card", props.className)}
        style={
          extraStyle !== undefined
            ? { opacity: MOTION_SHIMMER_STATIC_OPACITY, ...extraStyle }
            : props.style
              ? [{ opacity: MOTION_SHIMMER_STATIC_OPACITY }, props.style]
              : { opacity: MOTION_SHIMMER_STATIC_OPACITY }
        }
      />
    );
  }

  return (
    <Animated.View
      accessibilityElementsHidden
      importantForAccessibility="no-hide-descendants"
      className={cn("rounded-md bg-grouped-card", props.className)}
      style={[animatedStyle, props.style]}
    />
  );
}

export type PerceivedLatencySkeletonVariant =
  | "conversation"
  | "conversation-compact"
  | "bot-hub"
  | "file-tree"
  | "code-file"
  | "terminal"
  | "notes"
  | "decisions"
  | "preview";

const CONVERSATION_ROWS = [0, 1, 2] as const;
const COMPACT_CONVERSATION_ROWS = [0, 1] as const;
const BOT_HUB_ROWS = [0, 1, 2] as const;
const FILE_TREE_WIDTHS = ["58%", "74%", "46%", "68%", "52%", "64%"] as const;
const CODE_LINE_WIDTHS = ["72%", "88%", "60%", "82%", "48%", "76%", "54%", "66%"] as const;
const TERMINAL_LINE_WIDTHS = ["64%", "86%", "52%", "74%"] as const;
const NOTES_ROWS = [0, 1, 2] as const;

/**
 * Layout-matched GPU-composited skeleton presets for Thread, GOAT Bot, and detail sub-screens.
 * Consumes semantic Uniwind tokens only (`bg-grouped-card`, `bg-card`, `bg-user-bubble`, `border-border`).
 */
export function PerceivedLatencySkeleton(props: {
  readonly variant: PerceivedLatencySkeletonVariant;
  readonly label?: string;
  readonly animated?: boolean;
  readonly className?: string;
  readonly testID?: string;
}) {
  const animated = props.animated ?? true;
  const label = props.label ?? "Loading content...";

  switch (props.variant) {
    case "conversation":
      return (
        <View
          testID={props.testID}
          accessible
          accessibilityRole="progressbar"
          accessibilityLabel={label}
          className={cn("w-full gap-4 px-4 py-4", props.className)}
        >
          {CONVERSATION_ROWS.map((index) =>
            index % 2 === 0 ? (
              <View key={index} className="items-end">
                <View className="w-[74%] gap-2 rounded-card bg-user-bubble px-4 py-3">
                  <MotionShimmerBar className="h-3.5 w-[86%]" animated={animated} />
                  <MotionShimmerBar className="h-3.5 w-[54%]" animated={animated} />
                </View>
              </View>
            ) : (
              <View
                key={index}
                className="w-[88%] gap-2.5 rounded-card border border-border bg-card px-4 py-3.5"
              >
                <MotionShimmerBar className="h-3.5 w-[90%]" animated={animated} />
                <MotionShimmerBar className="h-3.5 w-[76%]" animated={animated} />
                <MotionShimmerBar className="h-3.5 w-[46%]" animated={animated} />
              </View>
            ),
          )}
        </View>
      );

    case "conversation-compact":
      return (
        <View
          testID={props.testID}
          accessibilityElementsHidden
          importantForAccessibility="no-hide-descendants"
          className={cn("w-full gap-2.5", props.className)}
        >
          {COMPACT_CONVERSATION_ROWS.map((index) =>
            index === 0 ? (
              <View key={index} className="items-end">
                <View className="w-[68%] gap-1.5 rounded-card bg-user-bubble px-3 py-2.5">
                  <MotionShimmerBar className="h-3 w-[82%]" animated={animated} />
                </View>
              </View>
            ) : (
              <View
                key={index}
                className="w-[86%] gap-2 rounded-card border border-border bg-card px-3 py-2.5"
              >
                <MotionShimmerBar className="h-3 w-[90%]" animated={animated} />
                <MotionShimmerBar className="h-3 w-[64%]" animated={animated} />
              </View>
            ),
          )}
        </View>
      );

    case "bot-hub":
      return (
        <View
          testID={props.testID}
          accessible
          accessibilityRole="progressbar"
          accessibilityLabel={label}
          className={cn("w-full gap-2.5 py-2", props.className)}
        >
          {BOT_HUB_ROWS.map((index) => (
            <View
              key={index}
              className="flex-row items-center gap-3 rounded-card border border-border bg-card px-3.5 py-3"
            >
              <MotionShimmerBar className="h-8 w-8 rounded-full" animated={animated} />
              <View className="flex-1 gap-2">
                <MotionShimmerBar
                  className="h-3.5"
                  style={{ width: index % 2 === 0 ? "62%" : "48%" }}
                  animated={animated}
                />
                <MotionShimmerBar
                  className="h-3"
                  style={{ width: index === 1 ? "80%" : "68%" }}
                  animated={animated}
                />
              </View>
            </View>
          ))}
        </View>
      );

    case "file-tree":
      return (
        <View
          testID={props.testID}
          accessible
          accessibilityRole="progressbar"
          accessibilityLabel={label}
          className={cn("w-full gap-2 px-4 py-3", props.className)}
        >
          {FILE_TREE_WIDTHS.map((width, index) => (
            <View
              key={index}
              className="flex-row items-center gap-3 rounded-xl border border-border bg-card px-3.5 py-3"
            >
              <MotionShimmerBar className="h-5 w-5 rounded" animated={animated} />
              <MotionShimmerBar className="h-3.5" style={{ width }} animated={animated} />
            </View>
          ))}
        </View>
      );

    case "code-file":
      return (
        <View
          testID={props.testID}
          accessible
          accessibilityRole="progressbar"
          accessibilityLabel={label}
          className={cn("w-full gap-2.5 px-4 py-4", props.className)}
        >
          {CODE_LINE_WIDTHS.map((width, index) => (
            <View key={index} className="flex-row items-center gap-3">
              <MotionShimmerBar className="h-3 w-6 rounded" animated={animated} />
              <MotionShimmerBar
                className="h-3.5 rounded"
                style={{ width, marginLeft: index % 3 === 1 ? 12 : 0 }}
                animated={animated}
              />
            </View>
          ))}
        </View>
      );

    case "terminal":
      return (
        <View
          testID={props.testID}
          accessible
          accessibilityRole="progressbar"
          accessibilityLabel={label}
          className={cn("w-full gap-2.5 px-4 py-4", props.className)}
        >
          {TERMINAL_LINE_WIDTHS.map((width, index) => (
            <View key={index} className="flex-row items-center gap-2">
              <MotionShimmerBar className="h-3 w-3 rounded-sm" animated={animated} />
              <MotionShimmerBar className="h-3 rounded" style={{ width }} animated={animated} />
            </View>
          ))}
        </View>
      );

    case "notes":
      return (
        <View
          testID={props.testID}
          accessible
          accessibilityRole="progressbar"
          accessibilityLabel={label}
          className={cn("w-full gap-3 py-2", props.className)}
        >
          {NOTES_ROWS.map((index) => (
            <View
              key={index}
              className="gap-2 rounded-xl border border-border bg-card p-4"
            >
              <MotionShimmerBar
                className="h-4"
                style={{ width: index === 0 ? "56%" : "44%" }}
                animated={animated}
              />
              <MotionShimmerBar className="h-3 w-[88%]" animated={animated} />
              <MotionShimmerBar className="h-3 w-[64%]" animated={animated} />
            </View>
          ))}
        </View>
      );

    case "decisions":
      return (
        <View
          testID={props.testID}
          accessible
          accessibilityRole="progressbar"
          accessibilityLabel={label}
          className={cn("w-full gap-3 py-2", props.className)}
        >
          <View className="gap-3 rounded-card border border-border bg-card p-4">
            <MotionShimmerBar className="h-4 w-[58%]" animated={animated} />
            <MotionShimmerBar className="h-3 w-[90%]" animated={animated} />
            <MotionShimmerBar className="h-3 w-[72%]" animated={animated} />
            <View className="flex-row gap-2 pt-2">
              <MotionShimmerBar className="h-10 w-24 rounded-full" animated={animated} />
              <MotionShimmerBar className="h-10 w-28 rounded-full" animated={animated} />
            </View>
          </View>
        </View>
      );

    case "preview":
      return (
        <View
          testID={props.testID}
          accessible
          accessibilityRole="progressbar"
          accessibilityLabel={label}
          className={cn("w-full flex-1 gap-3 px-4 py-4", props.className)}
        >
          <MotionShimmerBar className="h-9 w-full rounded-full" animated={animated} />
          <MotionShimmerBar className="w-full flex-1 rounded-card" animated={animated} />
        </View>
      );
  }
}
