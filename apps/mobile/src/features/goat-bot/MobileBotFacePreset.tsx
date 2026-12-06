import { COLORS, SHAPES } from "@goat2/bot-face/shapes";
import Svg, { Path } from "react-native-svg";
import { withUniwind } from "uniwind";

const ThemedPath = withUniwind(Path);
export type MobileBotShape = keyof typeof SHAPES;
export function mobileBotShape(value: string | null | undefined): MobileBotShape | null {
  return value && Object.hasOwn(SHAPES, value) ? value as MobileBotShape : null;
}

export function MobileBotFacePreset({ shape, color, size }: {
  readonly shape: MobileBotShape;
  readonly color?: string | null;
  readonly size: number;
}) {
  const art = SHAPES[shape];
  return (
    <Svg width={size} height={size} viewBox="0 0 40 40">
      <Path d={art.body} fill={color ?? COLORS.zinc.hex} />
      {art.eyes.map((eye, index) => (
        <ThemedPath key={index} d={`M ${Number(eye.x) + 1.6} ${eye.y} a 1.6 1.6 0 0 1 1.6 1.6 v 3.4 a 1.6 1.6 0 0 1 -3.2 0 v -3.4 a 1.6 1.6 0 0 1 1.6 -1.6 z`} colorClassName="accent-screen" fill="currentColor" />
      ))}
    </Svg>
  );
}
