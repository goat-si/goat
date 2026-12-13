import { useEffect } from "react";
import { Text, View } from "react-native";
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

import { useReduceMotionEnabled } from "../../lib/appState";
import { useResumeSafeAnimationActive } from "../../state/use-resume-safe-animation";
import { useScaledTextRole } from "../settings/appearance/useScaledTextRole";
import { MobileBotActiveWorkPill } from "./MobileBotActiveWorkPill";
import type { MobileBotActiveWork, MobileBotLiveStatus } from "./mobileBotLiveStatus";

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
 * Tasks GOAT Bot left running show as the Active Work pill beside it (alone when the bot is idle);
 * nothing shows while the chat waits on the person (status null), so the ask speaks.
 */
export function MobileBotLiveStatusFooter(props: {
  readonly status: MobileBotLiveStatus | null;
  readonly botName: string;
  readonly inView?: boolean;
  /** The tasks GOAT Bot left running (session.activeWork). */
  readonly activeWork?: ReadonlyArray<MobileBotActiveWork>;
  /** Opens one running task (its worker thread, else its own screen). */
  readonly onOpenActiveWork?: (item: MobileBotActiveWork) => void;
  /** Opens the bot's Home, where all its work is listed. */
  readonly onOpenWork: () => void;
}) {
  const appActive = useResumeSafeAnimationActive();
  const reducedMotion = useReduceMotionEnabled();
  const label = useScaledTextRole("label");
  const status = props.status;
  if (status === null) return null;
  const activeWork = props.activeWork ?? [];
  const pill =
    props.onOpenActiveWork !== undefined && activeWork.length > 0 ? (
      <MobileBotActiveWorkPill
        // A new pill when one task becomes several (or back), so a picker opened earlier never reopens by itself.
        key={activeWork.length > 1 ? "many" : "one"}
        items={activeWork}
        inView={props.inView}
        onOpen={props.onOpenActiveWork}
        onOpenAll={props.onOpenWork}
      />
    ) : null;

  if (status.kind === "background") return pill;

  const animate = appActive && !reducedMotion && props.inView !== false;
  const phase = (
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
  if (pill === null) return phase;
  return (
    <View className="flex-row flex-wrap items-center gap-x-2">
      {phase}
      {pill}
    </View>
  );
}
