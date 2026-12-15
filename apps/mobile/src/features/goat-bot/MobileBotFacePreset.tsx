import { COLORS, SHAPES } from "@goat2/bot-face/shapes";
import {
  GOAT_BOT_HEAD_SLEEP_MARK_PATH,
  GOAT_BOT_HEAD_SLEEP_MARK_STROKE_WIDTH,
  GOAT_BOT_HEAD_STROKE_WIDTH,
  type FaceMotion,
  type GoatBotFaceState,
} from "@goat2/client-runtime/goatBot";
import { useEffect } from "react";
import { Animated as NativeAnimated, Easing, StyleSheet, View, useAnimatedValue } from "react-native";
import Svg, { Path } from "react-native-svg";
import { withUniwind } from "uniwind";

const ThemedPath = withUniwind(Path);
export type MobileBotShape = keyof typeof SHAPES;
export function mobileBotShape(value: string | null | undefined): MobileBotShape | null {
  return value && Object.hasOwn(SHAPES, value) ? (value as MobileBotShape) : null;
}

const FACE_UNITS = 20;
const STILL_FRAMES = [
  { at: 0, x: 0, y: 0, scaleY: 1 },
  { at: 1, x: 0, y: 0, scaleY: 1 },
] as const;
const STILL_BODY_FRAMES = [
  { at: 0, tx: 0, ty: 0, rotateDeg: 0, scaleX: 1, scaleY: 1 },
  { at: 1, tx: 0, ty: 0, rotateDeg: 0, scaleX: 1, scaleY: 1 },
] as const;

const n = (v: number) => Number(v.toFixed(2));
const arc = (cx: number, cy: number, half: number, bend: number) =>
  `M ${n(cx - half)} ${n(cy)} Q ${n(cx)} ${n(cy + bend)} ${n(cx + half)} ${n(cy)}`;

export function memberStateEyes(shape: MobileBotShape, state: GoatBotFaceState) {
  const [left, right] = SHAPES[shape].eyes;
  const lx = Number(left.x) + 1.6;
  const rx = Number(right.x) + 1.6;
  const ey = Number(left.y) + 3.3;
  const cx = (lx + rx) / 2;
  const pill = (x: number, y: number, w: number, h: number) => {
    const r = w / 2;
    const span = Math.max(0, h - w);
    return `M ${n(x - r)} ${n(y - span / 2)} a ${r} ${r} 0 0 1 ${w} 0 v ${n(span)} a ${r} ${r} 0 0 1 ${-w} 0 z`;
  };
  switch (state) {
    case "reading":
      return {
        eyes: `${pill(lx, ey + 1.2, 3.0, 5.4)} ${pill(rx, ey + 1.2, 3.0, 5.4)}`,
        strokes: "",
        accent: `M ${n(cx - 2.1)} ${n(ey + 7.6)} H ${n(cx + 2.1)}`,
        sleepMark: false,
      };
    case "working":
      return {
        eyes: `${pill(lx, ey + 0.6, 3.2, 4.0)} ${pill(rx, ey + 0.6, 3.2, 4.0)}`,
        strokes: "",
        accent: arc(cx, ey + 7.0, 2.0, 1.1),
        sleepMark: false,
      };
    case "waiting":
      return {
        eyes: pill(rx, ey, 3.2, 6.6),
        strokes: arc(lx, ey + 1.1, 2.6, -3.4),
        accent: arc(cx, ey + 6.6, 2.3, 1.8),
        sleepMark: false,
      };
    case "failed":
      return {
        eyes: "",
        strokes: `M ${n(lx + 2.2)} ${n(ey - 0.6)} L ${n(lx - 2.2)} ${n(ey + 1.5)} M ${n(rx - 2.2)} ${n(ey - 0.6)} L ${n(rx + 2.2)} ${n(ey + 1.5)}`,
        accent: arc(cx, ey + 7.8, 2.3, -1.7),
        sleepMark: false,
      };
    case "finished":
      return {
        eyes: "",
        strokes: `${arc(lx, ey + 1.6, 2.6, -4.4)} ${arc(rx, ey + 1.6, 2.6, -4.4)}`,
        accent: arc(cx, ey + 6.2, 3.0, 2.8),
        sleepMark: false,
      };
    case "sleeping":
      return {
        eyes: "",
        strokes: `M ${n(lx - 2.4)} ${n(ey + 0.8)} H ${n(lx + 2.4)} M ${n(rx - 2.4)} ${n(ey + 0.8)} H ${n(rx + 2.4)}`,
        accent: "",
        sleepMark: true,
      };
    default:
      return {
        eyes: `${pill(lx, ey, 3.2, 6.6)} ${pill(rx, ey, 3.2, 6.6)}`,
        strokes: "",
        accent: "",
        sleepMark: false,
      };
  }
}

