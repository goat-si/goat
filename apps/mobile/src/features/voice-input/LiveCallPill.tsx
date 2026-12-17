import { Pressable, Text, useWindowDimensions, View } from "react-native";
import { Gesture, GestureDetector } from "react-native-gesture-handler";
import { useReanimatedKeyboardAnimation } from "react-native-keyboard-controller";
import Animated, {
  cancelAnimation,
  useAnimatedStyle,
  useReducedMotion,
  useSharedValue,
  withSpring,
  type SharedValue,
} from "react-native-reanimated";
import { useSafeAreaInsets } from "react-native-safe-area-context";
import { useSafeGT } from "../../i18n/safeGT";
import { deriveLivePillFrame } from "../../lib/adaptive-viewport";
import { useAdaptiveViewport, useWindowDetailFrame } from "../../native/adaptive-layout-context";
import { LiveGlyph, LivePresenceOrb, type LiveVisualState } from "./LivePresenceOrb";

const HEIGHT = 48;
const GAP = 12;
// Room kept for the navigation header above and the composer below.
const HEADER = 52;
const COMPOSER = 64;

function bound(value: number) {
  "worklet";
  return Math.max(0, Math.min(value, 1));
}

/**
 * The collapsed call: a capsule under the navigation header with the state in words and working
 * Mute and End, so threads stay usable while talking. It can be dragged to rest above the
 * composer. Tapping it opens the sheet. On a split window it sits in the middle of the selected
 * detail, never on the list/detail seam or across a fold.
 */
export function LiveCallPill(props: {
  readonly title: string;
  readonly state: LiveVisualState;
  readonly label: string;
  readonly needsYou: boolean;
  readonly muted: boolean;
  readonly canMute: boolean;
  readonly level: SharedValue<number>;
  readonly animate: boolean;
  readonly onExpand: () => void;
  readonly onMute: () => void;
  readonly onEnd: () => void;
}) {
  const gt = useSafeGT();
  const insets = useSafeAreaInsets();
  const { width, height } = useWindowDimensions();
  const keyboard = useReanimatedKeyboardAnimation();
  const reduced = useReducedMotion();
  const y = useSharedValue(0);
  const startY = useSharedValue(0);
  const viewport = useAdaptiveViewport();
  const detail = useWindowDetailFrame();
  const frame = viewport ? deriveLivePillFrame({ viewport, detail }) : null;
  const pill = frame ? frame.width : Math.min(340, width - insets.left - insets.right - 32);
  const left = frame ? frame.left : (width - pill) / 2;
  // Beside a horizontal fold the pill stays in the half the detail uses.
  const top = Math.max(insets.top, frame?.regionTop ?? 0) + HEADER;
  const floor = frame && frame.regionBottom < height - insets.bottom ? frame.regionBottom + insets.bottom : height;
  const low = floor - HEIGHT - GAP - COMPOSER;
  const bottom = insets.bottom;
  const keyboardHeight = keyboard.height;
  const position = useAnimatedStyle(() => ({
    transform: [
      {
        translateY:
          top +
          bound(y.get()) * Math.max(0, low - Math.max(bottom, -keyboardHeight.get()) - top),
      },
    ],
  }));
  // oxlint-disable-next-line react/capitalized-calls -- Gesture Handler builder.
  const drag = Gesture.Pan()
    .minDistance(5)
    .onStart(() => {
      cancelAnimation(y);
      startY.set(y.get());
    })
    .onUpdate((event) => {
      y.set(
        bound(
          startY.get() +
            event.translationY /
              Math.max(1, low - Math.max(bottom, -keyboardHeight.get()) - top),
        ),
      );
    })
    .onEnd(() => {
      const rest = Math.round(y.get());
      y.set(reduced ? rest : withSpring(rest, { damping: 22, stiffness: 280, overshootClamping: true }));
    });
  return (
    <GestureDetector gesture={drag}>
      <Animated.View
        className="absolute top-0 h-12 flex-row items-center rounded-full border border-border bg-card pl-2 pr-1 shadow-md"
        style={[{ left, width: pill }, position]}
      >
        <Pressable
          accessibilityRole="button"
          accessibilityLabel={gt("Open live voice")}
          accessibilityValue={{ text: props.title + ", " + props.label }}
          onPress={props.onExpand}
          className="h-12 min-w-0 flex-1 flex-row items-center gap-2 active:opacity-70"
        >
          <LivePresenceOrb size={32} state={props.state} level={props.level} animate={props.animate} />
          {props.needsYou ? <View className="size-1.5 rounded-full bg-attention" /> : null}
          <Text numberOfLines={1} className="min-w-0 flex-1 text-sm font-goat-medium text-foreground">
            {props.label}
          </Text>
        </Pressable>
        {props.canMute ? (
          <Pressable
            accessibilityRole="button"
            accessibilityLabel={props.muted ? gt("Unmute") : gt("Mute")}
            onPress={props.onMute}
            className="size-11 items-center justify-center rounded-full active:opacity-70"
          >
            <LiveGlyph name={props.muted ? "micOff" : "mic"} size={20} />
          </Pressable>
        ) : null}
        <Pressable
          accessibilityRole="button"
          accessibilityLabel={gt("End call")}
          onPress={props.onEnd}
          className="size-11 items-center justify-center active:opacity-70"
        >
          <View className="size-9 items-center justify-center rounded-full bg-primary">
            <LiveGlyph name="end" size={18} tone="--color-primary-foreground" />
          </View>
        </Pressable>
      </Animated.View>
    </GestureDetector>
  );
}
