import { botBodyFrames } from "@goat2/bot-face/motion";
import type { FaceMotion, GoatBotFaceState } from "@goat/client-runtime/goatBot";
import { useEffect, type ReactNode } from "react";
import { Animated as NativeAnimated, Easing, StyleSheet, useAnimatedValue } from "react-native";

/** The head spans 20 grid units of its viewBox. */
const FACE_UNITS = 20;
const STILL_FRAMES = [
  { at: 0, x: 0, scaleY: 1 },
  { at: 1, x: 0, scaleY: 1 },
] as const;

/** One native clock keeps the head's follow-through in phase with its eyes. */
export function MobileFaceLayers({
  body,
  eyes,
  origin,
  motion,
  size,
  state,
}: {
  body: ReactNode;
  eyes: ReactNode;
  origin: string;
  motion: FaceMotion | null;
  size: number;
  state: GoatBotFaceState;
}) {
  const progress = useAnimatedValue(0);
  // oxlint-disable-next-line goat/react-effect-budget -- drives the eyes' native-driver loop while this face holds the motion
  useEffect(() => {
    progress.setValue(0);
    if (motion === null) return;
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
  const frames = motion?.frames ?? STILL_FRAMES;
  const inputRange = frames.map((frame) => frame.at);
  const translateX = progress.interpolate({
    inputRange,
    outputRange: frames.map((frame) => (frame.x * size) / FACE_UNITS),
  });
  const scaleY = progress.interpolate({
    inputRange,
    outputRange: frames.map((frame) => frame.scaleY),
  });
  const poses = botBodyFrames(state);
  const bodyRange = poses.map((pose) => pose.at);
  const transform = motion
    ? [
        {
          translateY: progress.interpolate({
            inputRange: bodyRange,
            outputRange: poses.map((p) => p.lift * size),
          }),
        },
        {
          rotate: progress.interpolate({
            inputRange: bodyRange,
            outputRange: poses.map((p) => `${p.tilt}deg`),
          }),
        },
        {
          scaleY: progress.interpolate({
            inputRange: bodyRange,
            outputRange: poses.map((p) => p.height),
          }),
        },
        {
          scaleX: progress.interpolate({
            inputRange: bodyRange,
            outputRange: poses.map((p) => 1 / p.height),
          }),
        },
      ]
    : undefined;
  return (
    <NativeAnimated.View style={{ width: size, height: size, transform }}>
      {body}
      <NativeAnimated.View
        pointerEvents="none"
        style={[
          StyleSheet.absoluteFill,
          { transformOrigin: origin, transform: [{ translateX }, { scaleY }] },
        ]}
      >
        {eyes}
      </NativeAnimated.View>
    </NativeAnimated.View>
  );
}
