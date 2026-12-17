import type { ColorValue } from "react-native";
import Svg, { Circle, Path } from "react-native-svg";

import type { WorkLogMicroGlyphKind } from "./thread-work-log-icons";

/**
 * Recessed Precision 6-kind work-log micro-glyphs (DESIGN.md §1.2.2, INV-09):
 * 14×14 viewBox, 1.5px stroke, currentColor monochrome — zero `⌘`, zero brain, zero squished horn.
 * - `command`: `›_` prompt + cursor
 * - `thought`: calm outer ring + center dot
 * - `fanout`: branching delegation tree
 * - `file`: clean folded document outline
 * - `diff`: `±` plus-minus diff glyph
 * - `search`: minimal magnifying lens
 */
export function WorkLogMicroGlyph(props: {
  readonly kind: WorkLogMicroGlyphKind;
  readonly color: ColorValue;
  readonly opacity?: number | undefined;
  readonly size?: number;
}) {
  const size = props.size ?? 14;
  const strokeColor = props.color;

  return (
    <Svg
      testID={`work-log-glyph-${props.kind}`}
      width={size}
      height={size}
      viewBox="0 0 14 14"
      fill="none"
      opacity={props.opacity}
    >
      {props.kind === "command" ? (
        <>
          <Path
            d="M2.75 4.25 L6 7 L2.75 9.75"
            stroke={strokeColor}
            strokeWidth={1.5}
            strokeLinecap="round"
            strokeLinejoin="round"
          />
          <Path
            d="M7.25 10.25 H11.25"
            stroke={strokeColor}
            strokeWidth={1.5}
            strokeLinecap="round"
          />
        </>
      ) : props.kind === "thought" ? (
        <>
          <Circle
            cx="7"
            cy="7"
            r="4.5"
            stroke={strokeColor}
            strokeWidth={1.5}
            fill="none"
          />
          <Circle cx="7" cy="7" r="1.45" fill={strokeColor} />
        </>
      ) : props.kind === "fanout" ? (
        <>
          <Circle cx="3.25" cy="7" r="1.35" stroke={strokeColor} strokeWidth={1.5} fill="none" />
          <Circle cx="10.75" cy="3.75" r="1.35" stroke={strokeColor} strokeWidth={1.5} fill="none" />
          <Circle cx="10.75" cy="10.25" r="1.35" stroke={strokeColor} strokeWidth={1.5} fill="none" />
          <Path
            d="M4.6 6.4 L9.4 4.3 M4.6 7.6 L9.4 9.7"
            stroke={strokeColor}
            strokeWidth={1.5}
            strokeLinecap="round"
          />
        </>
      ) : props.kind === "file" ? (
        <>
          <Path
            d="M4 2.25 H8.25 L10.75 4.75 V11.75 H4 Z"
            stroke={strokeColor}
            strokeWidth={1.5}
            strokeLinecap="round"
            strokeLinejoin="round"
          />
          <Path
            d="M8.25 2.25 V4.75 H10.75"
            stroke={strokeColor}
            strokeWidth={1.5}
            strokeLinecap="round"
            strokeLinejoin="round"
          />
        </>
      ) : props.kind === "diff" ? (
        <>
          <Path
            d="M7 2.75 V8.25 M4.25 5.5 H9.75"
            stroke={strokeColor}
            strokeWidth={1.5}
            strokeLinecap="round"
          />
          <Path
            d="M4.25 11 H9.75"
            stroke={strokeColor}
            strokeWidth={1.5}
            strokeLinecap="round"
          />
        </>
      ) : (
        <>
          <Circle cx="6.25" cy="6.25" r="3.6" stroke={strokeColor} strokeWidth={1.5} fill="none" />
          <Path
            d="M9 9 L11.5 11.5"
            stroke={strokeColor}
            strokeWidth={1.5}
            strokeLinecap="round"
          />
        </>
      )}
    </Svg>
  );
}
