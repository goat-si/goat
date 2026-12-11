import {
  GOAT_BOT_HEAD_PATH,
  GOAT_BOT_HEAD_VIEWBOX,
  goatBotHeadArt,
} from "@goat2/client-runtime/goatBot";
import { View } from "react-native";
import Svg, { Path, Rect } from "react-native-svg";
import { withUniwind } from "uniwind";

import { SymbolView } from "../../components/ui/AppSymbol";

const ThemedPath = withUniwind(Path);
const ThemedRect = withUniwind(Rect);

export type WorkspaceBotShape = "goat" | "bean" | "hex" | "squircle" | "cloud" | "shield";

const SHAPE_PATHS: Record<Exclude<WorkspaceBotShape, "goat">, string> = {
  bean: "M4 10 C4 5.6 7 4 10 4 C13 4 16 5.6 16 10 C16 14.4 13 16 10 16 C7 16 4 14.4 4 10 Z",
  hex: "M6 3.5 L14 3.5 L18 10 L14 16.5 L6 16.5 L2 10 Z",
  squircle: "M4 6.5 C4 4.5 5.2 3.5 7.5 3.5 L12.5 3.5 C14.8 3.5 16 4.5 16 6.5 L16 13.5 C16 15.5 14.8 16.5 12.5 16.5 L7.5 16.5 C5.2 16.5 4 15.5 4 13.5 Z",
  cloud: "M5 14.5 C3.1 14.5 2 13.1 2 11.4 C2 10 2.9 8.9 4.2 8.5 C4.5 5.9 6.8 4 9.6 4 C12.4 4 14.7 5.8 15.2 8.3 C16.8 8.6 18 9.9 18 11.5 C18 13.2 16.7 14.5 15 14.5 Z",
  shield: "M4.5 5.5 C4.5 4 5.7 3 7.5 3 L12.5 3 C14.3 3 15.5 4 15.5 5.5 L15.5 11.2 C15.5 14.3 13.1 16.5 10 17 C6.9 16.5 4.5 14.3 4.5 11.2 Z",
};

/**
 * Renders the GOAT head or a member bot face (GOAT 2 Part 9 visual language:
 * every bot wears GOAT eyes on its head/shape, with optional semantic attention dot).
 */
export function WorkspaceBotGlyph(props: {
  readonly shape: WorkspaceBotShape;
  readonly color?: string;
  readonly size: number;
  readonly needsYou?: boolean;
  readonly favorite?: boolean;
}) {
  const { shape, size } = props;
  const art = goatBotHeadArt("idle");
  const dotSize = size >= 48 ? 11 : size >= 28 ? 8 : 6;

  return (
    <View style={{ width: size, height: size, position: "relative" }}>
      {shape === "goat" ? (
        <Svg width={size} height={size} viewBox={GOAT_BOT_HEAD_VIEWBOX}>
          <ThemedPath d={GOAT_BOT_HEAD_PATH} colorClassName="accent-icon" fill="currentColor" />
          {art.eyes !== "" ? (
            <ThemedPath d={art.eyes} colorClassName="accent-screen" fill="currentColor" />
          ) : null}
        </Svg>
      ) : (
        <Svg width={size} height={size} viewBox="0 0 20 20">
          <ThemedPath
            d={SHAPE_PATHS[shape]}
            colorClassName="accent-icon-muted"
            fill="currentColor"
          />
          <ThemedRect
            x={7.2}
            y={8.2}
            width={1.8}
            height={3.5}
            rx={0.9}
            colorClassName="accent-screen"
            fill="currentColor"
          />
          <ThemedRect
            x={11.0}
            y={8.2}
            width={1.8}
            height={3.5}
            rx={0.9}
            colorClassName="accent-screen"
            fill="currentColor"
          />
        </Svg>
      )}

      {props.needsYou ? (
        <View
          className="absolute rounded-full border border-screen bg-attention"
          style={{
            width: dotSize,
            height: dotSize,
            top: -1,
            right: -2,
          }}
        />
      ) : null}

      {props.favorite ? (
        <View
          className="absolute items-center justify-center rounded-full border border-screen bg-primary"
          style={{
            width: Math.max(18, Math.round(size * 0.34)),
            height: Math.max(18, Math.round(size * 0.34)),
            bottom: -2,
            right: -2,
          }}
        >
          <SymbolView
            name="star.fill"
            size={Math.max(10, Math.round(size * 0.18))}
            tintColorClassName="accent-primary-foreground"
          />
        </View>
      ) : null}
    </View>
  );
}