interface PresetLayerProps {
  readonly bodyPath: string;
  readonly fillColor: string;
  readonly size: number;
  readonly eyesArt: ReturnType<typeof memberStateEyes>;
}

function PresetBodySvg({ bodyPath, fillColor, size, eyesArt }: PresetLayerProps) {
  return (
    <Svg style={StyleSheet.absoluteFill} width={size} height={size} viewBox="0 0 40 40">
      <Path d={bodyPath} fill={fillColor} />
      {eyesArt.sleepMark ? (
        <Path
          d={GOAT_BOT_HEAD_SLEEP_MARK_PATH}
          transform="translate(-4 0) scale(2)"
          fill="none"
          stroke={fillColor}
          strokeWidth={GOAT_BOT_HEAD_SLEEP_MARK_STROKE_WIDTH}
          strokeLinecap="round"
          strokeLinejoin="round"
        />
      ) : null}
    </Svg>
  );
}

function PresetEyesSvg({ size, eyesArt }: Pick<PresetLayerProps, "size" | "eyesArt">) {
  return (
    <Svg width={size} height={size} viewBox="0 0 40 40">
      {eyesArt.eyes ? (
        <ThemedPath d={eyesArt.eyes} colorClassName="accent-screen" fill="currentColor" />
      ) : null}
      {eyesArt.strokes ? (
        <ThemedPath
          d={eyesArt.strokes}
          colorClassName="accent-screen"
          fill="none"
          stroke="currentColor"
          strokeWidth={GOAT_BOT_HEAD_STROKE_WIDTH * 1.9}
          strokeLinecap="round"
          strokeLinejoin="round"
        />
      ) : null}
      {eyesArt.accent ? (
        <ThemedPath
          d={eyesArt.accent}
          colorClassName="accent-screen"
          fill="none"
          stroke="currentColor"
          strokeWidth={1.8}
          strokeLinecap="round"
        />
      ) : null}
    </Svg>
  );
}

