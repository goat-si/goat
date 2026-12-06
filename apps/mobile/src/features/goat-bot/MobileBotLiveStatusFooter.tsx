import { useEffect } from "react";
import { Pressable, Text, View } from "react-native";
import Animated, {
  cancelAnimation,
  Easing,
  ReduceMotion,
  useAnimatedStyle,
  useSharedValue,
  withDelay,
  withRepeat,
  withSequence,
  withTiming,
} from "react-native-reanimated";

import { useAppActive, useReduceMotionEnabled } from "../../lib/appState";
import { useScaledTextRole } from "../settings/appearance/useScaledTextRole";
import type { MobileBotLiveStatus } from "./mobileBotLiveStatus";

const DOT_DELAYS_MS = [0, 150, 300] as const;
const REST_OPACITY = 0.5;
const BOUNCE_STEP_MS = 280;
const BOUNCE_PAUSE_MS = 340;

function BouncingDot(props: { readonly delayMs: number; readonly animate: boolean }) {
  const { animate, delayMs } = props;
  const progress = useSharedValue(0);

  useEffect(() => {
    if (!animate) {
      cancelAnimation(progress);
      progress.set(0);
      return;
    }
    const stepTiming = {
      duration: BOUNCE_STEP_MS,
      easing: Easing.inOut(Easing.quad),
      reduceMotion: ReduceMotion.System,
    };
    const pauseTiming = {
      duration: BOUNCE_PAUSE_MS,
      reduceMotion: ReduceMotion.System,
    };
    progress.set(
      withDelay(
        delayMs,
        withRepeat(
          withSequence(
            withTiming(1, stepTiming),
            withTiming(0, stepTiming),
            withTiming(0, pauseTiming),
          ),
          -1,
          false,
        ),
      ),
    );
    return () => {
      cancelAnimation(progress);
    };
  }, [animate, delayMs, progress]);

  const dotStyle = useAnimatedStyle(() => ({
    opacity: REST_OPACITY + progress.value * 0.4,
    transform: [{ translateY: -3 * progress.value }],
  }));

  return (
    <Animated.View
      testID="goat-bot-live-dot"
      className="size-[5px] rounded-full bg-foreground-muted"
      style={dotStyle}
    />
  );
}

/**
 * Bare, borderless live phase indicator (`IMG_3222.png`) directly above the composer:
 * three soft muted staggered bouncing dots + calm phase label (`Thinking`, `Working`,
 * `Wrapping up`). Falls back to static calm dots under reduced motion or when out of view.
 * When idle with active background tasks, renders a subtle clickable neutral `"Working · N"` chip.
 */
export function MobileBotLiveStatusFooter(props: {
  readonly status: MobileBotLiveStatus | null;
  readonly botName: string;
  readonly inView?: boolean;
  readonly onOpenWork: () => void;
}) {
  const appActive = useAppActive();
  const reducedMotion = useReduceMotionEnabled();
  const label = useScaledTextRole("label");
  const status = props.status;
  if (status === null) return null;

  if (status.kind === "background") {
    return (
      <Pressable
        testID="goat-bot-background-status"
        accessibilityRole="button"
        accessibilityLabel={`${status.label}. Open work`}
        onPress={props.onOpenWork}
        className="min-h-[44px] self-start justify-center px-1 active:opacity-70"
      >
        <View className="flex-row items-center gap-2 rounded-full border border-border-subtle bg-subtle px-3 py-1">
          <View className="size-[5px] rounded-full bg-foreground-muted" />
          <Text className="text-foreground-muted" style={label} numberOfLines={1}>
            {status.label}
          </Text>
        </View>
      </Pressable>
    );
  }

  const animate = appActive && !reducedMotion && props.inView !== false;
  return (
    <View
      testID="goat-bot-live-status"
      accessible
      accessibilityRole="text"
      accessibilityLiveRegion="polite"
      accessibilityLabel={`${props.botName}: ${status.label}`}
      className="flex-row items-center gap-2.5 self-start px-2 py-1"
    >
      <View
        accessibilityElementsHidden
        importantForAccessibility="no-hide-descendants"
        className="flex-row items-center gap-1"
      >
        {DOT_DELAYS_MS.map((delayMs) => (
          <BouncingDot key={delayMs} delayMs={delayMs} animate={animate} />
        ))}
      </View>
      <Text className="text-foreground-muted" style={label} numberOfLines={1}>
        {status.label}
      </Text>
    </View>
  );
}
