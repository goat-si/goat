import IconAlertCircle from "@tabler/icons-react-native/IconAlertCircle";
import IconBan from "@tabler/icons-react-native/IconBan";
import IconBook from "@tabler/icons-react-native/IconBook";
import IconCheck from "@tabler/icons-react-native/IconCheck";
import IconChevronDown from "@tabler/icons-react-native/IconChevronDown";
import IconChevronRight from "@tabler/icons-react-native/IconChevronRight";
import IconDots from "@tabler/icons-react-native/IconDots";
import IconFileText from "@tabler/icons-react-native/IconFileText";
import IconGitBranch from "@tabler/icons-react-native/IconGitBranch";
import IconKeyboard from "@tabler/icons-react-native/IconKeyboard";
import IconMicrophone from "@tabler/icons-react-native/IconMicrophone";
import IconMicrophoneOff from "@tabler/icons-react-native/IconMicrophoneOff";
import IconPhoneOff from "@tabler/icons-react-native/IconPhoneOff";
import IconPlayerStopFilled from "@tabler/icons-react-native/IconPlayerStopFilled";
import IconPlug from "@tabler/icons-react-native/IconPlug";
import IconPointer from "@tabler/icons-react-native/IconPointer";
import IconSearch from "@tabler/icons-react-native/IconSearch";
import IconSend from "@tabler/icons-react-native/IconSend";
import IconTool from "@tabler/icons-react-native/IconTool";
import IconVolume from "@tabler/icons-react-native/IconVolume";
import IconVolumeOff from "@tabler/icons-react-native/IconVolumeOff";
import IconWorld from "@tabler/icons-react-native/IconWorld";
import { useEffect } from "react";
import { View } from "react-native";
import Animated, {
  cancelAnimation,
  Easing,
  useAnimatedStyle,
  useSharedValue,
  withRepeat,
  withTiming,
  type SharedValue,
} from "react-native-reanimated";
import Svg, { Circle, Path } from "react-native-svg";
import { useSafeGT } from "../../i18n/safeGT";
import type { MobileThemeVariable } from "../../lib/mobileTheme";
import { useUniwindTheme } from "../../lib/useUniwindTheme";
import type { LiveCall } from "../../state/liveCall";

const GLYPHS = {
  alert: IconAlertCircle,
  ban: IconBan,
  book: IconBook,
  check: IconCheck,
  down: IconChevronDown,
  right: IconChevronRight,
  dots: IconDots,
  file: IconFileText,
  branch: IconGitBranch,
  keyboard: IconKeyboard,
  mic: IconMicrophone,
  micOff: IconMicrophoneOff,
  end: IconPhoneOff,
  stop: IconPlayerStopFilled,
  plug: IconPlug,
  pointer: IconPointer,
  search: IconSearch,
  send: IconSend,
  tool: IconTool,
  volume: IconVolume,
  volumeOff: IconVolumeOff,
  world: IconWorld,
};
export type LiveGlyphName = keyof typeof GLYPHS;

/** The one stroke set of the Live surface: 1.75 pt, ink from the theme. */
export function LiveGlyph(props: {
  readonly name: LiveGlyphName;
  readonly size?: number;
  readonly tone?: MobileThemeVariable;
}) {
  const theme = useUniwindTheme();
  const Icon = GLYPHS[props.name];
  return (
    <Icon size={props.size ?? 20} strokeWidth={1.75} color={theme[props.tone ?? "--color-foreground"]} />
  );
}

/** What the person sees, highest precedence first. A presentation of the call, not a new state. */
export type LiveVisualState =
  | "error"
  | "consent"
  | "connecting"
  | "reconnecting"
  | "muted"
  | "user"
  | "interrupted"
  | "speaking"
  | "working"
  | "thinking"
  | "listening";

export function liveVisualState(call: LiveCall, runningWork: number): LiveVisualState {
  if (!call.confirmed) return call.errorCause ? "error" : call.opening ? "connecting" : "consent";
  const phase = call.phase ?? "connecting";
  if (phase === "connecting" || phase === "reconnecting") return phase;
  if (call.muted) return "muted";
  if (phase === "user" || phase === "interrupted" || phase === "speaking") return phase;
  if (runningWork > 0 || phase === "working") return "working";
  return phase === "thinking" ? "thinking" : "listening";
}

