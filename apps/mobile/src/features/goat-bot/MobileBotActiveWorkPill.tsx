import { useEffect, useState } from "react";
import { Pressable, Text, View } from "react-native";
import Animated, {
  cancelAnimation,
  Easing,
  ReduceMotion,
  useAnimatedStyle,
  useSharedValue,
  withRepeat,
  withSequence,
  withTiming,
} from "react-native-reanimated";

import { useSafeGT } from "../../i18n/safeGT";
import { useReduceMotionEnabled } from "../../lib/appState";
import { useResumeSafeAnimationActive } from "../../state/use-resume-safe-animation";
import { useScaledTextRole } from "../settings/appearance/useScaledTextRole";
import { isSlackActiveWork, type MobileBotActiveWork } from "./mobileBotLiveStatus";
import { MobileSlackLogo } from "./MobileBotSvgChips";

const PULSE_MS = 1000;

/** The live dot: a slow opacity breath, held still under reduced motion, in the background or out of view. */
function PulseDot(props: { readonly animate: boolean }) {
  const { animate } = props;
  const progress = useSharedValue(0);
  useEffect(() => {
    if (!animate) {
      cancelAnimation(progress);
      progress.set(0);
      return;
    }
    const timing = { duration: PULSE_MS, easing: Easing.inOut(Easing.quad), reduceMotion: ReduceMotion.System };
    progress.set(withRepeat(withSequence(withTiming(1, timing), withTiming(0, timing)), -1, false));
    return () => {
      cancelAnimation(progress);
    };
  }, [animate, progress]);
  const dotStyle = useAnimatedStyle(() => ({ opacity: 1 - progress.value * 0.6 }));
  return (
    <Animated.View
      testID="goat-bot-active-work-dot"
      className="size-[6px] rounded-full bg-status-online"
      style={dotStyle}
    />
  );
}

/**
 * Active Work live pill: a live dot, how many tasks GOAT Bot left running and the first one's title
 * ("1 task running · Build APK", "2 tasks running · Build APK +1"). One task opens in one tap; several
 * open a compact list of them, plus All tasks (the bot's Home).
 */
export function MobileBotActiveWorkPill(props: {
  readonly items: ReadonlyArray<MobileBotActiveWork>;
  readonly inView?: boolean;
  readonly onOpen: (item: MobileBotActiveWork) => void;
  readonly onOpenAll: () => void;
}) {
  const gt = useSafeGT();
  const appActive = useResumeSafeAnimationActive();
  const reducedMotion = useReduceMotionEnabled();
  const label = useScaledTextRole("label");
  const [open, setOpen] = useState(false);
  const first = props.items[0];
  if (first === undefined) return null;
  const count = props.items.length;
  const many = count > 1;
  const showPicker = open && many;
  const titleOf = (item: MobileBotActiveWork) =>
    item.title.trim() || gt("Untitled task", { $context: "botActiveWork" });
  const title = titleOf(first);
  const text = many
    ? gt("{count} tasks running · {title} +{more}", { $context: "botActiveWork", count, title, more: count - 1 })
    : gt("1 task running · {title}", { $context: "botActiveWork", title });
  const accessibilityLabel = many
    ? gt("{count} tasks running. Show them", { $context: "botActiveWork", count })
    : gt("Open running task {title}", { $context: "botActiveWork", title });
  return (
    <View className="self-start gap-1">
      <Pressable
        testID="goat-bot-active-work"
        accessibilityRole="button"
        accessibilityLabel={accessibilityLabel}
        accessibilityState={many ? { expanded: showPicker } : undefined}
        onPress={() => (many ? setOpen(!open) : props.onOpen(first))}
        className="min-h-[44px] max-w-full self-start justify-center px-1 active:opacity-70"
      >
        <View className="max-w-full flex-row items-center gap-2 rounded-full border border-border-subtle bg-subtle px-3 py-1">
          <PulseDot animate={appActive && !reducedMotion && props.inView !== false} />
          {isSlackActiveWork(first) ? <MobileSlackLogo size={12} testID="goat-bot-active-work-slack" /> : null}
          <Text className="shrink text-foreground-muted" style={label} numberOfLines={1}>
            {text}
          </Text>
        </View>
      </Pressable>
      {showPicker ? (
        <View
          testID="goat-bot-active-work-picker"
          accessibilityLabel={gt("Running tasks", { $context: "botActiveWork" })}
          className="mx-1 self-start rounded-xl border border-border-subtle bg-subtle py-1"
        >
          {props.items.map((item) => (
            <Pressable
              key={item.taskId}
              testID="goat-bot-active-work-item"
              accessibilityRole="button"
              onPress={() => {
                setOpen(false);
                props.onOpen(item);
              }}
              className="min-h-[44px] flex-row items-center gap-2 px-3 active:opacity-70"
            >
              {isSlackActiveWork(item) ? <MobileSlackLogo size={12} testID="goat-bot-active-work-item-slack" /> : null}
              <Text className="text-foreground" style={label} numberOfLines={1}>
                {titleOf(item)}
              </Text>
            </Pressable>
          ))}
          <Pressable
            testID="goat-bot-active-work-all"
            accessibilityRole="button"
            onPress={() => {
              setOpen(false);
              props.onOpenAll();
            }}
            className="min-h-[44px] justify-center px-3 active:opacity-70"
          >
            <Text className="text-foreground-muted" style={label} numberOfLines={1}>
              {gt("All tasks", { $context: "botActiveWork" })}
            </Text>
          </Pressable>
        </View>
      ) : null}
    </View>
  );
}
