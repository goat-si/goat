import type { ColorValue } from "react-native";
import Svg, { Circle, Ellipse, Line, Path, Rect } from "react-native-svg";
import { withUniwind } from "uniwind";

const ThemedSvg = withUniwind(Svg);

export type MobileSurfaceUseKind = "browser" | "computer" | "phone";

export interface MobileSurfaceUseIconProps {
  readonly size: number;
  readonly color?: ColorValue;
  readonly colorClassName?: string;
}

/** Architectural studio display with sculpted stand and poised agent cursor (Computer Use). */
export function ComputerUseIcon(props: MobileSurfaceUseIconProps) {
  return (
    <ThemedSvg
      width={props.size}
      height={props.size}
      viewBox="0 0 24 24"
      fill="none"
      color={props.color}
      colorClassName={props.colorClassName}
      accessible={false}
    >
      <Rect
        x={2.25}
        y={3.25}
        width={19.5}
        height={13.25}
        rx={3}
        fill="currentColor"
        fillOpacity={0.09}
        stroke="currentColor"
        strokeWidth={1.75}
        strokeLinejoin="round"
      />
      <Path
        d="M10.1 16.5V18.35C10.1 19.35 9.2 20.15 8 20.25H16C14.8 20.15 13.9 19.35 13.9 18.35V16.5Z"
        fill="currentColor"
      />
      <Line
        x1={7.75}
        y1={20.4}
        x2={16.25}
        y2={20.4}
        stroke="currentColor"
        strokeWidth={1.75}
        strokeLinecap="round"
      />
      <Path
        d="M9.75 6.8L15.1 10.05C15.42 10.25 15.32 10.74 14.95 10.81L12.78 11.22L13.68 12.88C13.85 13.2 13.73 13.6 13.41 13.77C13.09 13.94 12.69 13.82 12.52 13.5L11.62 11.84L10.16 13.26C9.89 13.52 9.45 13.33 9.45 12.96V7.16C9.45 6.82 9.46 6.62 9.75 6.8Z"
        fill="currentColor"
      />
    </ThemedSvg>
  );
}

/** Frameless rounded smartphone with pill speaker, home bar, and touch-tap reticle (Phone Use). */
export function PhoneUseIcon(props: MobileSurfaceUseIconProps) {
  return (
    <ThemedSvg
      width={props.size}
      height={props.size}
      viewBox="0 0 24 24"
      fill="none"
      color={props.color}
      colorClassName={props.colorClassName}
      accessible={false}
    >
      <Rect
        x={5.75}
        y={2.25}
        width={12.5}
        height={19.5}
        rx={3}
        fill="currentColor"
        fillOpacity={0.09}
        stroke="currentColor"
        strokeWidth={1.75}
        strokeLinejoin="round"
      />
      <Line
        x1={10.25}
        y1={5.25}
        x2={13.75}
        y2={5.25}
        stroke="currentColor"
        strokeWidth={1.5}
        strokeLinecap="round"
      />
      <Circle cx={12} cy={12} r={3.1} stroke="currentColor" strokeWidth={1.45} />
      <Circle cx={12} cy={12} r={1.35} fill="currentColor" />
      <Line
        x1={9.75}
        y1={18.75}
        x2={14.25}
        y2={18.75}
        stroke="currentColor"
        strokeWidth={1.5}
        strokeLinecap="round"
      />
    </ThemedSvg>
  );
}

/** Rounded browser window with top chrome dots, address pill, and web globe reticle (Browser Use). */
export function BrowserUseIcon(props: MobileSurfaceUseIconProps) {
  return (
    <ThemedSvg
      width={props.size}
      height={props.size}
      viewBox="0 0 24 24"
      fill="none"
      color={props.color}
      colorClassName={props.colorClassName}
      accessible={false}
    >
      <Rect
        x={2.5}
        y={3.25}
        width={19}
        height={17.5}
        rx={3}
        fill="currentColor"
        fillOpacity={0.09}
        stroke="currentColor"
        strokeWidth={1.75}
        strokeLinejoin="round"
      />
      <Line
        x1={2.5}
        y1={8.25}
        x2={21.5}
        y2={8.25}
        stroke="currentColor"
        strokeWidth={1.65}
      />
      <Circle cx={5.75} cy={5.75} r={0.85} fill="currentColor" />
      <Circle cx={8.35} cy={5.75} r={0.85} fill="currentColor" />
      <Line
        x1={11.25}
        y1={5.75}
        x2={18.25}
        y2={5.75}
        stroke="currentColor"
        strokeWidth={1.5}
        strokeLinecap="round"
      />
      <Circle cx={12} cy={14.4} r={3.75} stroke="currentColor" strokeWidth={1.45} />
      <Ellipse cx={12} cy={14.4} rx={1.65} ry={3.75} stroke="currentColor" strokeWidth={1.3} />
      <Line x1={8.35} y1={14.4} x2={15.65} y2={14.4} stroke="currentColor" strokeWidth={1.3} />
    </ThemedSvg>
  );
}

/** Renders the matching bespoke surface icon for Browser, Computer, or Phone activity on Mobile. */
export function SurfaceUseIcon(
  props: MobileSurfaceUseIconProps & { readonly surface: MobileSurfaceUseKind },
) {
  switch (props.surface) {
    case "browser":
      return <BrowserUseIcon size={props.size} color={props.color} colorClassName={props.colorClassName} />;
    case "computer":
      return <ComputerUseIcon size={props.size} color={props.color} colorClassName={props.colorClassName} />;
    case "phone":
      return <PhoneUseIcon size={props.size} color={props.color} colorClassName={props.colorClassName} />;
  }
}