/** Glyph plus words: a state is never told by color alone. */
export function useLiveStatus(state: LiveVisualState, needsYou: boolean) {
  const gt = useSafeGT();
  const glyph: LiveGlyphName =
    state === "error"
      ? "alert"
      : state === "muted"
        ? "micOff"
        : state === "speaking"
          ? "volume"
          : state === "user" || state === "listening" || state === "interrupted"
            ? "mic"
            : "dots";
  if (needsYou && state !== "error" && state !== "consent")
    return { glyph, label: gt("Waiting for your OK") };
  switch (state) {
    case "error":
      return { glyph, label: gt("Couldn't start the call.") };
    case "consent":
      return { glyph, label: gt("Start live voice") };
    case "connecting":
      return { glyph, label: gt("Connecting…") };
    case "reconnecting":
      return { glyph, label: gt("Reconnecting…") };
    case "muted":
      return { glyph, label: gt("Muted") };
    case "user":
      return { glyph, label: gt("Hearing you") };
    case "interrupted":
      return { glyph, label: gt("Stopped. Go ahead.") };
    case "speaking":
      return { glyph, label: gt("Speaking") };
    case "working":
      return { glyph, label: gt("Working…") };
    case "thinking":
      return { glyph, label: gt("Thinking…") };
    default:
      return { glyph, label: gt("Listening") };
  }
}

const RING = new Set<LiveVisualState>(["connecting", "reconnecting", "thinking", "working"]);
const FOLLOWS = new Set<LiveVisualState>(["user", "speaking"]);

/**
 * One ink disc. It moves only to report something: scale follows audio while someone speaks, a
 * thin ring turns while the call waits on the network or on work. In silence it is still.
 */
export function LivePresenceOrb(props: {
  readonly size: number;
  readonly state: LiveVisualState;
  readonly level: SharedValue<number>;
  /** False while the app settles after resume or the person asked for reduced motion. */
  readonly animate: boolean;
}) {
  const { size, state, level, animate } = props;
  const theme = useUniwindTheme();
  const turn = useSharedValue(0);
  const ring = animate && RING.has(state);
  const follows = animate && FOLLOWS.has(state);
  // The repeat runs on the UI thread; stop it as soon as the state no longer needs it.
  useEffect(() => {
    if (!ring) {
      turn.set(0);
      return;
    }
    turn.set(withRepeat(withTiming(1, { duration: 1200, easing: Easing.linear }), -1, false));
    return () => cancelAnimation(turn);
  }, [ring, turn]);
  const disc = useAnimatedStyle(() => ({
    transform: [{ scale: follows ? 0.92 + 0.16 * level.get() : 1 }],
  }));
  const spin = useAnimatedStyle(() => ({ transform: [{ rotate: turn.get() * 360 + "deg" }] }));
  const ink = theme["--color-primary"];
  const light = theme["--color-primary-foreground"];
  const glyph: LiveGlyphName | null =
    state === "muted" ? "micOff" : state === "error" ? "alert" : null;
  return (
    <View
      pointerEvents="none"
      style={{ width: size, height: size, opacity: state === "muted" ? 0.5 : 1 }}
      className="items-center justify-center"
    >
      <Animated.View style={disc}>
        <Svg width={size} height={size} viewBox="0 0 100 100">
          <Circle cx="50" cy="50" r="42" fill={ink} />
          <Path
            d="M14 49C15 26 40 9 61 17C79 24 84 42 72 49C52 62 31 32 14 49Z"
            fill={light}
            opacity={0.2}
          />
          <Path d="M15 54C34 29 57 72 85 48C78 78 36 103 15 54Z" fill={light} opacity={0.12} />
        </Svg>
      </Animated.View>
      {ring ? (
        <Animated.View style={[{ position: "absolute", width: size, height: size }, spin]}>
          <Svg width={size} height={size} viewBox="0 0 100 100">
            <Circle
              cx="50"
              cy="50"
              r="48"
              fill="none"
              stroke={ink}
              strokeWidth={2}
              strokeLinecap="round"
              strokeDasharray="70 232"
            />
          </Svg>
        </Animated.View>
      ) : null}
      {glyph && size >= 28 ? (
        <View className="absolute">
          <LiveGlyph name={glyph} size={Math.round(size * 0.42)} tone="--color-primary-foreground" />
        </View>
      ) : null}
    </View>
  );
}
