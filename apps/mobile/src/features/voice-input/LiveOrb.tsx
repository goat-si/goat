import IconDots from "@tabler/icons-react-native/IconDots";
import IconChevronDown from "@tabler/icons-react-native/IconChevronDown";
import IconMicrophone from "@tabler/icons-react-native/IconMicrophone";
import IconMicrophoneOff from "@tabler/icons-react-native/IconMicrophoneOff";
import IconPhoneOff from "@tabler/icons-react-native/IconPhoneOff";
import IconVolume from "@tabler/icons-react-native/IconVolume";
import IconVolumeOff from "@tabler/icons-react-native/IconVolumeOff";
import { useEffect, useState } from "react";
import {
  AppState,
  BackHandler,
  Keyboard,
  Pressable,
  Text,
  useWindowDimensions,
  View,
} from "react-native";
import { Gesture, GestureDetector, GestureHandlerRootView } from "react-native-gesture-handler";
import { useReanimatedKeyboardAnimation } from "react-native-keyboard-controller";
import Animated, {
  cancelAnimation,
  runOnJS,
  useAnimatedStyle,
  useReducedMotion,
  useSharedValue,
  withRepeat,
  withSpring,
  withTiming,
  type SharedValue,
} from "react-native-reanimated";
import { useSafeAreaInsets } from "react-native-safe-area-context";
import Svg, { Circle, Path } from "react-native-svg";
import { useSafeGT } from "../../i18n/safeGT";
import { useUniwindTheme } from "../../lib/useUniwindTheme";
import { useResumeSafeAnimationActive } from "../../state/use-resume-safe-animation";
import { changeLiveCall, endLiveCall, type LiveCall } from "../../state/liveCall";
import { LiveRtcMedia } from "./LiveRtcMedia";
import type { RtcBridge } from "./liveRtc";
import { runLiveConversation } from "./liveConversation";
import type { CallPhase } from "./liveSpeech";

const MINI = 60;
const GAP = 12;
const minimize = () => changeLiveCall({ expanded: false });
const expand = () => changeLiveCall({ expanded: true });

function Sphere({
  diameter,
  level,
  animate,
}: {
  diameter: number;
  level: SharedValue<number>;
  animate: boolean;
}) {
  const theme = useUniwindTheme();
  const pulse = useSharedValue(0);
  // oxlint-disable-next-line goat/react-effect-budget -- Stop the UI-thread repeat during resume settling and on teardown.
  useEffect(() => {
    if (!animate) {
      pulse.set(0);
      return;
    }
    pulse.set(withRepeat(withTiming(1, { duration: 2100 }), -1, true));
    return () => cancelAnimation(pulse);
  }, [animate, pulse]);
  const motion = useAnimatedStyle(() => ({
    transform: [
      { scale: animate ? 0.84 + 0.06 * pulse.get() + 0.1 * level.get() : 0.9 },
      { rotate: `${animate ? pulse.get() * 35 + level.get() * 12 : 0}deg` },
    ],
  }));
  const ink = theme["--color-primary"];
  const light = theme["--color-primary-foreground"];
  return (
    <Animated.View pointerEvents="none" style={motion}>
      <Svg width={diameter} height={diameter} viewBox="0 0 100 100">
        <Circle cx="50" cy="50" r="49" fill={ink} opacity={0.1} />
        <Circle cx="50" cy="50" r="45" fill={ink} />
        <Path
          d="M8 49C9 22 39 2 63 11C84 20 90 41 76 49C52 64 28 29 8 49Z"
          fill={light}
          opacity={0.22}
        />
        <Path d="M9 55C32 25 59 76 91 48C83 83 34 113 9 55Z" fill={light} opacity={0.14} />
        <Path
          d="M22 33C31 16 50 11 68 21"
          fill="none"
          stroke={light}
          strokeWidth={3}
          strokeLinecap="round"
          opacity={0.55}
        />
        <Circle cx="50" cy="50" r="43" fill="none" stroke={light} strokeOpacity={0.23} />
      </Svg>
    </Animated.View>
  );
}

function Action({
  label,
  icon: Icon,
  onPress,
  danger = false,
}: {
  label: string;
  icon: typeof IconVolume;
  onPress: () => void;
  danger?: boolean;
}) {
  const theme = useUniwindTheme();
  return (
    <Pressable
      accessibilityRole="button"
      accessibilityLabel={label}
      onPress={onPress}
      className={
        danger
          ? "size-14 items-center justify-center rounded-full bg-composer-stop active:opacity-70"
          : "size-14 items-center justify-center rounded-full bg-subtle-strong active:opacity-70"
      }
    >
      <Icon
        size={23}
        strokeWidth={1.75}
        color={theme[danger ? "--color-composer-stop-foreground" : "--color-foreground"]}
      />
    </Pressable>
  );
}