function AnimatedMobileBotFacePreset({
  bodyPath,
  fillColor,
  size,
  eyesArt,
  motion,
}: PresetLayerProps & { readonly motion: FaceMotion }) {
  const progress = useAnimatedValue(0);
  // oxlint-disable-next-line goat/react-effect-budget -- drives native-driver eye + body loop while active
  useEffect(() => {
    progress.setValue(0);
    const loop = NativeAnimated.loop(
      NativeAnimated.timing(progress, {
        toValue: 1,
        duration: motion.cycleMs,
        easing: Easing.linear,
        useNativeDriver: true,
      }),
    );
    loop.start();
    return () => loop.stop();
  }, [motion, progress]);

  const frames = motion.frames.length >= 2 ? motion.frames : STILL_FRAMES;
  const inputRange = frames.map((frame) => frame.at);
  const translateX = progress.interpolate({
    inputRange,
    outputRange: frames.map((frame) => (frame.x * size) / FACE_UNITS),
  });
  const translateY = progress.interpolate({
    inputRange,
    outputRange: frames.map((frame) => ((frame.y ?? 0) * size) / FACE_UNITS),
  });
  const scaleY = progress.interpolate({
    inputRange,
    outputRange: frames.map((frame) => frame.scaleY),
  });

  const bodyFrames = motion.bodyFrames && motion.bodyFrames.length >= 2 ? motion.bodyFrames : STILL_BODY_FRAMES;
  const bodyInput = bodyFrames.map((frame) => frame.at);
  const bodyTx = progress.interpolate({
    inputRange: bodyInput,
    outputRange: bodyFrames.map((frame) => (frame.tx * size) / FACE_UNITS),
  });
  const bodyTy = progress.interpolate({
    inputRange: bodyInput,
    outputRange: bodyFrames.map((frame) => (frame.ty * size) / FACE_UNITS),
  });
  const bodyRotate = progress.interpolate({
    inputRange: bodyInput,
    outputRange: bodyFrames.map((frame) => `${frame.rotateDeg}deg`),
  });
  const bodyScaleX = progress.interpolate({
    inputRange: bodyInput,
    outputRange: bodyFrames.map((frame) => frame.scaleX),
  });
  const bodyScaleY = progress.interpolate({
    inputRange: bodyInput,
    outputRange: bodyFrames.map((frame) => frame.scaleY),
  });

  return (
    <View style={{ width: size, height: size }}>
      <NativeAnimated.View
        pointerEvents="none"
        style={[
          StyleSheet.absoluteFill,
          motion.bodyFrames
            ? {
                transform: [
                  { translateX: bodyTx },
                  { translateY: bodyTy },
                  { rotate: bodyRotate },
                  { scaleX: bodyScaleX },
                  { scaleY: bodyScaleY },
                ],
              }
            : undefined,
        ]}
      >
        <PresetBodySvg bodyPath={bodyPath} fillColor={fillColor} size={size} eyesArt={eyesArt} />
        <NativeAnimated.View
          pointerEvents="none"
          style={[StyleSheet.absoluteFill, { transform: [{ translateX }, { translateY }, { scaleY }] }]}
        >
          <PresetEyesSvg size={size} eyesArt={eyesArt} />
        </NativeAnimated.View>
      </NativeAnimated.View>
    </View>
  );
}

export function MobileBotFacePreset({
  shape,
  color,
  size,
  state = "idle",
  motion = null,
}: {
  readonly shape: MobileBotShape;
  readonly color?: string | null;
  readonly size: number;
  readonly state?: GoatBotFaceState;
  readonly motion?: FaceMotion | null;
}) {
  const art = SHAPES[shape];
  const eyesArt = memberStateEyes(shape, state);
  const fillColor = color ?? COLORS.zinc.hex;
  if (motion !== null) {
    return (
      <AnimatedMobileBotFacePreset
        bodyPath={art.body}
        fillColor={fillColor}
        size={size}
        eyesArt={eyesArt}
        motion={motion}
      />
    );
  }
  return (
    <Svg width={size} height={size} viewBox="0 0 40 40">
      <Path d={art.body} fill={fillColor} />
      {eyesArt.sleepMark ? (
        <Path
          d={GOAT_BOT_HEAD_SLEEP_MARK_PATH}
          transform="translate(-4 0) scale(2)"
          fill="none"
          stroke={fillColor}
          strokeWidth={GOAT_BOT_HEAD_SLEEP_MARK_STROKE_WIDTH}
          strokeLinecap="round"
          strokeLinejoin="round"
        />
      ) : null}
      {eyesArt.eyes ? (
        <ThemedPath d={eyesArt.eyes} colorClassName="accent-screen" fill="currentColor" />
      ) : null}
      {eyesArt.strokes ? (
        <ThemedPath
          d={eyesArt.strokes}
          colorClassName="accent-screen"
          fill="none"
          stroke="currentColor"
          strokeWidth={GOAT_BOT_HEAD_STROKE_WIDTH * 1.9}
          strokeLinecap="round"
          strokeLinejoin="round"
        />
      ) : null}
      {eyesArt.accent ? (
        <ThemedPath
          d={eyesArt.accent}
          colorClassName="accent-screen"
          fill="none"
          stroke="currentColor"
          strokeWidth={1.8}
          strokeLinecap="round"
        />
      ) : null}
    </Svg>
  );
}
