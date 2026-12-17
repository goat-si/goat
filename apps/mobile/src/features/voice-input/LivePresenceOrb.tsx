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
import { useEffect, useId } from "react";
import { View } from "react-native";
import Animated, {
  cancelAnimation,
  Easing,
  useAnimatedStyle,
  useSharedValue,
  withRepeat,
  withSpring,
  withTiming,
  type SharedValue,
} from "react-native-reanimated";
import Svg, { Circle, Defs, LinearGradient, Path, RadialGradient, Stop } from "react-native-svg";
import { useSafeGT } from "../../i18n/safeGT";
import {
  isDarkThemeColor,
  VELVET_SPHERE_MATERIAL,
  type MobileThemeVariable,
} from "../../lib/mobileTheme";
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

const ORBITAL_SWEEP_STATES = new Set<LiveVisualState>([
  "connecting",
  "reconnecting",
  "thinking",
  "working",
]);
const DIMMED_STATES = new Set<LiveVisualState>(["muted", "reconnecting"]);
const RECESSED_STATES = new Set<LiveVisualState>([
  "connecting",
  "reconnecting",
  "thinking",
  "working",
]);
const ACOUSTIC_BAR_MULTIPLIERS = [0.58, 1, 0.82, 0.52] as const;

function AcousticBar(props: {
  readonly index: number;
  readonly multiplier: number;
  readonly size: number;
  readonly color: string;
  readonly level: SharedValue<number>;
  readonly speakPhase: SharedValue<number>;
  readonly animate: boolean;
}) {
  const { index, multiplier, size, color, level, speakPhase, animate } = props;
  const barWidth = Math.max(2, Math.round(size * 0.055));
  const maxHeight = Math.max(8, Math.round(size * 0.34));
  const minHeight = Math.max(3, Math.round(size * 0.1));
  const barStyle = useAnimatedStyle(() => {
    const micEnergy = animate ? Math.min(1, Math.max(0, level.get())) : 0.35;
    // Assistant playback may occur while local mic RMS is silent; combine an organic harmonic
    // wave driven by `speakPhase` with any live meter energy so bars animate smoothly on speech.
    const phase = animate ? speakPhase.get() : 0;
    const wave = animate
      ? 0.36 + 0.54 * (0.5 + 0.5 * Math.sin((phase * 2 + index * 0.35) * Math.PI))
      : 0.45;
    const energy = Math.max(micEnergy, wave);
    const scaleY = Math.max(minHeight / maxHeight, Math.min(1, energy * multiplier));
    return {
      transform: [{ scaleY }],
    };
  });
  return (
    <Animated.View
      style={[
        {
          width: barWidth,
          height: maxHeight,
          borderRadius: barWidth / 2,
          backgroundColor: color,
        },
        barStyle,
      ]}
    />
  );
}

/**
 * Sculpted Velvet Acoustic Sphere matching GOAT Bot's obsidian (Light) / porcelain (Dark) material
 * across all 11 mobile Live states (docs/MOTION.md §3). Every repeat loop is strictly state-gated
 * and cancelled on exit, reduced motion, backgrounding, or unmount.
 */