function bound(value: number) {
  "worklet";
  return Math.max(0, Math.min(value, 1));
}

export function LiveOrb({ call }: { readonly call: LiveCall }) {
  const gt = useSafeGT();
  const insets = useSafeAreaInsets();
  const { width, height } = useWindowDimensions();
  const keyboard = useReanimatedKeyboardAnimation();
  const reduced = useReducedMotion();
  const active = useResumeSafeAnimationActive();
  const { expanded, muted, confirmed, target, speaker } = call;
  const [rtc, setRtc] = useState<RtcBridge | null>(null);
  const [phase, setPhase] = useState<CallPhase>("connecting");
  const [caption, setCaption] = useState({ target, text: "" });
  const level = useSharedValue(0);
  const x = useSharedValue(1);
  const y = useSharedValue(0);
  const startX = useSharedValue(0);
  const startY = useSharedValue(0);
  const horizontal = Math.max(1, width - insets.left - insets.right - MINI - GAP * 2);
  const top = insets.top + GAP;
  const vertical = height - top - MINI - GAP;
  const bottom = insets.bottom;
  const keyboardHeight = keyboard.height;
  const left = insets.left + GAP;
  const position = useAnimatedStyle(() => ({
    transform: [
      { translateX: left + horizontal * bound(x.get()) },
      {
        translateY:
          top +
          bound(y.get()) * Math.max(0, vertical - Math.max(bottom, -keyboardHeight.get()) - 64),
      },
    ],
  }));
  // oxlint-disable-next-line react/capitalized-calls -- Gesture Handler builder.
  const drag = Gesture.Pan()
    .minDistance(5)
    .onStart(() => {
      cancelAnimation(x);
      cancelAnimation(y);
      startX.set(x.get());
      startY.set(y.get());
    })
    .onUpdate((event) => {
      x.set(bound(startX.get() + event.translationX / horizontal));
      y.set(
        bound(
          startY.get() +
            event.translationY /
              Math.max(1, vertical - Math.max(bottom, -keyboardHeight.get()) - 64),
        ),
      );
    })
    .onEnd(() => {
      const right = Math.round(x.get());
      const low = Math.round(y.get());
      const spring = { damping: 22, stiffness: 280, overshootClamping: true };
      x.set(reduced ? right : withSpring(right, spring));
      y.set(reduced ? low : withSpring(low, spring));
    });
  // oxlint-disable-next-line react/capitalized-calls -- Gesture Handler builder.
  const swipe = Gesture.Pan()
    .activeOffsetY(12)
    .onEnd((event) => {
      if (event.translationY > 72 || event.velocityY > 650) runOnJS(minimize)();
    });

  // oxlint-disable-next-line goat/react-effect-budget -- Own native resources only for a confirmed, unmuted destination.
  useEffect(() => {
    setCaption({ target, text: "" });
    if (!confirmed || muted) return;
    return runLiveConversation(
      target,
      {
        phase: (next) => {
          setPhase(next);
          if (next === "error") changeLiveCall({ confirmed: false, expanded: true });
        },
        caption: (text) => setCaption({ target, text }),
        level: (rms) => level.set(Math.min(1, Math.sqrt(rms * 6))),
      },
      setRtc,
    );
  }, [confirmed, muted, target, level]);
  // oxlint-disable-next-line goat/react-effect-budget -- Backgrounding relinquishes capture until the user explicitly unmutes.
  useEffect(() => {
    const background = AppState.addEventListener("change", (state) => {
      if (state === "background") changeLiveCall({ muted: true });
    });
    const back = BackHandler.addEventListener("hardwareBackPress", () => {
      if (!expanded) return false;
      minimize();
      return true;
    });
    if (expanded) Keyboard.dismiss();
    return () => {
      background.remove();
      back.remove();
    };
  }, [expanded]);

  const failed = !confirmed && phase === "error";
  const animate = active && !reduced && confirmed && !muted && !failed;
  const label = failed
    ? gt("Voice unavailable. Check the microphone and paired computer.")
    : !confirmed
      ? gt("Start live voice")
      : muted
        ? gt("Muted")
        : phase === "listening"
          ? gt("Listening")
          : phase === "user"
            ? gt("You’re speaking")
            : phase === "thinking"
              ? gt("Thinking")
              : phase === "speaking"
                ? gt("Speaking")
                : gt("Connecting");
  const compact = height - top - bottom < 540;
  const size = Math.min(width * 0.6, height * (compact ? 0.2 : 0.34), 270);
  const StatusIcon = muted
    ? IconMicrophoneOff
    : phase === "speaking"
      ? IconVolume
      : phase === "thinking" || phase === "connecting"
        ? IconDots
        : IconMicrophone;
  const colors = useUniwindTheme();
  const sheet = (
    <GestureDetector gesture={swipe}>
      <View
        className="absolute inset-0 bg-screen px-6"
        accessibilityViewIsModal
        onAccessibilityEscape={minimize}
        style={{ paddingTop: top, paddingBottom: bottom + GAP }}
      >
        <View className="flex-row items-center gap-3">
          <Action icon={IconChevronDown} label={gt("Minimize call")} onPress={minimize} />
          <Text numberOfLines={1} className="flex-1 text-lg font-goat-medium text-foreground">
            {target.title}
          </Text>
        </View>
        <View className="flex-1 items-center justify-center gap-3">
          {(!compact || confirmed) && <Sphere diameter={size} level={level} animate={animate} />}
          <View className="flex-row items-center justify-center gap-2">
            {confirmed && (
              <StatusIcon size={18} strokeWidth={1.75} color={colors["--color-foreground"]} />
            )}
            <Text
              accessibilityLiveRegion="polite"
              className="text-center text-base font-goat-medium text-foreground"
            >
              {label}
            </Text>
          </View>
          <Text
            numberOfLines={confirmed ? (compact ? 2 : 4) : undefined}
            ellipsizeMode="head"
            className="text-center text-base text-foreground-muted"
          >
            {confirmed
              ? caption.target === target
                ? caption.text
                : ""
              : !target.botId
                ? gt(
                    "On this computer, voice follows the thread you open. Recent messages go to the voice provider. Speech can be sent as chat messages.",
                  )
                : gt(
                    "Live voice shares recent chat context with the voice provider. Your speech may be sent directly to this chat.",
                  )}
          </Text>
        </View>
        <View className="flex-row items-center justify-center gap-5">
          {!confirmed || failed ? (
            <Pressable
              accessibilityRole="button"
              onPress={() => {
                changeLiveCall({ confirmed: true, muted: false });
              }}
              className="h-14 justify-center rounded-full bg-primary px-5 active:opacity-70"
            >
              <Text className="text-base font-goat-medium text-primary-foreground">
                {failed ? gt("Retry") : gt("Start call")}
              </Text>
            </Pressable>
          ) : (
            <>
              <Action
                icon={muted ? IconMicrophoneOff : IconMicrophone}
                label={muted ? gt("Unmute") : gt("Mute")}
                onPress={() => changeLiveCall({ muted: !muted })}
              />
              <Action
                icon={speaker ? IconVolume : IconVolumeOff}
                label={speaker ? gt("Silence replies") : gt("Speak replies")}
                onPress={() => changeLiveCall({ speaker: !speaker })}
              />
            </>
          )}
          <Action danger icon={IconPhoneOff} label={gt("End call")} onPress={endLiveCall} />
        </View>
      </View>
    </GestureDetector>
  );
  return (
    <GestureHandlerRootView pointerEvents="box-none" style={{ position: "absolute", inset: 0 }}>
      {rtc && confirmed && !muted && <LiveRtcMedia peer={rtc} />}
      {expanded ? (
        sheet
      ) : (
        <GestureDetector gesture={drag}>
          <Animated.View
            className="absolute left-0 top-0 rounded-full bg-screen shadow-md"
            style={position}
          >
            <Pressable
              accessibilityRole="button"
              accessibilityLabel={gt("Open live voice")}
              accessibilityValue={{ text: `${target.title}, ${label}` }}
              onPress={expand}
            >
              <Sphere diameter={MINI} level={level} animate={animate} />
              {muted || failed || !confirmed ? (
                <View className="absolute bottom-0 right-0 rounded-full bg-primary p-1">
                  <Text className="text-xs text-primary-foreground">
                    {muted ? gt("Muted") : "!"}
                  </Text>
                </View>
              ) : null}
            </Pressable>
          </Animated.View>
        </GestureDetector>
      )}
    </GestureHandlerRootView>
  );
}
