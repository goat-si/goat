import { COLORS, SHAPES } from "@goat2/bot-face/shapes";
import type { FaceMotion, GoatBotFaceState } from "@goat/client-runtime/goatBot";
import { MobileFaceLayers } from "./MobileFaceLayers";
import Svg, { Path } from "react-native-svg";
import { withUniwind } from "uniwind";

const ThemedPath = withUniwind(Path);
export type MobileBotShape = keyof typeof SHAPES;
export function mobileBotShape(value: string | null | undefined): MobileBotShape | null {
  return value && Object.hasOwn(SHAPES, value) ? (value as MobileBotShape) : null;
}

export function MobileBotFacePreset({
  shape,
  color,
  size,
  motion = null,
  state = "idle",
}: {
  readonly shape: MobileBotShape;
  readonly color?: string | null;
  readonly size: number;
  readonly state?: GoatBotFaceState;
  readonly motion?: FaceMotion | null;
}) {
  const art = SHAPES[shape];
  const body = <Path d={art.body} fill={color ?? COLORS.zinc.hex} />;
  const eyes = art.eyes.map((eye, index) => (
    <ThemedPath
      key={index}
      d={`M ${Number(eye.x) + 1.6} ${eye.y} a 1.6 1.6 0 0 1 1.6 1.6 v 3.4 a 1.6 1.6 0 0 1 -3.2 0 v -3.4 a 1.6 1.6 0 0 1 1.6 -1.6 z`}
      colorClassName="accent-screen"
      fill="currentColor"
    />
  ));
  if (!motion) {
    return (
      <Svg width={size} height={size} viewBox="0 0 40 40">
        {body}
        {eyes}
      </Svg>
    );
  }
  const eyeLine = Number(art.eyes[0].y) + 3.3;
  return (
    <MobileFaceLayers
      size={size}
      state={state}
      motion={motion}
      origin={`50% ${eyeLine * 2.5}%`}
      body={
        <Svg width={size} height={size} viewBox="0 0 40 40">
          {body}
        </Svg>
      }
      eyes={
        <Svg width={size} height={size} viewBox="0 0 40 40">
          {eyes}
        </Svg>
      }
    />
  );
}