export function LivePresenceOrb(props: {
  readonly size: number;
  readonly state: LiveVisualState;
  readonly level: SharedValue<number>;
  /** False while the app settles after resume or the person asked for reduced motion. */
  readonly animate: boolean;
}) {
  const { size, state, level, animate } = props;
  const idPrefix = useId().replaceAll(":", "");
  const theme = useUniwindTheme();
  const isDark = isDarkThemeColor(theme["--color-screen"] ?? "");
  const material = isDark ? VELVET_SPHERE_MATERIAL.dark : VELVET_SPHERE_MATERIAL.light;

  const turn = useSharedValue(0);
  const breath = useSharedValue(0);
  const speakPhase = useSharedValue(0);
  const interruptScale = useSharedValue(1);

  const orbitalSweep = animate && ORBITAL_SWEEP_STATES.has(state);
  const orbitalDurationMs = state === "reconnecting" ? 2200 : 1400;
  const breathing = animate && state === "listening";
  const userSpeaking = state === "user";
  const assistantSpeaking = state === "speaking";
  const speakingPulse = animate && assistantSpeaking;
  const recessed = RECESSED_STATES.has(state);

  // Transient orbital light sweep: strictly state-gated and cancelled on exit or animate=false.
  useEffect(() => {
    if (!orbitalSweep) {
      turn.set(0);
      return;
    }
    turn.set(
      withRepeat(withTiming(1, { duration: orbitalDurationMs, easing: Easing.linear }), -1, false),
    );
    return () => cancelAnimation(turn);
  }, [orbitalSweep, orbitalDurationMs, turn]);

  // Calm listening breathing core (scale 1 -> 1.035 over 3.4s); stops immediately on exit or reduced motion.
  useEffect(() => {
    if (!breathing) {
      breath.set(0);
      return;
    }
    breath.set(withRepeat(withTiming(1, { duration: 1700, easing: Easing.linear }), -1, true));
    return () => cancelAnimation(breath);
  }, [breathing, breath]);

  // Harmonic speaking phase for assistant playback (local mic RMS is typically silent during playback).
  useEffect(() => {
    if (!speakingPulse) {
      speakPhase.set(0);
      return;
    }
    speakPhase.set(withRepeat(withTiming(1, { duration: 1100, easing: Easing.linear }), -1, false));
    return () => cancelAnimation(speakPhase);
  }, [speakingPulse, speakPhase]);

  // Brief tactile contraction (scale 0.86) on interruption, settling smoothly via damped spring.
  useEffect(() => {
    if (state !== "interrupted" || !animate) {
      interruptScale.set(1);
      return;
    }
    interruptScale.set(0.86);
    interruptScale.set(withSpring(1, { damping: 16, stiffness: 220 }));
    return () => cancelAnimation(interruptScale);
  }, [state, animate, interruptScale]);

  const coreStyle = useAnimatedStyle(() => {
    const energy = animate ? Math.min(1, Math.max(0, level.get())) : 0;
    let scale = 1;
    if (recessed) {
      scale = 0.9;
    } else if (state === "interrupted") {
      scale = interruptScale.get();
    } else if (userSpeaking) {
      scale = 1 + 0.03 * energy;
    } else if (assistantSpeaking) {
      const voicePulse = animate
        ? Math.max(energy, 0.35 + 0.35 * Math.sin(speakPhase.get() * Math.PI * 2))
        : 0;
      scale = 0.98 + 0.055 * voicePulse;
    } else if (breathing) {
      scale = 1 + 0.035 * breath.get();
    }
    return { transform: [{ scale }] };
  });

  const rippleStyle = useAnimatedStyle(() => {
    const energy = animate && userSpeaking ? Math.min(1, Math.max(0, level.get())) : 0;
    return {
      opacity: userSpeaking ? 0.1 + 0.32 * energy : 0,
      transform: [{ scale: 0.96 + 0.22 * energy }],
    };
  });

  const spinStyle = useAnimatedStyle(() => ({
    transform: [{ rotate: turn.get() * 360 + "deg" }],
  }));

  const glyph: LiveGlyphName | null =
    state === "muted" ? "micOff" : state === "error" ? "alert" : null;
  const domeGradientId = `${idPrefix}-orb-dome`;
  const sheenGradientId = `${idPrefix}-orb-sheen`;
  const sweepGradientId = `${idPrefix}-orb-sweep`;
  const showAcousticBars = assistantSpeaking && size >= 28;
  const coreOpacity = state === "muted" ? 0.56 : state === "reconnecting" ? 0.64 : 1;

  return (
    <View
      testID={`live-presence-orb-${state}`}
      pointerEvents="none"
      style={{ width: size, height: size, opacity: DIMMED_STATES.has(state) ? coreOpacity : 1 }}
      className="items-center justify-center"
    >
      {userSpeaking ? (
        <Animated.View
          testID="live-presence-orb-ripple"
          style={[{ position: "absolute", width: size, height: size }, rippleStyle]}
        >
          <Svg width={size} height={size} viewBox="0 0 100 100">
            <Circle
              cx="50"
              cy="50"
              r="47"
              fill="none"
              stroke={material.ripple}
              strokeWidth={1.75}
              opacity={0.42}
            />
            <Circle
              cx="50"
              cy="50"
              r="42"
              fill={material.ripple}
              opacity={0.14}
            />
          </Svg>
        </Animated.View>
      ) : null}
      <Animated.View style={coreStyle}>
        <Svg width={size} height={size} viewBox="0 0 100 100">
          <Defs>
            <RadialGradient id={domeGradientId} cx="34%" cy="26%" r="76%" fx="34%" fy="26%">
              <Stop offset="0%" stopColor={material.velvetHi} />
              <Stop offset="50%" stopColor={material.velvetMid} />
              <Stop offset="100%" stopColor={material.velvetCore} />
            </RadialGradient>
            <RadialGradient id={sheenGradientId} cx="64%" cy="84%" r="54%">
              <Stop offset="0%" stopColor={material.sheen} stopOpacity={material.sheenOpacity} />
              <Stop offset="100%" stopColor={material.sheen} stopOpacity={0} />
            </RadialGradient>
          </Defs>
          <Circle cx="50" cy="50" r="42" fill={`url(#${domeGradientId})`} />
          <Circle cx="50" cy="50" r="42" fill={`url(#${sheenGradientId})`} />
        </Svg>
      </Animated.View>
      {orbitalSweep ? (
        <Animated.View
          testID="live-presence-orb-sweep"
          style={[{ position: "absolute", width: size, height: size }, spinStyle]}
        >
          <Svg width={size} height={size} viewBox="0 0 100 100">
            <Defs>
              <LinearGradient id={sweepGradientId} x1="0%" y1="0%" x2="100%" y2="0%">
                <Stop offset="0%" stopColor={material.rimSweep} stopOpacity={0} />
                <Stop offset="65%" stopColor={material.rimSweep} stopOpacity={0.65} />
                <Stop offset="100%" stopColor={material.rimSweep} stopOpacity={0.95} />
              </LinearGradient>
            </Defs>
            <Path
              d="M 50 13.5 A 36.5 36.5 0 0 1 86.5 50"
              fill="none"
              stroke={`url(#${sweepGradientId})`}
              strokeWidth={2.2}
              strokeLinecap="round"
            />
          </Svg>
        </Animated.View>
      ) : null}
      {showAcousticBars ? (
        <View
          testID="live-presence-orb-bars"
          className="absolute flex-row items-center justify-center"
          style={{ gap: Math.max(2, Math.round(size * 0.045)) }}
        >
          {ACOUSTIC_BAR_MULTIPLIERS.map((multiplier, index) => (
            <AcousticBar
              key={index}
              index={index}
              multiplier={multiplier}
              size={size}
              color={material.eye}
              level={level}
              speakPhase={speakPhase}
              animate={animate}
            />
          ))}
        </View>
      ) : null}
      {glyph && size >= 28 ? (
        <View className="absolute">
          <LiveGlyph name={glyph} size={Math.round(size * 0.42)} tone="--color-primary-foreground" />
        </View>
      ) : null}
    </View>
  );
}
